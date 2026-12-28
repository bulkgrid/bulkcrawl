use anyhow::Result;
use chromiumoxide::{
    Page,
    cdp::{
        browser_protocol::network::{
            EventLoadingFailed, EventLoadingFinished, EventRequestServedFromCache,
            EventRequestWillBeSent, EventResponseReceived, GetResponseBodyParams,
        },
        js_protocol::runtime::{EventConsoleApiCalled, EventExceptionThrown},
    },
    listeners::EventStream,
};
use futures::{FutureExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
pub struct Capture {
    requests: EventStream<EventRequestWillBeSent>,
    responses: EventStream<EventResponseReceived>,
    failed: EventStream<EventLoadingFailed>,
    finished: EventStream<EventLoadingFinished>,
    cached: EventStream<EventRequestServedFromCache>,
    console: EventStream<EventConsoleApiCalled>,
    exceptions: EventStream<EventExceptionThrown>,
}
fn headers(value: &Value) -> Value {
    value
        .as_object()
        .map(|h| {
            Value::Object(
                h.iter()
                    .map(|(k, v)| (k.to_lowercase(), v.clone()))
                    .collect(),
            )
        })
        .unwrap_or(json!({}))
}
fn truncate(text: &str) -> String {
    let units: Vec<_> = text.encode_utf16().collect();
    if units.len() > 10000 {
        format!(
            "{}... [truncated {} characters]",
            String::from_utf16_lossy(&units[..10000]),
            units.len() - 10000
        )
    } else {
        text.into()
    }
}
fn textual(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        let s = s.to_lowercase();
        [
            "text/",
            "application/json",
            "application/xml",
            "application/xhtml",
            "application/javascript",
        ]
        .iter()
        .any(|v| s.contains(v))
    })
}
// Playwright Chromium response timing projection. responseEnd is unknown at
// response notification time, when the reference snapshots request.timing().
fn response_timing(request: &Value, response: &Value, cached: bool) -> Value {
    let timing = &response["timing"];
    let available = timing.is_object() && !cached;
    let wall = request["wallTime"].as_f64().unwrap_or(0.0);
    let start = if available {
        timing["requestTime"].as_f64().unwrap_or(0.0) - request["timestamp"].as_f64().unwrap_or(0.0)
            + wall
    } else {
        wall
    };
    let mut result = json!({"startTime":start * 1000.0});
    for (field, cdp) in [
        ("domainLookupStart", "dnsStart"),
        ("domainLookupEnd", "dnsEnd"),
        ("connectStart", "connectStart"),
        ("secureConnectionStart", "sslStart"),
        ("connectEnd", "connectEnd"),
        ("requestStart", "sendStart"),
        ("responseStart", "receiveHeadersEnd"),
    ] {
        result[field] = json!(if available {
            timing[cdp].as_f64().unwrap_or(-1.0)
        } else {
            -1.0
        });
    }
    result["responseEnd"] = json!(-1);
    result
}
fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Object(_) => "[object Object]".into(),
        Value::Array(items) => items
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    js_string(v)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        _ => value.to_string(),
    }
}
fn console_preview(arg: &Value) -> String {
    if arg["type"] == "undefined" {
        return "undefined".into();
    }
    if let Some(value) = arg.get("value") {
        return js_string(value);
    }
    if let Some(value) = arg["unserializableValue"].as_str() {
        return value.into();
    }
    if let Some(properties) = arg["preview"]["properties"].as_array() {
        let value = |p: &Value| {
            p.get("value")
                .map(js_string)
                .unwrap_or_else(|| "undefined".into())
        };
        if arg["description"] == "Object" {
            return format!(
                "{{{}}}",
                properties
                    .iter()
                    .map(|p| format!(
                        "{}: {}",
                        p["name"].as_str().unwrap_or("undefined"),
                        value(p)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if arg["subtype"] == "array" {
            let mut entries = properties
                .iter()
                .filter_map(|p| {
                    let name = p["name"].as_str()?.trim();
                    let index = if name.is_empty() {
                        0.0
                    } else {
                        name.parse::<f64>().ok()?
                    };
                    (index.is_finite() && index >= 0.0).then(|| (index, value(p)))
                })
                .collect::<Vec<_>>();
            entries.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut tokens = vec![];
            let mut last = -1.0;
            for (index, value) in entries {
                let empty = index - last - 1.0;
                if empty == 1.0 {
                    tokens.push("empty".into());
                } else if empty > 1.0 {
                    tokens.push(format!("empty x {empty}"));
                }
                tokens.push(value);
                last = index;
            }
            return format!("[{}]", tokens.join(", "));
        }
    }
    arg["description"].as_str().unwrap_or("").into()
}
fn console_message(event: &Value) -> Value {
    let kind = event["type"].as_str().unwrap_or("log");
    let text = event["args"]
        .as_array()
        .into_iter()
        .flatten()
        .map(console_preview)
        .collect::<Vec<String>>()
        .join(" ");
    let frame = &event["stackTrace"]["callFrames"][0];
    json!({"type":kind,"text":text,"timestamp":event["timestamp"].as_f64().unwrap_or(0.0)/1000.0,"filename":frame["url"].as_str().unwrap_or(""),"lineno":frame["lineNumber"].as_i64().unwrap_or(0),"colno":frame["columnNumber"].as_i64().unwrap_or(0)})
}
impl Capture {
    pub async fn start(page: &Page, capture_console: bool) -> Result<Self> {
        if page.is_stealth() && capture_console {
            // Opt-in diagnostics use page instrumentation, as in the reference
            // adapter, without enabling Runtime/Log event subscriptions.
            page.execute(chromiumoxide::cdp::browser_protocol::page::AddScriptToEvaluateOnNewDocumentParams::new(include_str!("stealth-console.js"))).await?;
        }
        Ok(Self {
            requests: page.event_listener().await?,
            responses: page.event_listener().await?,
            failed: page.event_listener().await?,
            finished: page.event_listener().await?,
            cached: page.event_listener().await?,
            console: page.event_listener().await?,
            exceptions: page.event_listener().await?,
        })
    }
    pub async fn finish(
        mut self,
        page: &Page,
        network: bool,
        console: bool,
    ) -> Result<(Option<Value>, Option<Value>)> {
        let mut events = vec![];
        let mut complete = HashSet::new();
        let mut cached = HashSet::new();
        while let Some(e) = self.cached.next().now_or_never().flatten() {
            cached.insert(e.request_id.as_ref().to_owned());
        }
        while let Some(e) = self.requests.next().now_or_never().flatten() {
            events.push((0, serde_json::to_value(&*e)?));
        }
        while let Some(e) = self.responses.next().now_or_never().flatten() {
            events.push((1, serde_json::to_value(&*e)?));
        }
        while let Some(e) = self.failed.next().now_or_never().flatten() {
            events.push((2, serde_json::to_value(&*e)?));
        }
        while let Some(e) = self.finished.next().now_or_never().flatten() {
            complete.insert(e.request_id.as_ref().to_owned());
        }
        events.sort_by(|a, b| {
            a.1["timestamp"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&b.1["timestamp"].as_f64().unwrap_or(0.0))
        });
        let mut rows: Vec<Value> = vec![];
        let mut index = HashMap::new();
        let mut starts = HashMap::new();
        let mut request_events: HashMap<String, Value> = HashMap::new();
        for (kind, e) in events {
            let id = e["requestId"].as_str().unwrap_or("").to_owned();
            if kind == 0 {
                if let Some(&i) = index.get(&id)
                    && e["redirectResponse"].is_object()
                {
                    let row: &mut Value = &mut rows[i];
                    row["timing"] = response_timing(
                        &request_events[&id],
                        &e["redirectResponse"],
                        cached.contains(&id),
                    );
                    row["timingMs"] =
                        json!((e["timestamp"].as_f64().unwrap_or(0.0) - starts[&id]) * 1000.0);
                    row["fromServiceWorker"] = json!(
                        e["redirectResponse"]["fromServiceWorker"]
                            .as_bool()
                            .unwrap_or(false)
                    );
                    row["status"] = e["redirectResponse"]["status"].clone();
                    row["responseHeaders"] = headers(&e["redirectResponse"]["headers"]);
                }
                index.insert(id.clone(), rows.len());
                request_events.insert(id.clone(), e.clone());
                starts.insert(id, e["timestamp"].as_f64().unwrap_or(0.0));
                let mut row = json!({"method":e["request"]["method"],"url":e["request"]["url"],"requestHeaders":headers(&e["request"]["headers"]),"resourceType":e["type"].as_str().unwrap_or("Other").to_lowercase(),"isNavigationRequest":e["type"]=="Document"});
                if let Some(body) = e["request"]["postData"].as_str() {
                    let bytes = body.as_bytes();
                    row["requestBody"] = if bytes.len() > 10000 {
                        format!(
                            "{}... [truncated {} bytes]",
                            String::from_utf8_lossy(&bytes[..10000]),
                            bytes.len() - 10000
                        )
                    } else {
                        body.into()
                    }
                    .into();
                }
                rows.push(row);
            } else if let Some(&i) = index.get(&id) {
                let row = &mut rows[i];
                if kind == 2 {
                    row["error"] = e["errorText"].clone();
                } else {
                    row["timing"] =
                        response_timing(&request_events[&id], &e["response"], cached.contains(&id));
                    row["status"] = e["response"]["status"].clone();
                    row["responseHeaders"] = headers(&e["response"]["headers"]);
                    row["fromServiceWorker"] = json!(
                        e["response"]["fromServiceWorker"]
                            .as_bool()
                            .unwrap_or(false)
                    );
                    row["timingMs"] =
                        json!((e["timestamp"].as_f64().unwrap_or(0.0) - starts[&id]) * 1000.0);
                }
            }
        }
        if network {
            for (id, i) in index {
                if complete.contains(&id) && textual(&rows[i]["responseHeaders"]["content-type"]) {
                    let body = match page.execute(GetResponseBodyParams::new(id)).await {
                        Ok(body) => {
                            if body.result.base64_encoded {
                                use base64::Engine;
                                String::from_utf8_lossy(
                                    &base64::engine::general_purpose::STANDARD
                                        .decode(body.result.body)
                                        .unwrap_or_default(),
                                )
                                .into_owned()
                            } else {
                                body.result.body
                            }
                        }
                        Err(error) => format!("[[response body unavailable: {error}]]"),
                    };
                    rows[i]["responseBody"] = truncate(&body).into();
                }
            }
        }
        let mut messages = vec![];
        if console {
            if page.is_stealth() {
                let captured = crate::actions::evaluate_main(
                    page,
                    "window.__bulkcrawlConsole?.splice(0) ?? []".into(),
                )
                .await?;
                if let Some(items) = captured.as_array() {
                    messages.extend(items.iter().cloned());
                }
            }
            while let Some(e) = self.console.next().now_or_never().flatten() {
                messages.push(console_message(&serde_json::to_value(&*e)?));
            }
            while let Some(e) = self.exceptions.next().now_or_never().flatten() {
                let e = serde_json::to_value(&*e)?;
                let detail = &e["exceptionDetails"];
                let stack = detail["exception"]["description"].as_str().unwrap_or("");
                messages.push(json!({"type":"error","text":stack.lines().next().unwrap_or(detail["text"].as_str().unwrap_or("Unknown error")),"stack":stack,"timestamp":e["timestamp"].as_f64().unwrap_or(0.0)/1000.0}));
            }
            messages.sort_by(|a, b| {
                a["timestamp"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .total_cmp(&b["timestamp"].as_f64().unwrap_or(0.0))
            });
        }
        Ok((
            if network && !rows.is_empty() {
                Some(json!(rows))
            } else {
                None
            },
            if !messages.is_empty() {
                Some(json!(messages))
            } else {
                None
            },
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timing_projects_chromium_offsets_and_cache_defaults() {
        let request = json!({"timestamp":100.0,"wallTime":1700000000.0});
        let response = json!({"timing":{"requestTime":100.25,"dnsStart":0,"dnsEnd":2,"connectStart":2,"sslStart":3,"connectEnd":5,"sendStart":6,"receiveHeadersEnd":12}});
        let actual = response_timing(&request, &response, false);
        assert_eq!(
            actual,
            json!({"startTime":1700000000250.0,"domainLookupStart":0.0,"domainLookupEnd":2.0,"connectStart":2.0,"secureConnectionStart":3.0,"connectEnd":5.0,"requestStart":6.0,"responseStart":12.0,"responseEnd":-1})
        );
        let cached = response_timing(&request, &response, true);
        assert_eq!(cached["startTime"], 1700000000000.0);
        assert_eq!(cached["responseStart"], -1.0);
        assert_eq!(cached, response_timing(&request, &json!({}), false));
    }
    #[test]
    fn console_previews_match_reference() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/console-contract.json")).unwrap();
        for case in cases {
            assert_eq!(
                console_preview(&case["input"]),
                case["expected"].as_str().unwrap(),
                "{}",
                case["input"]
            );
        }
    }
    #[test]
    fn body_and_console_shapes() {
        assert!(textual(&json!("application/json;charset=utf-8")));
        assert!(!textual(&json!("image/png")));
        assert_eq!(
            truncate(&"a".repeat(10002)),
            format!("{}... [truncated 2 characters]", "a".repeat(10000))
        );
        assert_eq!(
            console_message(
                &json!({"type":"log","args":[{"value":"hello"},{"value":2}],"timestamp":1200})
            )["text"],
            "hello 2"
        );
    }
}
