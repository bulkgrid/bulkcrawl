//! Minimal native provider transport. No SDK or binding-side crawler logic.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
pub fn embeddings(model: &str, inputs: &[String]) -> Result<Vec<Vec<f64>>> {
    let key =
        std::env::var("OPENAI_API_KEY").context("OPENAI_API_KEY is required for embeddings")?;
    ensure!(
        !key.trim().is_empty(),
        "OPENAI_API_KEY is required for embeddings"
    );
    let base =
        std::env::var("OPENAI_BASE_URL").unwrap_or_else(|_| "https://api.openai.com/v1".into());
    let response = send(
        &base,
        &key,
        "embeddings",
        &json!({"model":model,"input":inputs,"encoding_format":"float"}),
    )?;
    let body = response;
    let rows = body["data"].as_array().context("Missing embedding data")?;
    let mut vectors = vec![None; inputs.len()];
    for row in rows {
        let index = row["index"].as_u64().context("Missing embedding index")? as usize;
        ensure!(
            index < vectors.len() && vectors[index].is_none(),
            "Invalid embedding index"
        );
        let vector: Vec<f64> = serde_json::from_value(row["embedding"].clone())?;
        ensure!(
            !vector.is_empty() && vector.iter().all(|v| v.is_finite()),
            "Invalid embedding vector"
        );
        vectors[index] = Some(vector);
    }
    vectors
        .into_iter()
        .map(|v| v.context("Missing embedding vector"))
        .collect()
}

pub fn generate(model: &str, prompt: &str) -> Result<String> {
    generate_with(model, prompt, None)
}
pub fn generate_with(model: &str, prompt: &str, temperature: Option<f64>) -> Result<String> {
    let key =
        std::env::var("OPENAI_API_KEY").context("OPENAI_API_KEY is required for generation")?;
    ensure!(
        !key.trim().is_empty(),
        "OPENAI_API_KEY is required for generation"
    );
    let base =
        std::env::var("OPENAI_BASE_URL").unwrap_or_else(|_| "https://api.openai.com/v1".into());
    let mut payload = json!({"model":model,"input":prompt});
    if let Some(temperature) = temperature {
        payload["temperature"] = json!(temperature);
    }
    let response = send(&base, &key, "responses", &payload)?;
    let body = response;
    let text = body["output"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|item| item["content"].as_array().into_iter().flatten())
        .filter_map(|item| item["text"].as_str())
        .collect::<Vec<_>>()
        .join("");
    ensure!(!text.is_empty(), "Provider returned no generated text");
    Ok(text)
}

/// Structured extraction transport, separate from the extraction algorithms.
pub fn structured(request: &Value) -> Result<Value> {
    let key =
        std::env::var("OPENAI_API_KEY").context("OPENAI_API_KEY is required for generation")?;
    ensure!(
        !key.trim().is_empty(),
        "OPENAI_API_KEY is required for generation"
    );
    let base =
        std::env::var("OPENAI_BASE_URL").unwrap_or_else(|_| "https://api.openai.com/v1".into());
    let response = send(
        &base,
        &key,
        "responses",
        &json!({"model":request["model"],"input":request["prompt"],"temperature":request["temperature"],"text":{"format":if request["output"]=="schema"{json!({"type":"json_schema","name":"extraction","strict":false,"schema":request["schema"]})}else{json!({"type":"json_object"})}}}),
    )?;
    let body = response;
    let text = body["output"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|v| v["content"].as_array().into_iter().flatten())
        .filter_map(|v| v["text"].as_str())
        .collect::<Vec<_>>()
        .join("");
    let output: Value = serde_json::from_str(&text).context("Provider returned invalid JSON")?;
    let usage = usage(&body["usage"]);
    Ok(json!({"output":output,"usage":usage}))
}

