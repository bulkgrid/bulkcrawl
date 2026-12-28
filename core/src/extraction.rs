//! Native extraction presets and input preparation; custom strategies use the callback bridge.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub strategy: Option<Value>,
    pub force_extraction: bool,
}
pub fn input_format(strategy: &Value) -> &str {
    if strategy["preset"] == "noop" {
        return "chunk";
    }
    strategy["inputFormat"].as_str().unwrap_or_else(|| {
        if strategy["preset"] == "json-xpath" {
            return "rawHtml";
        }
        if ["regex", "tables", "tables-llm", "json-css", "json-xpath"]
            .contains(&strategy["preset"].as_str().unwrap_or(""))
        {
            "cleanHtml"
        } else {
            "markdown"
        }
    })
}
pub fn prepare(result: &crate::contract::CrawlResult, config: &Config) -> Option<Value> {
    let strategy = config.strategy.as_ref()?;
    let data = result.data.as_ref()?;
    if data
        .content
        .extracted_content
        .as_ref()
        .is_some_and(|v| !v.is_null() && v != false)
        && !config.force_extraction
    {
        return None;
    }
    let sections = match input_format(strategy) {
        "chunk" => data
            .content
            .chunks
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|c| c["content"].as_str().unwrap_or("").to_owned())
            .collect::<Vec<_>>(),
        format => {
            let content = match format {
                "rawHtml" => data.raw_html.as_ref(),
                "cleanHtml" => data.content.clean_html.as_ref(),
                "compactMarkdown" => data
                    .content
                    .compact_markdown
                    .as_ref()
                    .or(data.content.markdown.as_ref()),
                _ => data.content.markdown.as_ref(),
            };
            content.map(|c| vec![c.content.clone()]).unwrap_or_default()
        }
    };
    if sections.is_empty() {
        return None;
    }
    let mut args = json!({"url":result.url,"sections":sections,"metadata":data.content.metadata});
    if let Some(chunks) = &data.content.chunks {
        args["chunks"] = chunks.clone();
    }
    Some(args)
}
pub fn run(strategy: &Value, args: &Value) -> Result<Option<Value>> {
    let sections = args["sections"].as_array().cloned().unwrap_or_default();
    match strategy["preset"].as_str().unwrap_or("") {
        "noop" => Ok(Some(
            json!({"blocks":sections.into_iter().enumerate().map(|(i,s)|json!({"index":i,"content":s})).collect::<Vec<_>>(),"summary":null,"raw":null}),
        )),
        "regex" => {
            let Some(patterns) = strategy["patterns"].as_object() else {
                return Ok(None);
            };
            let source = sections
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            let units = source.encode_utf16().collect::<Vec<_>>();
            let flags = strategy["flags"].as_str().unwrap_or("gmi");
            let mut matches = serde_json::Map::new();
            for (label, pattern) in patterns {
                let mut results = vec![];
                let mut used = std::collections::HashSet::new();
                let valid_flags = flags
                    .chars()
                    .all(|c| "dgimsuvy".contains(c) && used.insert(c))
                    && !(flags.contains('u') && flags.contains('v'));
                if let Some(regex) = pattern
                    .as_str()
                    .filter(|_| valid_flags)
                    .and_then(|p| regress::Regex::with_flags(p, flags).ok())
                {
                    // RegExp matchAll is global even when the caller omitted g.
                    let unicode = flags.contains('u') || flags.contains('v');
                    let found = if unicode {
                        regex.find_from_utf16(&units, 0).collect::<Vec<_>>()
                    } else {
                        regex.find_from_ucs2(&units, 0).collect::<Vec<_>>()
                    };
                    let mut cursor = 0;
                    for found in found {
                        if flags.contains('y') && found.range.start != cursor {
                            break;
                        }
                        cursor = found.range.end;
                        if found.range.is_empty() {
                            cursor += if unicode
                                && units
                                    .get(cursor)
                                    .is_some_and(|n| (0xd800..=0xdbff).contains(n))
                                && units
                                    .get(cursor + 1)
                                    .is_some_and(|n| (0xdc00..=0xdfff).contains(n))
                            {
                                2
                            } else {
                                1
                            };
                        }
                        let capture = if found.captures.is_empty() {
                            Some(found.range)
                        } else {
                            found.captures[0].clone()
                        };
                        results.push(
                            capture
                                .map(|r| String::from_utf16_lossy(&units[r]))
                                .unwrap_or_default(),
                        );
                    }
                }
                matches.insert(label.clone(), json!(results));
            }
            let content = serde_json::to_string(&matches)?;
            Ok(Some(
                json!({"blocks":[{"index":0,"type":"regex","content":content,"data":matches,"sourceUrl":args["url"]}],"summary":{"patternCount":patterns.len()},"raw":matches}),
            ))
        }
        "tables" => {
            let mut blocks = vec![];
            for (section_index, section) in sections.iter().enumerate() {
                let Some(section) = section.as_str().filter(|s| !s.is_empty()) else {
                    continue;
                };
                let root = crate::content::parser::parse(section);
                let mut nodes = vec![];
                root.elements(&mut nodes);
                for table in nodes.iter().filter(|n| n.name == "table") {
                    let mut descendants = vec![];
                    for child in &table.children {
                        child.elements(&mut descendants);
                    }
                    let mut rows = vec![];
                    for row in descendants.iter().filter(|n| n.name == "tr") {
                        let cells = row
                            .children
                            .iter()
                            .filter(|n| ["th", "td"].contains(&n.name.as_str()))
                            .map(|n| crate::content::trim(&n.text()).to_owned())
                            .collect::<Vec<_>>();
                        if !cells.is_empty() {
                            rows.push(cells);
                        }
                    }
                    if rows.is_empty() {
                        continue;
                    }
                    let header = rows.remove(0);
                    let caption = if strategy["includeCaptions"] != false {
                        descendants
                            .iter()
                            .find(|n| n.name == "caption")
                            .map(|n| crate::content::trim(&n.text()).to_owned())
                            .filter(|s| !s.is_empty())
                    } else {
                        None
                    };
                    let content = serde_json::to_string(&json!({"headers":header,"rows":rows}))?;
                    blocks.push(json!({"index":blocks.len(),"type":"table","content":content,"headers":header,"rows":rows,"caption":caption,"sourceSection":section_index}));
                }
            }
            Ok(Some(
                json!({"summary":{"tableCount":blocks.len()},"blocks":blocks,"raw":null}),
            ))
        }
        "json-css" | "json-xpath" => Ok(Some(crate::json_extraction::run(strategy, args)?)),
        "cosine" => Ok(Some(crate::cosine::run(
            strategy,
            args,
            crate::ai::embeddings,
        ))),
        "tables-llm" => Ok(Some(crate::llm_extraction::tables(
            strategy,
            args,
            crate::ai::structured,
        )?)),
        "llm" => Ok(Some(crate::llm_extraction::run(
            strategy,
            args,
            crate::ai::structured,
        )?)),
        _ => Ok(None),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_presets() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/extraction-contract.json")).unwrap();
        for case in cases {
            assert_eq!(input_format(&case["strategy"]), case["inputFormat"]);
            let actual = if case["strategy"]["preset"] == "cosine" {
                crate::cosine::run(&case["strategy"], &case["args"], |_, _| {
                    anyhow::bail!("fixture provider unavailable")
                })
            } else {
                run(&case["strategy"], &case["args"]).unwrap().unwrap()
            };
            fn compare(a: &Value, b: &Value) {
                match (a, b) {
                    (Value::Number(a), Value::Number(b)) => assert!(
                        (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 1e-12,
                        "{a} != {b}"
                    ),
                    (Value::Array(a), Value::Array(b)) => {
                        assert_eq!(a.len(), b.len());
                        for (a, b) in a.iter().zip(b) {
                            compare(a, b)
                        }
                    }
                    (Value::Object(a), Value::Object(b)) => {
                        assert_eq!(a.len(), b.len());
                        for (k, v) in a {
                            compare(v, &b[k])
                        }
                    }
                    _ => assert_eq!(a, b),
                }
            }
            compare(&actual, &case["expected"]);
        }
    }
}
