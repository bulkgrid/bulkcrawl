//! Read-only hydration of an existing TypeScript repository during explicit resume.
//! This never initializes a database or writes crawl responses.
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::path::Path;
pub fn hydrate(base: &Path, urls: &[Value]) -> Vec<Value> {
    let Ok(db) = Connection::open_with_flags(
        base.join("bgcrawler.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return vec![];
    };
    let Ok(mut query) =
        db.prepare("SELECT markdown, clean_html, links, metadata FROM crawled_data WHERE url = ?1")
    else {
        return vec![];
    };
    let mut results = vec![];
    for url in urls.iter().filter_map(Value::as_str) {
        let row = query.query_row([url], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        });
        let Ok((markdown, html, links, meta)) = row else {
            continue;
        };
        let mut data = json!({"links":links.and_then(|s|serde_json::from_str::<Value>(&s).ok()).filter(Value::is_array).unwrap_or(json!([])),"metadata":meta.and_then(|s|serde_json::from_str::<Value>(&s).ok()).unwrap_or(json!({}))});
        for (field, dir, hash) in [
            ("markdown", "markdown", markdown),
            ("cleanHtml", "clean_html", html),
        ] {
            if let Some(hash) =
                hash.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
                && let Ok(content) = std::fs::read_to_string(base.join(dir).join(hash))
                && !content.is_empty()
            {
                data[field] = json!({"contentLength":content.encode_utf16().count(),"wordCount":0,"content":content});
            }
        }
        results.push(json!({"url":url,"success":true,"data":data}));
    }
    results
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_repository_is_read_only_and_missing_rows_are_skipped() {
        let path = std::env::temp_dir().join(format!(
            "bulkcrawl-hydration-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(path.join("markdown")).unwrap();
        let db = Connection::open(path.join("bgcrawler.db")).unwrap();
        db.execute_batch("CREATE TABLE crawled_data(url TEXT,markdown TEXT,clean_html TEXT,links TEXT,metadata TEXT); INSERT INTO crawled_data VALUES ('https://fixture/','abc',NULL,'[]','{\"title\":\"saved\"}');").unwrap();
        drop(db);
        std::fs::write(path.join("markdown/abc"), "saved 😀").unwrap();
        let before = std::fs::read(path.join("bgcrawler.db")).unwrap();
        let rows = hydrate(&path, &[json!("https://fixture/"), json!("missing")]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["data"]["markdown"]["contentLength"], 8);
        assert_eq!(before, std::fs::read(path.join("bgcrawler.db")).unwrap());
        std::fs::remove_dir_all(path).unwrap();
    }
}
