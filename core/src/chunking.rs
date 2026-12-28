//! Reference chunking algorithms and UTF-16 offsets, without a JS runtime.
use crate::content::{space, trim};
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub options: Option<Value>,
    pub target: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Chunk {
    pub id: String,
    pub content: String,
    pub start_index: usize,
    pub end_index: usize,
    pub word_count: usize,
    pub token_estimate: f64,
}
fn num(options: &Value, key: &str, default: f64) -> f64 {
    options[key].as_f64().unwrap_or(default)
}
fn words(text: &str) -> Vec<&str> {
    text.split(space).filter(|s| !s.is_empty()).collect()
}
fn join(words: &[&str], start: f64, end: f64) -> String {
    let start = (start.max(0.0) as usize).min(words.len());
    let end = (end.max(start as f64) as usize).min(words.len());
    words[start..end].join(" ")
}
pub fn segments(text: &str, options: &Value) -> Result<Vec<String>> {
    let strategy = options["type"].as_str().unwrap_or("");
    ensure!(
        [
            "identity",
            "regex",
            "sentence",
            "fixedWord",
            "slidingWindow",
            "overlappingWindow"
        ]
        .contains(&strategy),
        "Unsupported chunking strategy: {strategy}"
    );
    if strategy == "identity" {
        return Ok(vec![text.into()]);
    }
    if strategy == "regex" {
        let patterns = options
            .get("patterns")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| json!(["\n\n"]));
        let mut segments = vec![text.to_owned()];
        for pattern in patterns
            .as_array()
            .ok_or_else(|| anyhow!("patterns must be an array"))?
        {
            let regex = regress::Regex::new(
                pattern
                    .as_str()
                    .ok_or_else(|| anyhow!("pattern must be a string"))?,
            )
            .map_err(|e| anyhow!("{e}"))?;
            let mut next = vec![];
            for segment in segments {
                let units = segment.encode_utf16().collect::<Vec<_>>();
                let mut cursor = 0;
                for found in regex.find_from_ucs2(&units, 0) {
                    if found.range.end == cursor || found.range.start == units.len() {
                        continue;
                    }
                    next.push(String::from_utf16_lossy(&units[cursor..found.range.start]));
                    for capture in found.captures {
                        let range = capture
                            .ok_or_else(|| anyhow!("Cannot trim undefined regex capture"))?;
                        next.push(String::from_utf16_lossy(&units[range]));
                    }
                    cursor = found.range.end;
                }
                next.push(String::from_utf16_lossy(&units[cursor..]));
            }
            segments = next;
        }
        return Ok(segments
            .into_iter()
            .map(|s| trim(&s).to_owned())
            .filter(|s| !s.is_empty())
            .collect());
    }
    let words = words(text);
    if words.is_empty() {
        return Ok(vec![]);
    }
    if strategy == "sentence" {
        let normalized = words.join(" ");
        let mut segments = vec![];
        let mut start = 0;
        for (i, c) in normalized.char_indices() {
            if c == ' ' && i > 0 && b".?!".contains(&normalized.as_bytes()[i - 1]) {
                segments.push(normalized[start..i].to_owned());
                start = i + 1;
            }
        }
        segments.push(normalized[start..].to_owned());
        return Ok(segments);
    }
    let length = words.len() as f64;
    let mut segments = vec![];
    match strategy {
        "fixedWord" => {
            let size = num(options, "chunkSize", 200.0).max(1.0);
            let mut i = 0.0;
            while i < length {
                segments.push(join(&words, i, i + size));
                i += size;
            }
        }
        "slidingWindow" => {
            let size = num(options, "windowSize", 400.0).max(1.0);
            let step = num(options, "step", (size / 2.0).floor()).max(1.0);
            if length <= size {
                return Ok(vec![words.join(" ")]);
            }
            let mut i = 0.0;
            while i + size <= length {
                segments.push(join(&words, i, i + size));
                i += step;
            }
            let end = ((length - size) / step).floor() * step + size;
            if end < length {
                segments.push(join(&words, length - size, length));
            }
        }
        "overlappingWindow" => {
            let size = num(options, "windowSize", 400.0).max(1.0);
            let overlap = num(options, "overlap", (size * 0.2).floor())
                .max(0.0)
                .min(size - 1.0);
            let step = (size - overlap).max(1.0);
            if length <= size {
                return Ok(vec![words.join(" ")]);
            }
            let mut start = 0.0;
            while start < length {
                let end = (start + size).min(length);
                segments.push(join(&words, start, end));
                if end == length {
                    break;
                }
                start += step;
            }
        }
        _ => anyhow::bail!("Unsupported chunking strategy: {strategy}"),
    }
    Ok(segments)
}
pub fn chunk(text: &str, options: &Value) -> Result<Vec<Chunk>> {
    let segments = segments(text, options)?;
    let text_units = text.encode_utf16().collect::<Vec<_>>();
    let mut cursor = 0;
    let mut chunks = vec![];
    for (i, segment) in segments.into_iter().enumerate() {
        if segment.is_empty() {
            continue;
        }
        let units = segment.encode_utf16().collect::<Vec<_>>();
        let start = text_units
            .get(cursor..)
            .and_then(|rest| rest.windows(units.len()).position(|w| w == units))
            .map(|i| i + cursor)
            .unwrap_or(cursor);
        let end = start + units.len();
        cursor = end;
        chunks.push(Chunk {
            id: format!("chunk_{i}"),
            start_index: start,
            end_index: end,
            word_count: words(&segment).len(),
            token_estimate: ((units.len() as f64 / 4.0) + 0.5).floor().max(1.0),
            content: segment,
        });
    }
    Ok(chunks)
}
pub fn apply(result: &mut crate::contract::CrawlResult, config: &Config) -> Result<()> {
    let Some(data) = result.data.as_mut() else {
        return Ok(());
    };
    let source = match config.target.as_deref().unwrap_or("markdown") {
        "cleanHtml" => data.content.clean_html.as_ref(),
        "rawHtml" => data.raw_html.as_ref(),
        _ => data.content.markdown.as_ref(),
    }
    .filter(|s| !s.content.is_empty())
    .or(data.content.markdown.as_ref())
    .or(data.content.clean_html.as_ref())
    .or(data.raw_html.as_ref());
    let Some(source) = source.filter(|s| !s.content.is_empty()) else {
        return Ok(());
    };
    let options = config
        .options
        .clone()
        .unwrap_or_else(|| json!({"type":"overlappingWindow","windowSize":400,"overlap":80}));
    let chunks = chunk(&source.content, &options)?;
    data.content.chunking =
        Some(json!({"options":options,"target":config.target.as_deref().unwrap_or("markdown")}));
    data.content.chunks = Some(serde_json::to_value(chunks)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_chunks() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/chunking-contract.json")).unwrap();
        for case in cases {
            let result = chunk(case["text"].as_str().unwrap(), &case["options"]);
            if case["error"] == true {
                assert!(result.is_err(), "{case}");
                continue;
            }
            let mut actual = serde_json::to_value(result.unwrap()).unwrap();
            for item in actual.as_array_mut().unwrap() {
                let n = item["tokenEstimate"].as_f64().unwrap();
                item["tokenEstimate"] = json!(n as usize);
            }
            assert_eq!(actual, case["expected"], "{case}");
        }
    }
}
