//! Download allowlist synchronized with Bulkparse; never filters subresources.
use serde::Deserialize;
use std::{collections::BTreeMap, sync::LazyLock};
#[derive(Clone, Deserialize)]
pub struct Format {
    pub format: String,
    pub mime: String,
    #[serde(rename = "requiresOcr")]
    pub requires_ocr: bool,
}
static FORMATS: LazyLock<BTreeMap<String, Format>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../bulkparse-formats.json")).unwrap());
#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Page,
    File { mime: String, format: String },
    Pending,
    Skip,
}
pub fn extension(name: &str) -> Option<&'static Format> {
    FORMATS.get(&name.rsplit('.').next()?.to_ascii_lowercase())
}
pub fn url_format(input: &str) -> Option<&'static Format> {
    let u = url::Url::parse(input).ok()?;
    let p = percent_encoding::percent_decode_str(u.path())
        .decode_utf8()
        .ok()?;
    extension(&p)
}
pub fn mime_format(input: &str) -> Option<&'static Format> {
    let mime = input
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    FORMATS
        .values()
        .find(|f| f.mime == mime)
        .or_else(|| match mime.as_str() {
            "text/x-markdown" | "application/markdown" => FORMATS.get("md"),
            "text/rtf" => FORMATS.get("rtf"),
            "application/x-jupyter-notebook+json" => FORMATS.get("ipynb"),
            _ => None,
        })
}
pub fn header<'a>(headers: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}
pub fn filename(headers: &BTreeMap<String, String>) -> Option<String> {
    static RE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?i)(?:^|;)\s*filename(\*)?\s*=\s*(?:"([^"]*)"|([^;]*))"#).unwrap()
    });
    let mut ordinary = None;
    for c in RE.captures_iter(header(headers, "content-disposition")) {
        let raw = c.get(2).or_else(|| c.get(3))?.as_str().trim();
        let raw = if c.get(1).is_some() {
            raw.splitn(3, '\'').nth(2).unwrap_or(raw)
        } else {
            raw
        };
        let decoded = percent_encoding::percent_decode_str(raw)
            .decode_utf8_lossy()
            .into_owned();
        if c.get(1).is_some() {
            return Some(decoded);
        }
        ordinary = Some(decoded);
    }
    ordinary
}
pub fn html(bytes: &[u8]) -> bool {
    // Most documents start with markup. Avoid decoding and copying their
    // entire body just to sniff the first tag.
    let decoded;
    let prefix = if bytes.first().is_some_and(|b| *b != b'<') {
        decoded = String::from_utf8_lossy(bytes);
        decoded
            .trim_start_matches('\u{feff}')
            .trim_start()
            .as_bytes()
    } else {
        bytes
    };
    [
        "<!doctype html",
        "<html",
        "<head",
        "<body",
        "<main",
        "<article",
        "<h1",
        "<p>",
        "<div",
    ]
    .iter()
    .any(|t| {
        prefix
            .get(..t.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(t.as_bytes()))
    })
}
fn file(f: &Format) -> Decision {
    Decision::File {
        mime: f.mime.clone(),
        format: f.format.clone(),
    }
}
fn magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"%PDF-") {
        Some("pdf")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        Some("tif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("webp")
    } else if bytes.starts_with(b"{\\rtf") {
        Some("rtf")
    } else {
        None
    }
}
pub fn classify(
    url: &str,
    headers: &BTreeMap<String, String>,
    bytes: &[u8],
    complete: bool,
) -> Decision {
    if html(bytes) {
        return Decision::Page;
    }
    if bytes.starts_with(b"MZ") || bytes.starts_with(b"\x7fELF") {
        return Decision::Skip;
    }
    let kind = header(headers, "content-type")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if let Some(ext) = magic(bytes) {
        return file(FORMATS.get(ext).unwrap());
    }
    let name = filename(headers);
    let hinted = name
        .as_deref()
        .and_then(extension)
        .or_else(|| url_format(url));
    let known = mime_format(&kind);
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        if let Some(f) = known.or(hinted).filter(|f| {
            ["docx", "xlsx", "xlsb", "pptx", "odt", "ods", "odp", "epub"]
                .contains(&f.format.as_str())
        }) {
            return file(f);
        }
        if !complete {
            return Decision::Pending;
        }
        if let Ok(mut zip) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) {
            {
                use std::io::Read;
                if let Ok(entry) = zip.by_name("mimetype") {
                    let mut mime = String::new();
                    if entry.take(256).read_to_string(&mut mime).is_ok()
                        && let Some(f) = mime_format(mime.trim())
                            .filter(|f| ["odt", "ods", "odp", "epub"].contains(&f.format.as_str()))
                    {
                        return file(f);
                    }
                }
            }
            let names = zip.file_names().collect::<std::collections::HashSet<_>>();
            for (path, ext) in [
                ("word/document.xml", "docx"),
                ("xl/workbook.xml", "xlsx"),
                ("xl/workbook.bin", "xlsb"),
                ("ppt/presentation.xml", "pptx"),
                ("META-INF/container.xml", "epub"),
            ] {
                if names.contains(path) {
                    return file(FORMATS.get(ext).unwrap());
                }
            }
        }
        return Decision::Skip;
    }
    if kind == "text/html" || kind == "application/xhtml+xml" {
        return Decision::Page;
    }
    let attachment = header(headers, "content-disposition")
        .to_ascii_lowercase()
        .starts_with("attachment");
    if let Some(f) = known {
        if !attachment && ["text", "markdown"].contains(&f.format.as_str()) {
            return Decision::Page;
        }
        return Decision::File {
            mime: header(headers, "content-type").into(),
            format: f.format.clone(),
        };
    }
    if [
        "",
        "application/octet-stream",
        "binary/octet-stream",
        "application/json",
    ]
    .contains(&kind.as_str())
        && let Some(f) = hinted
    {
        return file(f);
    }
    if !attachment
        && [
            "",
            "text/plain",
            "text/markdown",
            "text/x-markdown",
            "application/markdown",
            "application/json",
            "application/xml",
            "text/xml",
        ]
        .contains(&kind.as_str())
        && !bytes.contains(&0)
        && std::str::from_utf8(bytes).is_ok()
    {
        return Decision::Page;
    }
    Decision::Skip
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_registry_aliases_and_mimes() {
        for (ext, f) in FORMATS.iter() {
            assert!(mime_format(&f.mime).is_some());
            assert_eq!(
                classify(
                    &format!("https://example.com/file.{ext}"),
                    &BTreeMap::from([
                        ("content-type".into(), "application/octet-stream".into()),
                        (
                            "content-disposition".into(),
                            format!("attachment; filename*=UTF-8''file%2E{ext}")
                        )
                    ]),
                    b"fixture\0data",
                    true
                ),
                file(f)
            );
        }
    }
    #[test]
    fn file_signatures_and_mislabelled_pages() {
        let headers = BTreeMap::from([("content-type".into(), "application/octet-stream".into())]);
        assert_eq!(
            classify(
                "https://example.com/file.exe",
                &headers,
                b"<html><body>Hello</body></html>",
                true
            ),
            Decision::Page
        );
        assert_eq!(
            classify("https://example.com/file.pdf", &headers, b"MZexe", true),
            Decision::Skip
        );
        assert_eq!(
            classify("https://example.com/download", &headers, b"%PDF-1.7", true),
            file(FORMATS.get("pdf").unwrap())
        );
    }
    #[test]
    fn office_zip_is_not_a_generic_archive() {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        zip.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(b"<document/>").unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        assert_eq!(
            classify(
                "https://example.com/archive.zip",
                &BTreeMap::from([("content-type".into(), "application/zip".into())]),
                &bytes,
                true
            ),
            file(FORMATS.get("docx").unwrap())
        );
        for ext in ["odt", "ods", "odp", "epub"] {
            let f = FORMATS.get(ext).unwrap();
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
            zip.start_file(
                "mimetype",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            zip.write_all(f.mime.as_bytes()).unwrap();
            let bytes = zip.finish().unwrap().into_inner();
            assert_eq!(
                classify(
                    "https://example.com/download",
                    &BTreeMap::new(),
                    &bytes,
                    true
                ),
                file(f)
            );
        }
    }
}
