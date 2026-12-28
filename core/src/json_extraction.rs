//! Schema extraction over a native HTML selector engine. Only caller-provided
//! computed expressions execute in an embedded ECMAScript interpreter.
use crate::content::trim;
use anyhow::{Result, anyhow};
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value, json};
fn normalize(selector: &str, xpath: bool) -> String {
    let mut s = trim(selector).to_owned();
    if !xpath {
        return s;
    }
    if s == "." || s == "./" {
        return String::new();
    }
    for prefix in ["./", ".//", "//", "/"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_owned();
        }
    }
    s = s
        .replace("//", " __DESCENDANT__ ")
        .replace('/', " __CHILD__ ");
    let classes = |v: &str| {
        v.split(crate::content::space)
            .filter(|s| !s.is_empty())
            .map(|s| format!(".{s}"))
            .collect::<String>()
    };
    for (pattern, kind) in [
        (r#"contains\(@class,\s*['"]([^'"]+)['"]\)"#, 0),
        (r#"contains\(@([\w:-]+),\s*['"]([^'"]+)['"]\)"#, 1),
        (r#"\[@([\w:-]+)=['"]([^'"]+)['"]\]"#, 2),
        (r"\[(\d+)\]", 3),
        (r"position\(\)\s*=\s*(\d+)", 3),
    ] {
        s = regex::Regex::new(pattern)
            .unwrap()
            .replace_all(&s, |c: &regex::Captures| match kind {
                0 => classes(&c[1]),
                1 => format!("[{}*=\"{}\"]", &c[1], &c[2]),
                2 => {
                    if &c[1] == "class" {
                        classes(&c[2])
                    } else {
                        format!("[{}=\"{}\"]", &c[1], &c[2])
                    }
                }
                _ => format!(":nth-of-type({})", &c[1]),
            })
            .into_owned();
    }
    s = s
        .split_whitespace()
        .map(|t| match t {
            "__DESCENDANT__" => " ",
            "__CHILD__" => " > ",
            _ => t,
        })
        .collect::<Vec<_>>()
        .join(" ");
    s = regex::Regex::new(r"\s*>\s*")
        .unwrap()
        .replace_all(&s, " > ")
        .into_owned();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn parse_selector(input: &str) -> Result<Selector> {
    let input = regex::Regex::new(r"\[([\w-]+)\s*!=\s*([^]]+)\]")
        .unwrap()
        .replace_all(input, ":not([$1=$2])");
    let input = input.as_ref();
    // css-select accepts dotted attribute names; XPath's reference adapter can
    // produce these literally (e.g. div[.item]), rather than class selectors.
    let fixed = regex::Regex::new(r"\[([.][\w.-]+)\]")
        .unwrap()
        .replace_all(input, |c: &regex::Captures| {
            format!("[{}]", c[1].replace('.', "\\."))
        });
    Selector::parse(&fixed).map_err(|e| anyhow!("Invalid extraction selector: {e:?}"))
}
fn ordered(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys = map.keys().collect::<Vec<_>>();
            keys.sort_by_key(|k| {
                k.parse::<u32>()
                    .ok()
                    .filter(|n| *n < u32::MAX && n.to_string() == ***k)
                    .map(|n| (false, n))
                    .unwrap_or((true, 0))
            });
            Value::Object(
                keys.into_iter()
                    .map(|k| (k.clone(), ordered(&map[k])))
                    .collect(),
            )
        }
        Value::Array(v) => Value::Array(v.iter().map(ordered).collect()),
        _ => value.clone(),
    }
}
fn position_selector(input: &str) -> (String, Option<isize>) {
    let re = regex::Regex::new(r":(?:eq|nth)\((-?\d+)\)$").unwrap();
    if let Some(c) = re.captures(input) {
        let index = c[1].parse().ok();
        let prefix = &input[..c.get(0).unwrap().start()];
        return (
            if prefix.is_empty() {
                "*".into()
            } else {
                prefix.into()
            },
            index,
        );
    }
    (input.into(), None)
}
fn position_filter<T: Copy>(items: Vec<T>, position: Option<isize>) -> Vec<T> {
    let Some(pos) = position else {
        return items;
    };
    let pos = if pos < 0 {
        items.len() as isize + pos
    } else {
        pos
    };
    if pos < 0 {
        vec![]
    } else {
        items.get(pos as usize).copied().into_iter().collect()
    }
}
fn content_selector(input: &str, context: ElementRef) -> String {
    // Expand text predicates into native CSS paths, so they retain their position
    // inside combinators and :not/:has rather than filtering the final result.
    let re =
        regex::Regex::new(r#":(contains|icontains)\((?:"([^"]*)"|'([^']*)'|([^()]*))\)"#).unwrap();
    if !re.is_match(input) {
        return input.into();
    }
    let mut root = context;
    while let Some(parent) = root.parent().and_then(ElementRef::wrap) {
        root = parent;
    }
    re.replace_all(input, |c: &regex::Captures| {
        let text = c
            .get(2)
            .or_else(|| c.get(3))
            .or_else(|| c.get(4))
            .map(|m| m.as_str())
            .unwrap_or("");
        let insensitive = &c[1] == "icontains";
        let paths = root
            .descendants()
            .filter_map(ElementRef::wrap)
            .filter(|n| {
                let value = n.text().collect::<String>();
                if insensitive {
                    value.to_lowercase().contains(&text.to_lowercase())
                } else {
                    value.contains(text)
                }
            })
            .map(|mut n| {
                let mut parts = vec![];
                loop {
                    let index = n.prev_siblings().filter(|s| s.value().is_element()).count() + 1;
                    parts.push(format!("{}:nth-child({})", n.value().name(), index));
                    let Some(parent) = n.parent().and_then(ElementRef::wrap) else {
                        break;
                    };
                    n = parent;
                }
                parts.reverse();
                parts.join(" > ")
            })
            .collect::<Vec<_>>();
        if paths.is_empty() {
            ":not(*)".into()
        } else {
            format!(":is({})", paths.join(","))
        }
    })
    .into_owned()
}
fn tag(el: &ElementRef) -> bool {
    !["script", "style"].contains(&el.value().name())
}
fn select<'a>(
    el: ElementRef<'a>,
    selector: Option<&str>,
    xpath: bool,
) -> Result<Vec<ElementRef<'a>>> {
    let raw = selector.unwrap_or("");
    let normalized = normalize(raw, xpath);
    if normalized.is_empty() {
        return Ok(if raw.is_empty() { vec![el] } else { vec![] });
    }
    let normalized = if normalized.starts_with(['>', '+', '~']) {
        format!(":scope {normalized}")
    } else {
        normalized
    };
    let (normalized, position) = position_selector(&normalized);
    let normalized = content_selector(&normalized, el);
    let selector = parse_selector(&normalized)?;
    let mut result = vec![];
    if selector.matches_with_scope(&el, Some(el)) && tag(&el) {
        result.push(el);
    }
    result = position_filter(result, position);
    result.extend(position_filter(
        el.select(&selector).filter(tag).collect(),
        position,
    ));
    Ok(result)
}
fn js(script: &str) -> Option<Value> {
    use boa_engine::{Context, Source};
    let mut context = Context::default();
    context
        .runtime_limits_mut()
        .set_loop_iteration_limit(100_000);
    context.runtime_limits_mut().set_recursion_limit(128);
    let result = context.eval(Source::from_bytes(script)).ok()?;
    let text = result.as_string()?.to_std_string_escaped();
    serde_json::from_str(&text).ok()
}
fn single(context: ElementRef, field: &Value, xpath: bool) -> Result<Option<Value>> {
    let nodes = select(context, field["selector"].as_str(), xpath)?;
    let node = nodes.first().copied().unwrap_or(context);
    let text = node.text().collect::<String>();
    let default = field.get("default").cloned();
    let mut value = match field["type"].as_str().unwrap_or("") {
        "attribute" => field["attribute"]
            .as_str()
            .filter(|s| !s.is_empty())
            .and_then(|a| node.attr(a))
            .map(|s| json!(s))
            .or(default.clone()),
        "html" => Some(json!(node.html())),
        "regex" => {
            let pattern = field["pattern"].as_str().unwrap_or("");
            let flags = field["flags"].as_str().unwrap_or("");
            let mut used = std::collections::HashSet::new();
            if pattern.is_empty() {
                None
            } else if !flags
                .chars()
                .all(|c| "dgimsuvy".contains(c) && used.insert(c))
                || flags.contains('u') && flags.contains('v')
            {
                default.clone()
            } else {
                let units = text.encode_utf16().collect::<Vec<_>>();
                let found = regress::Regex::with_flags(pattern, flags)
                    .ok()
                    .and_then(|re| {
                        if flags.contains('u') || flags.contains('v') {
                            re.find_from_utf16(&units, 0).next()
                        } else {
                            re.find_from_ucs2(&units, 0).next()
                        }
                    });
                found
                    .filter(|m| !flags.contains('y') || m.range.start == 0)
                    .map(|m| {
                        json!(String::from_utf16_lossy(
                            &units[m.captures.first().and_then(Clone::clone).unwrap_or(m.range)]
                        ))
                    })
                    .or(default.clone())
            }
        }
        _ => Some(json!(trim(&text))),
    };
    if let Some(Value::String(s)) = &mut value {
        *s = match field["transform"].as_str().unwrap_or("") {
            "lowercase" => s.to_lowercase(),
            "uppercase" => s.to_uppercase(),
            "strip" => trim(s).to_owned(),
            _ => s.clone(),
        };
    }
    Ok(value.filter(|v| !v.is_null()).or(default))
}
fn fields(el: ElementRef, definitions: &[Value], xpath: bool) -> Result<Map<String, Value>> {
    let mut item = Map::new();
    for field in definitions {
        let nested = field["fields"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let value = match field["type"].as_str().unwrap_or("") {
            "nested" | "nested_list" => {
                let targets = select(el, field["selector"].as_str(), xpath)?;
                if targets.is_empty() {
                    field.get("default").cloned()
                } else if field["type"] == "nested" {
                    Some(Value::Object(fields(targets[0], nested, xpath)?))
                } else {
                    Some(Value::Array(
                        targets
                            .into_iter()
                            .map(|n| fields(n, nested, xpath).map(Value::Object))
                            .collect::<Result<_>>()?,
                    ))
                }
            }
            "list" => Some(Value::Array(
                select(el, field["selector"].as_str(), xpath)?
                    .into_iter()
                    .map(|n| {
                        let mut result = Map::new();
                        for child in nested {
                            if let Some(v) = single(n, child, xpath)? {
                                result.insert(
                                    child["name"].as_str().unwrap_or("undefined").into(),
                                    v,
                                );
                            }
                        }
                        Ok(Value::Object(result))
                    })
                    .collect::<Result<_>>()?,
            )),
            "computed" => {
                let output=field["expression"].as_str().filter(|s|!s.is_empty()).and_then(|expr|{
     let code=format!("(function(){{const item={};let value;try{{value=(new Function('item',{}))(item);}}catch(e){{}}return JSON.stringify({{item,value,nullish:value==null}});}})()",serde_json::to_string(&item).unwrap(),json!(format!("with(item) {{ return {expr}; }}")));
     js(&code)
    });
                if let Some(updated) = output.as_ref().and_then(|v| v["item"].as_object()) {
                    item = updated.clone();
                }
                output
                    .and_then(|v| {
                        if v["nullish"] == true {
                            None
                        } else {
                            v.get("value").cloned()
                        }
                    })
                    .or_else(|| field.get("default").cloned())
            }
            _ => single(el, field, xpath)?,
        };
        if let Some(value) = value {
            item.insert(field["name"].as_str().unwrap_or("undefined").into(), value);
        }
    }
    Ok(item)
}
pub fn run(strategy: &Value, args: &Value) -> Result<Value> {
    let xpath = strategy["preset"] == "json-xpath";
    let schema = &strategy["schema"];
    let source = args["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !trim(s).is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let base = normalize(schema["baseSelector"].as_str().unwrap_or(""), xpath);
    if source.is_empty() || base.is_empty() {
        return Ok(json!({"blocks":[],"summary":null,"raw":null}));
    }
    let document = Html::parse_document(&source);
    let (base, position) = position_selector(&base);
    let base = content_selector(&base, document.root_element());
    let selector = parse_selector(&base)?;
    let mut items = vec![];
    for el in position_filter(document.select(&selector).filter(tag).collect(), position) {
        let mut item = Map::new();
        for field in schema["baseFields"].as_array().into_iter().flatten() {
            if let Some(v) = single(el, field, xpath)? {
                item.insert(field["name"].as_str().unwrap_or("undefined").into(), v);
            }
        }
        item.extend(fields(
            el,
            schema["fields"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            xpath,
        )?);
        if !item.is_empty() {
            items.push(Value::Object(item));
        }
    }
    let name = if xpath {
        "JsonXPathExtractionStrategy"
    } else {
        "JsonCssExtractionStrategy"
    };
    let blocks=items.iter().enumerate().map(|(index,data)|json!({"index":index,"type":name,"content":ordered(data).to_string(),"data":data,"sourceUrl":args["url"]})).collect::<Vec<_>>();
    Ok(json!({"summary":{"itemCount":blocks.len()},"blocks":blocks,"raw":items}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn computed_expressions_have_execution_limits() {
        let strategy = json!({"preset":"json-css","schema":{"baseSelector":"p","fields":[{"name":"value","type":"computed","expression":"(() => { while(true){} })()","default":"limited"}]}});
        let result = run(
            &strategy,
            &json!({"url":"https://example.com","sections":["<p>X</p>"]}),
        )
        .unwrap();
        assert_eq!(result["raw"], json!([{"value":"limited"}]));
    }
    #[test]
    fn reference_schemas() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/json-extraction-contract.json"))
                .unwrap();
        for (i, case) in cases.into_iter().enumerate() {
            assert_eq!(
                crate::extraction::input_format(&case["strategy"]),
                case["inputFormat"].as_str().unwrap()
            );
            let result = run(&case["strategy"], &case["args"]);
            if case["error"] == true {
                assert!(result.is_err(), "case {i}: {case}");
            } else {
                assert_eq!(
                    result.unwrap_or_else(|e| panic!("case {i}: {e}: {case}")),
                    case["expected"],
                    "case {i}: {case}"
                );
            }
        }
    }
}