/// Match the AI SDK's Responses usage projection, including provider detail fields.
fn usage(raw: &Value) -> Value {
    if !raw.is_object() {
        return json!({"inputTokenDetails":{},"outputTokenDetails":{}});
    }
    let input = raw["input_tokens"].as_i64().unwrap_or(0);
    let output = raw["output_tokens"].as_i64().unwrap_or(0);
    let cached = raw["input_tokens_details"]["cached_tokens"]
        .as_i64()
        .unwrap_or(0);
    let written = raw["input_tokens_details"]["cache_write_tokens"].as_i64();
    let reasoning = raw["output_tokens_details"]["reasoning_tokens"]
        .as_i64()
        .unwrap_or(0);
    let mut result = json!({"inputTokens":input,"outputTokens":output,"totalTokens":input+output,"inputTokenDetails":{"noCacheTokens":input-cached-written.unwrap_or(0),"cacheReadTokens":cached},"outputTokenDetails":{"textTokens":output-reasoning,"reasoningTokens":reasoning},"raw":raw});
    if let Some(written) = written {
        result["inputTokenDetails"]["cacheWriteTokens"] = json!(written)
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transient_provider_errors_retry_and_cancel_before_io() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let task = std::thread::spawn(move || {
            for attempt in 0..3 {
                let (mut socket, _) = server.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut request = vec![];
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    socket.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&request);
                let length = text
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|n| n.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let mut body = vec![0; length];
                socket.read_exact(&mut body).unwrap();
                let status = if attempt < 2 {
                    "429 Too Many Requests"
                } else {
                    "200 OK"
                };
                write!(socket,"HTTP/1.1 {status}\r\nContent-Length: 2\r\nRetry-After-Ms: 0\r\nConnection: close\r\n\r\n{{}}").unwrap();
            }
        });
        assert_eq!(
            send(
                &format!("http://{address}"),
                "fixture-not-a-secret",
                "responses",
                &json!({})
            )
            .unwrap(),
            json!({})
        );
        task.join().unwrap();
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let error = with_cancel(flag, || {
            send(
                "http://127.0.0.1:1",
                "fixture-not-a-secret",
                "responses",
                &json!({}),
            )
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "Provider request cancelled");
    }
    #[test]
    fn cancellation_closes_inflight_headers_and_body_connections() {
        use std::{
            io::{Read, Write},
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            },
            time::{Duration, Instant},
        };
        for body_started in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let (ready, started) = std::sync::mpsc::channel();
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut headers = vec![];
                let mut byte = [0];
                while !headers.ends_with(b"\r\n\r\n") {
                    socket.read_exact(&mut byte).unwrap();
                    headers.push(byte[0]);
                }
                let length = String::from_utf8_lossy(&headers)
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                socket.read_exact(&mut vec![0; length]).unwrap();
                if body_started {
                    socket
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n{")
                        .unwrap();
                }
                ready.send(()).unwrap();
                // Dropping a response with unread bytes may close with RST
                // rather than FIN (notably on macOS). Both revoke the socket;
                // timeouts and further data must still fail this assertion.
                match socket.read(&mut byte) {
                    Ok(0) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
                    other => panic!("Cancellation must close the transport: {other:?}"),
                }
            });
            let flag = Arc::new(AtomicBool::new(false));
            let worker_flag = flag.clone();
            let worker = std::thread::spawn(move || {
                with_cancel(worker_flag, || {
                    send(
                        &format!("http://{address}"),
                        "fixture-not-a-secret",
                        "responses",
                        &json!({}),
                    )
                })
            });
            started.recv_timeout(Duration::from_secs(3)).unwrap();
            let now = Instant::now();
            flag.store(true, Ordering::Relaxed);
            assert_eq!(
                worker.join().unwrap().unwrap_err().to_string(),
                "Provider request cancelled"
            );
            assert!(now.elapsed() < Duration::from_secs(1));
            server.join().unwrap();
        }
    }
    #[test]
    fn responses_usage_preserves_details() {
        let raw = json!({"input_tokens":20,"output_tokens":10,"input_tokens_details":{"cached_tokens":5,"cache_write_tokens":2},"output_tokens_details":{"reasoning_tokens":3}});
        let u = usage(&raw);
        assert_eq!(u["inputTokenDetails"]["noCacheTokens"], 13);
        assert_eq!(u["outputTokenDetails"]["textTokens"], 7);
        assert_eq!(u["totalTokens"], 30);
        assert_eq!(u["raw"], raw);
    }
}

fn send(base: &str, key: &str, endpoint: &str, payload: &Value) -> Result<Value> {
    check_cancelled()?;
    let cancelled = cancellation();
    // A scoped worker avoids nesting a runtime when the core API is called by
    // an async Rust consumer. Dropping the selected HTTP future closes its I/O.
    std::thread::scope(|scope| {
        scope.spawn(move||{
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        runtime.block_on(async {
            let request=send_async(base,key,endpoint,payload);
            let stopped=async {
                loop {
                    if cancelled.as_ref().is_some_and(|flag|flag.load(std::sync::atomic::Ordering::Relaxed)){break;}
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            };
            tokio::select! {biased; _=stopped=>Err(anyhow::anyhow!("Provider request cancelled")), result=request=>result}
        })
    }).join().map_err(|_|anyhow::anyhow!("Provider transport worker panicked"))?
    })
}
async fn send_async(base: &str, key: &str, endpoint: &str, payload: &Value) -> Result<Value> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let url = format!("{}/{endpoint}", base.trim_end_matches('/'));
    for attempt in 0..=2 {
        let response = client
            .post(&url)
            .bearer_auth(key)
            .json(payload)
            .send()
            .await;
        let (retry, delay, error) = match response {
            Ok(mut response) => {
                let status = response.status();
                if status.is_success() {
                    let mut body = vec![];
                    while let Some(chunk) = response.chunk().await? {
                        ensure!(
                            body.len() + chunk.len() <= 10 * 1024 * 1024,
                            "Provider response exceeds 10 MiB"
                        );
                        body.extend_from_slice(&chunk);
                    }
                    return Ok(serde_json::from_slice(&body)?);
                }
                let header = |name| {
                    response
                        .headers()
                        .get(name)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<f64>().ok())
                };
                let delay = header("retry-after-ms")
                    .map(|n| n / 1000.0)
                    .or_else(|| header("retry-after"));
                (
                    matches!(status.as_u16(), 408 | 409 | 429 | 500..=599),
                    delay,
                    anyhow::anyhow!("Provider HTTP error {}", status.as_u16()),
                )
            }
            Err(error) => {
                let retry = error.is_connect() || error.is_timeout() || error.is_request();
                (retry, None, error.into())
            }
        };
        if !retry || attempt == 2 {
            return Err(error);
        }
        let seconds = delay
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= 60.0)
            .unwrap_or(2.0 * 2_f64.powi(attempt));
        tokio::time::sleep(std::time::Duration::from_secs_f64(seconds)).await;
    }
    unreachable!()
}

thread_local! {static CANCEL: std::cell::RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>=const {std::cell::RefCell::new(None)};}
pub fn cancellation() -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
    CANCEL.with(|slot| slot.borrow().clone())
}
pub fn with_cancel<T>(
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    work: impl FnOnce() -> T,
) -> T {
    struct Restore(Option<std::sync::Arc<std::sync::atomic::AtomicBool>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CANCEL.with(|s| *s.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(CANCEL.with(|s| s.replace(Some(flag))));
    work()
}
fn check_cancelled() -> Result<()> {
    ensure!(
        !cancellation().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)),
        "Provider request cancelled"
    );
    Ok(())
}
