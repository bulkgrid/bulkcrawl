//! Native LLM table processing with an injectable provider boundary.
use anyhow::{Context, Result};
use serde_json::{Value, json};
pub type Provider = fn(&Value) -> Result<Value>;
fn number(options: &Value, key: &str, default: f64) -> f64 {
    options[key].as_f64().unwrap_or(default)
}
fn strings(value: Option<&Value>) -> Option<Vec<Value>> {
    match value {
        None => Some(vec![]),
        Some(Value::Array(v)) if v.iter().all(Value::is_string) => Some(v.clone()),
        _ => None,
    }
}
pub fn tables(
    options: &Value,
    args: &Value,
    mut provider: impl FnMut(&Value) -> Result<Value>,
) -> Result<Value> {
    let mut base_options = options.clone();
    base_options["preset"] = json!("tables");
    let mut base = crate::extraction::run(&base_options, args)?.context("Missing table result")?;
    let blocks = base["blocks"].as_array().unwrap();
    if blocks.is_empty() {
        return Ok(base);
    }
    let tables=blocks.iter().filter(|b|b["rows"].is_array()).take(number(options,"maxTables",3.0).max(1.0) as usize).map(|b|json!({"index":b["index"],"caption":b["caption"],"headers":b["headers"],"rows":b["rows"].as_array().unwrap().iter().take(number(options,"maxRowsPerTable",20.0).max(1.0) as usize).collect::<Vec<_>>()})).collect::<Vec<_>>();
    if tables.is_empty() {
        return Ok(base);
    }
    let mut prompt = vec![
        "You analyze HTML tables and summarize key insights.".to_owned(),
        format!("Source URL: {}", args["url"].as_str().unwrap_or("")),
    ];
    if let Some(instruction) = options["prompt"]
        .as_str()
        .map(crate::content::trim)
        .filter(|s| !s.is_empty())
    {
        prompt.extend(["User instructions:".into(), instruction.into()]);
    }
    prompt.push("Tables:".into());
    for table in tables {
        prompt.push(serde_json::to_string_pretty(&table)?);
    }
    prompt.extend(["Return a JSON object with an array of global insights and per-table summaries (tableIndex, headline, highlights).".into(),"Focus on trends, outliers, totals, or relationships visible in the rows provided.".into()]);
    let request = json!({"model":options["model"].as_str().unwrap_or("gpt-5.4-nano"),"temperature":number(options,"temperature",0.0),"prompt":prompt.join("\n\n"),"output":"json"});
    let Ok(response) = provider(&request) else {
        return Ok(base);
    };
    let output = &response["output"];
    if !output.is_object() {
        return Ok(base);
    }
    let Some(insights) = strings(output.get("insights")) else {
        return Ok(base);
    };
    let summaries = match output.get("tableSummaries") {
        None => vec![],
        Some(Value::Array(rows)) => rows.clone(),
        _ => return Ok(base),
    };
    let mut normalized = vec![];
    for entry in summaries {
        if !entry["tableIndex"].is_number() || entry.get("headline").is_some_and(|v| !v.is_string())
        {
            return Ok(base);
        }
        let Some(highlights) = strings(entry.get("highlights")) else {
            return Ok(base);
        };
        let mut row = json!({"tableIndex":entry["tableIndex"],"highlights":highlights});
        if let Some(headline) = entry.get("headline") {
            row["headline"] = headline.clone();
        }
        normalized.push(row);
    }
    for (index, block) in base["blocks"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        if let Some(row) = normalized
            .iter()
            .rev()
            .find(|v| v["tableIndex"].as_f64() == Some(index as f64))
        {
            block["llmHeadline"] = row["headline"].clone();
            block["llmHighlights"] = row["highlights"].clone();
        }
    }
    base["summary"]["insights"] = json!(insights);
    base["summary"]["tokensUsed"] = response["usage"]["totalTokens"].clone();
    base["raw"] = json!({"llm":{"insights":insights,"tableSummaries":normalized}});
    Ok(base)
}

