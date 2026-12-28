//! Reference LLM content filtering; provider failures retain the original chunk.
use anyhow::Result;
use serde_json::{Value, json};
pub fn run(html: &str, query: &str, provider: impl Fn(&Value) -> Result<String> + Sync) -> String {
    if html.is_empty() {
        return html.into();
    }
    let root = crate::content::parser::parse(html);
    let mut nodes = vec![];
    root.elements(&mut nodes);
    let Some(body) = nodes.iter().find(|n| n.name == "body") else {
        return html.into();
    };
    let raw = body.text();
    let text = crate::content::trim(&raw);
    if text.is_empty() {
        return html.into();
    }
    let units = text.encode_utf16().collect::<Vec<_>>();
    let mut chunks = vec![];
    let mut start = 0;
    while start < units.len() {
        let mut end = start + 4800;
        if end >= units.len() {
            chunks.push(String::from_utf16_lossy(&units[start..]));
            break;
        }
        if let Some(space) = units[..=end].iter().rposition(|c| *c == 32)
            && space > start + 2400
        {
            end = space;
        }
        chunks.push(String::from_utf16_lossy(&units[start..end]));
        start = end - 480;
    }
    let instruction = "Convert this HTML into clean, relevant markdown, removing any noise or irrelevant content. Focus on the main content and structure.";
    let mut processed = vec![];
    let cancellation = crate::ai::cancellation();
    for batch in chunks.chunks(3) {
        let values = std::thread::scope(|scope| {
            let jobs = batch
                .iter()
                .map(|chunk| {
                    let provider = &provider;
                    let cancellation = cancellation.clone();
                    scope.spawn(move || {
                        let prompt = if query.is_empty() {
                            format!("{instruction}\n\nHTML Content:\n{chunk}")
                        } else {
                            format!(
                                "{instruction}\n\nUser Query: {query}\n\nHTML Content:\n{chunk}"
                            )
                        };
                        let call = || {
                            provider(
                                &json!({"model":"gpt-4o-mini","temperature":0.1,"prompt":prompt}),
                            )
                        };
                        (if let Some(flag) = cancellation {
                            crate::ai::with_cancel(flag, call)
                        } else {
                            call()
                        })
                        .map(|s| crate::content::trim(&s).to_owned())
                        .unwrap_or_else(|_| chunk.clone())
                    })
                })
                .collect::<Vec<_>>();
            jobs.into_iter()
                .map(|j| j.join().expect("LLM filter worker panicked"))
                .collect::<Vec<_>>()
        });
        processed.extend(values);
    }
    format!("<div>{}</div>", processed.join("\n\n"))
}
pub fn native(html: &str, query: &str) -> String {
    run(html, query, |r| {
        crate::ai::generate_with(
            r["model"].as_str().unwrap(),
            r["prompt"].as_str().unwrap(),
            Some(0.1),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_filters() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/llm-filter-contract.json")).unwrap();
        for case in cases {
            let requests = std::sync::Mutex::new(vec![]);
            let actual = run(
                case["html"].as_str().unwrap(),
                case["query"].as_str().unwrap(),
                |request| {
                    requests.lock().unwrap().push(request.clone());
                    if let Some(e) = case["response"]["error"].as_str() {
                        anyhow::bail!("{e}");
                    }
                    Ok(case["response"]["text"].as_str().unwrap().to_owned())
                },
            );
            assert_eq!(actual, case["expected"]["filteredHtml"].as_str().unwrap());
            let mut actual = requests.into_inner().unwrap();
            let mut expected = case["requests"].as_array().unwrap().clone();
            actual.sort_by_key(|v| v["prompt"].as_str().unwrap().to_owned());
            expected.sort_by_key(|v| v["prompt"].as_str().unwrap().to_owned());
            assert_eq!(actual, expected);
        }
    }
}
