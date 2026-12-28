//! Reference cosine extraction, including bag-of-words fallback on provider errors.
use serde_json::{Value, json};
use std::collections::HashMap;
fn bag(text: &str) -> (usize, HashMap<String, f64>) {
    let tokens = crate::relevance::tokenize(text);
    let mut counts = HashMap::new();
    for token in &tokens {
        *counts.entry(token.clone()).or_insert(0.0) += 1.0;
    }
    (tokens.len(), counts)
}
pub fn similarity(a: &[f64], b: &[f64]) -> f64 {
    let (mut dot, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (a, b) in a.iter().zip(b) {
        dot += a * b;
        aa += a * a;
        bb += b * b;
    }
    if aa == 0.0 || bb == 0.0 {
        0.0
    } else {
        dot / (aa.sqrt() * bb.sqrt())
    }
}
pub fn run(
    options: &Value,
    args: &Value,
    mut embed: impl FnMut(&str, &[String]) -> anyhow::Result<Vec<Vec<f64>>>,
) -> Value {
    let split = regex::Regex::new(r"[\r\n]{2,}").unwrap();
    let documents = args["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .flat_map(|s| split.split(s))
        .map(crate::content::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if documents.is_empty() {
        return json!({"blocks":[],"summary":null,"raw":null});
    }
    let model = options["embeddingModel"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let filter = options["semanticFilter"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut embeddings = None;
    let mut filter_embedding = None;
    if let Some(model) = model
        && let Ok(vectors) = embed(model, &documents)
    {
        embeddings = Some(vectors);
        if let Some(filter) = filter {
            filter_embedding = embed(model, &[filter.into()])
                .ok()
                .and_then(|v| v.into_iter().next());
        }
    }
    let filter_bag = filter.map(|s| bag(s).1);
    let number = |key, default| options[key].as_f64().unwrap_or(default);
    let mut scored = vec![];
    for (index, content) in documents.iter().enumerate() {
        let (count, vector) = bag(content);
        let similarity = if let (Some(a), Some(b)) = (
            embeddings.as_ref().and_then(|v| v.get(index)),
            filter_embedding.as_ref(),
        ) {
            similarity(a, b)
        } else if let Some(filter) = &filter_bag {
            let aa = vector.values().map(|v| v * v).sum::<f64>().sqrt();
            let bb = filter.values().map(|v| v * v).sum::<f64>().sqrt();
            if aa == 0.0 || bb == 0.0 {
                0.0
            } else {
                vector
                    .iter()
                    .map(|(k, v)| v * filter.get(k).unwrap_or(&0.0))
                    .sum::<f64>()
                    / (aa * bb)
            }
        } else {
            0.0
        };
        let score = if filter_embedding.is_some() {
            similarity
        } else {
            (count as f64 + 1.0).log2()
        };
        if count as f64 >= number("wordCountThreshold", 10.0).max(1.0)
            && score >= number("minSimilarity", 0.0).max(0.0)
        {
            scored.push(json!({"index":index,"content":content,"similarity":similarity,"wordCount":count,"score":score}));
        }
    }
    scored.sort_by(|a, b| {
        b["score"]
            .as_f64()
            .unwrap()
            .total_cmp(&a["score"].as_f64().unwrap())
    });
    scored.truncate(number("topK", 5.0).max(1.0) as usize);
    let blocks=scored.iter().enumerate().map(|(i,r)|json!({"index":i,"type":"cosine-block","content":r["content"],"score":r["score"],"similarity":r["similarity"],"wordCount":r["wordCount"],"sourceDocument":r["index"],"sourceUrl":args["url"]})).collect::<Vec<_>>();
    json!({"summary":{"matchedCount":blocks.len(),"analyzedDocuments":documents.len(),"embeddingsUsed":filter_embedding.is_some()},"blocks":blocks,"raw":scored})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn semantic_ranking_uses_provider_vectors_and_falls_back_on_failure() {
        let options = json!({"embeddingModel":"fixture","semanticFilter":"query","wordCountThreshold":1,"topK":1});
        let args = json!({"url":"https://fixture/","sections":["longer irrelevant document here", "match"]});
        let result = run(&options, &args, |_, texts| {
            Ok(if texts.len() == 1 {
                vec![vec![1.0, 0.0]]
            } else {
                vec![vec![0.0, 1.0], vec![1.0, 0.0]]
            })
        });
        assert_eq!(result["blocks"][0]["content"], "match");
        assert_eq!(result["summary"]["embeddingsUsed"], true);
        let fallback = run(&options, &args, |_, _| anyhow::bail!("offline"));
        assert_eq!(
            fallback["blocks"][0]["content"],
            "longer irrelevant document here"
        );
        assert_eq!(fallback["summary"]["embeddingsUsed"], false);
    }
}