fn separator(options: &Value) -> &str {
    options["joinSeparator"].as_str().unwrap_or("\n\n")
}
fn estimate(options: &Value, text: &str) -> f64 {
    if text.is_empty() {
        return 0.0;
    }
    (text
        .split(crate::content::space)
        .filter(|s| !s.is_empty())
        .count() as f64
        * number(options, "wordTokenRate", 0.75))
    .ceil()
    .max(1.0)
}
fn batches(options: &Value, args: &Value) -> Vec<String> {
    let limit = number(options, "chunkTokenThreshold", 1200.0).max(1.0);
    let maximum = number(options, "maxSections", 8.0).clamp(1.0, 32.0);
    let overlap = (limit * number(options, "overlapRate", 0.1).clamp(0.0, 0.5)).floor();
    let mut sections = vec![];
    let mut tokens = 0.0;
    for section in args["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(crate::content::trim)
        .filter(|s| !s.is_empty())
    {
        let count = estimate(options, section);
        if sections.len() as f64 >= maximum || tokens + count > limit * maximum {
            break;
        }
        sections.push(section);
        tokens += count;
    }
    let mut chunks = vec![];
    let mut current = vec![];
    let mut count = 0.0;
    let mut new = false;
    let flush =
        |current: &mut Vec<&str>, count: &mut f64, new: &mut bool, chunks: &mut Vec<String>| {
            if current.is_empty() || !*new {
                return;
            }
            chunks.push(current.join(&separator(options).repeat(2)));
            *new = false;
            if overlap > 0.0 {
                let mut carry = 0.0;
                let mut start = current.len();
                while start > 0 && carry < overlap {
                    start -= 1;
                    carry += estimate(options, current[start]);
                }
                current.drain(..start);
                *count = carry;
            } else {
                current.clear();
                *count = 0.0;
            }
        };
    for section in sections {
        let next = estimate(options, section);
        if count > 0.0 && count + next > limit {
            flush(&mut current, &mut count, &mut new, &mut chunks);
        }
        current.push(section);
        count += next;
        new = true;
        if count >= limit {
            flush(&mut current, &mut count, &mut new, &mut chunks);
        }
    }
    flush(&mut current, &mut count, &mut new, &mut chunks);
    chunks.truncate(maximum as usize);
    chunks
}
fn block_prompt(options: &Value, args: &Value, content: &str) -> String {
    let mut parts=vec![
        "You are an expert web analyst. Break the provided content into semantically coherent blocks.".to_owned(),
        "Return ONLY valid JSON matching this TypeScript type: { blocks: Array<{ index: number; tags: string[]; content: string[]; questions: string[]; error?: boolean }>; synthesis?: string }".into(),
        "Follow these rules:".into(),
        "- Preserve the original wording of each block. Do not paraphrase.".into(),
        "- Provide at most three questions per block that a reader could ask about the content.".into(),
        "- Use sequential indices starting at 0. Maintain original ordering.".into(),
        "- Mark blocks you cannot parse with { \"error\": true } and move the raw text into content.".into(),
    ];
    if let Some(instruction) = options
        .get("instruction")
        .or_else(|| options.get("prompt"))
        .and_then(Value::as_str)
        .map(crate::content::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("\nUser instruction:\n{instruction}"));
    }
    if let Some(metadata) = args["metadata"].as_object() {
        let simple: serde_json::Map<String, Value> = metadata
            .iter()
            .filter(|(_, v)| !v.is_object() && !v.is_array())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !simple.is_empty() {
            parts.push(format!(
                "\nPage metadata:\n{}",
                serde_json::to_string_pretty(&simple).unwrap()
            ));
        }
    }
    if options["forceJson"] != false {
        parts.push("\nReturn the JSON object with no extra commentary.".into());
    }
    parts.push(format!("\nContent to analyse:\n```\n{content}\n```"));
    parts.join("\n")
}
fn block_output(value: &Value) -> Option<Value> {
    if !value.is_object() {
        return None;
    }
    if value.get("synthesis").is_some_and(|v| !v.is_string()) {
        return None;
    }
    let rows = match value.get("blocks") {
        None => vec![],
        Some(Value::Array(v)) => v.clone(),
        _ => return None,
    };
    let mut blocks = vec![];
    for row in rows {
        if !row.is_object() {
            return None;
        }
        let mut block = json!({});
        if let Some(index) = row.get("index") {
            let v = index.as_f64()?;
            if v < 0.0 || v.fract() != 0.0 {
                return None;
            }
            block["index"] = index.clone();
        }
        for key in ["tags", "content", "questions"] {
            let values = strings(row.get(key))?;
            if key == "questions" && values.len() > 5 {
                return None;
            }
            block[key] = json!(values);
        }
        if row.get("error").is_some_and(|v| !v.is_boolean()) {
            return None;
        }
        block["error"] = row.get("error").cloned().unwrap_or(json!(false));
        blocks.push(block);
    }
    let mut out = json!({"blocks":blocks});
    if let Some(s) = value.get("synthesis") {
        out["synthesis"] = s.clone();
    }
    Some(out)
}
pub fn blocks(
    options: &Value,
    args: &Value,
    mut provider: impl FnMut(&Value) -> Result<Value>,
) -> Result<Value> {
    anyhow::ensure!(
        options["mode"]
            .as_str()
            .unwrap_or(if options.get("schema").is_some() {
                "schema"
            } else {
                "blocks"
            })
            == "blocks",
        "LLM schema extraction is not yet implemented"
    );
    let batches = batches(options, args);
    if batches.is_empty() {
        return Ok(json!({"blocks":[],"summary":null,"raw":null}));
    }
    let mut blocks = vec![];
    let mut usage_history = vec![];
    let mut tokens = 0.0;
    let mut synthesis = Value::Null;
    for batch in batches {
        let prompt = block_prompt(options, args, &batch);
        let mut parsed = None;
        let mut usage = Value::Null;
        let mut last_error = None;
        for attempt in 0..=2 {
            let prompt = if attempt == 0 {
                prompt.clone()
            } else {
                format!(
                    "{prompt}\n\nRemember: return valid JSON only with \"blocks\" array and optional \"synthesis\"."
                )
            };
            let request = json!({"model":options["model"].as_str().unwrap_or("gpt-5.4-nano"),"temperature":number(options,"temperature",0.0),"prompt":prompt,"output":"json"});
            match provider(&request) {
                Ok(response) => {
                    if let Some(output) = block_output(&response["output"]) {
                        parsed = Some(output);
                        usage = response["usage"].clone();
                        break;
                    }
                }
                Err(error) => last_error = Some(error.to_string()),
            }
        }
        if let Some(parsed) = parsed {
            for row in parsed["blocks"].as_array().unwrap() {
                let content = row["content"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(separator(options));
                blocks.push(json!({"index":blocks.len(),"type":"llm-block","content":crate::content::trim(&content),"tags":row["tags"],"questions":row["questions"],"error":row["error"],"sourceUrl":args["url"],"raw":row}));
            }
            if let Some(s) = parsed.get("synthesis") {
                synthesis = s.clone();
            }
            tokens += usage["totalTokens"].as_f64().unwrap_or(0.0);
            usage_history.push(usage);
        } else {
            let message = last_error
                .map(|e| format!("Block extraction failed: {e}"))
                .unwrap_or_else(|| "Block extraction did not return valid JSON.".into());
            blocks.push(json!({"index":blocks.len(),"type":"llm-block","content":message,"tags":["error"],"questions":[],"error":true,"sourceUrl":args["url"]}));
            usage_history.push(Value::Null);
        }
    }
    Ok(
        json!({"summary":{"synthesis":synthesis,"blockCount":blocks.len(),"tokensUsed":if tokens==0.0{Value::Null}else{json!(tokens as u64)}},"blocks":blocks,"raw":{"usageHistory":usage_history}}),
    )
}

fn normalize_schema(schema: &Value) -> Value {
    let Some(object) = schema.as_object() else {
        return schema.clone();
    };
    let mut normalized = object.clone();
    if let Some(properties) = object.get("properties").and_then(Value::as_object) {
        normalized.insert(
            "properties".into(),
            Value::Object(
                properties
                    .iter()
                    .map(|(k, v)| (k.clone(), normalize_schema(v)))
                    .collect(),
            ),
        );
        normalized.insert(
            "required".into(),
            json!(properties.keys().collect::<Vec<_>>()),
        );
    }
    for key in ["items", "anyOf", "allOf", "oneOf", "not"] {
        if let Some(value) = object.get(key) {
            normalized.insert(
                key.into(),
                if let Some(values) = value.as_array() {
                    json!(values.iter().map(normalize_schema).collect::<Vec<_>>())
                } else {
                    normalize_schema(value)
                },
            );
        }
    }
    Value::Object(normalized)
}
fn sanitize(value: &Value, schema: &Value) -> Value {
    if value.is_null() || !schema.is_object() {
        return value.clone();
    }
    let has_type = |name: &str| {
        schema["type"] == name
            || schema["type"]
                .as_array()
                .is_some_and(|types| types.iter().any(|value| value == name))
    };
    if (has_type("array") || schema.get("items").is_some()) && value.is_array() {
        return json!(
            value
                .as_array()
                .unwrap()
                .iter()
                .map(|v| sanitize(v, &schema["items"]))
                .collect::<Vec<_>>()
        );
    }
    if !(has_type("object") || schema.get("properties").is_some()) || !value.is_object() {
        return value.clone();
    }
    let mut out = serde_json::Map::new();
    for (key, value) in value.as_object().unwrap() {
        if let Some(property) = schema["properties"].get(key) {
            out.insert(key.clone(), sanitize(value, property));
        } else if schema["additionalProperties"] != false {
            out.insert(
                key.clone(),
                sanitize(value, &schema["additionalProperties"]),
            );
        }
    }
    if let Some(properties) = schema["properties"].as_object() {
        for (key, property) in properties {
            if !out.contains_key(key)
                && let Some(default) = property.get("default")
            {
                out.insert(key.clone(), default.clone());
            }
        }
    }
    if let Some(properties) = schema["properties"].as_object() {
        let mut ordered = serde_json::Map::new();
        for key in properties.keys() {
            if let Some(value) = out.shift_remove(key) {
                ordered.insert(key.clone(), value);
            }
        }
        ordered.extend(out);
        return Value::Object(ordered);
    }
    Value::Object(out)
}
pub fn schema(
    options: &Value,
    args: &Value,
    mut provider: impl FnMut(&Value) -> Result<Value>,
) -> Result<Value> {
    let schema = options
        .get("schema")
        .context("LLM schema extraction requires a schema definition.")?;
    let validator = jsonschema::validator_for(schema).map_err(|e| anyhow::anyhow!("{e}"))?;
    let batches = batches(options, args);
    let content = batches.join(&separator(options).repeat(2));
    let content = crate::content::trim(&content);
    if content.is_empty() {
        return Ok(json!({"blocks":[],"summary":null,"raw":null}));
    }
    let mut parts=vec!["You extract structured data from web documents. Fill the provided JSON schema using only evidence from the content.".to_owned(),"Rules:".into(),"- Respond with valid JSON: { data: <schema>, confidence: number, notes: string | null }".into(),"- Follow the JSON schema exactly and never invent keys that are not declared.".into(),"- Attempt to populate every declared property; do not skip a property when evidence exists.".into(),"- If a declared property is missing or uncertain, return null for that property.".into(),"- Confidence should be between 0 and 1.".into()];
    if let Some(instruction) = options
        .get("instruction")
        .or_else(|| options.get("prompt"))
        .and_then(Value::as_str)
        .map(crate::content::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("\nUser instruction:\n{instruction}"));
    }
    parts.push(format!(
        "\nSchema (JSON Schema):\n{}",
        serde_json::to_string_pretty(schema)?
    ));
    if let Some(metadata) = args["metadata"].as_object() {
        let simple: serde_json::Map<String, Value> = metadata
            .iter()
            .filter(|(_, v)| !v.is_object() && !v.is_array())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !simple.is_empty() {
            parts.push(format!(
                "\nPage metadata:\n{}",
                serde_json::to_string_pretty(&simple)?
            ));
        }
    }
    if options["forceJson"] != false {
        parts.push("\nReturn the JSON object with no additional commentary.".into());
    }
    parts.push(format!("\nContent to analyse:\n```\n{content}\n```"));
    let base_prompt = parts.join("\n");
    let mut last_error = "Validation failed".to_owned();
    let mut last_output = Value::Null;
    for attempt in 0..=2 {
        let prompt = if attempt == 0 {
            base_prompt.clone()
        } else {
            format!(
                "{base_prompt}\n\nYour previous response failed schema validation.\nValidation error: {last_error}\nPrevious response JSON: {}\nReturn a corrected JSON object that matches exactly:\n{{ data: <schema>, confidence: number, notes: string | null }}\nEnsure required keys are present, and set missing values to null.",
                serde_json::to_string(&last_output)?
            )
        };
        let response = provider(
            &json!({"model":options["model"].as_str().unwrap_or("gpt-5.4-nano"),"temperature":number(options,"temperature",0.0),"prompt":prompt,"output":"schema","schema":{"type":"object","properties":{"data":normalize_schema(schema),"confidence":{"type":"number","minimum":0,"maximum":1},"notes":{"type":["string","null"]}},"required":["data","confidence","notes"],"additionalProperties":false}}),
        );
        match response {
            Err(error) => last_error = error.to_string(),
            Ok(response) => {
                let output = &response["output"];
                last_output = output.clone();
                let data = sanitize(&output["data"], schema);
                if let Some(error) = crate::schema_errors::message(&validator, &data, schema) {
                    last_error = error;
                    continue;
                }
                if !output["confidence"]
                    .as_f64()
                    .is_some_and(|v| (0.0..=1.0).contains(&v))
                    || !(output["notes"].is_null() || output["notes"].is_string())
                {
                    last_error = "Invalid schema response confidence or notes".into();
                    continue;
                }
                return Ok(
                    json!({"blocks":[{"index":0,"type":"schema","content":serde_json::to_string(&data)?,"data":data,"confidence":output["confidence"],"notes":output["notes"],"sourceUrl":args["url"]}],"summary":{"confidence":output["confidence"],"notes":output["notes"],"tokensUsed":response["usage"]["totalTokens"]},"raw":{"usage":response["usage"]}}),
                );
            }
        }
    }
    Ok(
        json!({"blocks":[{"index":0,"type":"schema-error","content":last_error,"error":true,"sourceUrl":args["url"]}],"summary":{"confidence":0,"notes":format!("Schema extraction failed: {last_error}"),"tokensUsed":null,"error":true},"raw":null}),
    )
}
pub fn run(options: &Value, args: &Value, provider: Provider) -> Result<Value> {
    if options["mode"] == "schema"
        || (options.get("mode").is_none() && options.get("schema").is_some())
    {
        schema(options, args, provider)
    } else {
        blocks(options, args, provider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_tables() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/llm-extraction-contract.json")).unwrap();
        for case in cases {
            let mut requests = vec![];
            let mut provider = |request: &Value| {
                requests.push(request.clone());
                if let Some(e) = case["response"]["error"].as_str() {
                    anyhow::bail!("{e}");
                }
                Ok(case["response"].clone())
            };
            let actual = if case["options"].get("schema").is_some() {
                schema(&case["options"], &case["args"], &mut provider)
            } else if case["options"]["preset"] == "llm" {
                blocks(&case["options"], &case["args"], &mut provider)
            } else {
                tables(&case["options"], &case["args"], &mut provider)
            }
            .unwrap();
            assert_eq!(actual, case["expected"], "{case}");
            // JSON numeric representations differ (0 versus 0.0), but requests otherwise match exactly.
            let expected = case["requests"].as_array().unwrap();
            assert_eq!(requests.len(), expected.len());
            for (a, b) in requests.iter().zip(expected) {
                assert_eq!(a["prompt"], b["prompt"]);
                assert_eq!(a["model"], b["model"]);
                assert_eq!(a["temperature"].as_f64(), b["temperature"].as_f64());
            }
        }
    }
}
