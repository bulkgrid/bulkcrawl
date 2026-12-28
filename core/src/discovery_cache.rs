//! Compatible discovery JSON cache records. Crawl-result caching is separate.
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
pub struct Cache {
    root: Option<PathBuf>,
    ttl: Option<f64>,
}
impl Cache {
    // No public cache controls: all discovery operations use fresh responses.
    pub fn disabled() -> Self {
        Self {
            root: None,
            ttl: None,
        }
    }
    fn path(&self, namespace: &str, key: &str) -> Option<PathBuf> {
        let safe = key
            .encode_utf16()
            .map(|c| {
                if c < 128 && ((c as u8).is_ascii_alphanumeric() || b"._-".contains(&(c as u8))) {
                    c as u8 as char
                } else {
                    '_'
                }
            })
            .collect::<String>();
        Some(
            self.root
                .as_ref()?
                .join(namespace)
                .join(format!("{safe}.json")),
        )
    }
    pub fn get(&self, namespace: &str, key: &str) -> Option<Value> {
        let value: Value =
            serde_json::from_slice(&std::fs::read(self.path(namespace, key)?).ok()?).ok()?;
        let ttl = value["ttlMs"].as_f64().unwrap_or(0.0);
        if ttl > 0.0 && now() - value["createdAt"].as_f64().unwrap_or(0.0) > ttl {
            return None;
        }
        value.get("value").cloned()
    }
    pub fn set(&self, namespace: &str, key: &str, value: Value, ttl: f64) {
        let Some(path) = self.path(namespace, key) else {
            return;
        };
        // Cache write failures must not discard an otherwise successful discovery.
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(
                &path,
                serde_json::to_vec(
                    &json!({"createdAt":now(),"ttlMs":self.ttl.unwrap_or(ttl),"value":value,"etag":null,"lastModified":null}),
                )?,
            )
        };
        let _ = write();
    }
}
fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
        * 1000.0
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expiry_and_reference_records() {
        let root =
            std::env::temp_dir().join(format!("bulkcrawl-discovery-cache-{}", std::process::id()));
        let cache = Cache {
            root: Some(root.clone()),
            ttl: None,
        };
        cache.set(
            "live",
            "https://example.com",
            json!({"status":"valid"}),
            60000.0,
        );
        assert_eq!(
            cache.get("live", "https://example.com").unwrap()["status"],
            "valid"
        );
        std::fs::write(
            cache.path("live", "expired").unwrap(),
            r#"{"createdAt":1,"ttlMs":1,"value":true}"#,
        )
        .unwrap();
        assert!(cache.get("live", "expired").is_none());
        assert!(
            Cache::disabled()
                .get("live", "https://example.com")
                .is_none()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
