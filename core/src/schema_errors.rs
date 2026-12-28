//! Zod-compatible diagnostics for the JSON Schema keywords used by extraction.
use jsonschema::error::{ValidationError, ValidationErrorKind as K};
use serde_json::{Value, json};
fn value_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
pub fn message(validator: &jsonschema::Validator, data: &Value, schema: &Value) -> Option<String> {
    let errors = validator.iter_errors(data).collect::<Vec<_>>();
    if errors.is_empty() {
        return None;
    }
    let issues = errors
        .iter()
        .map(|e| issue(e, data, schema))
        .collect::<Option<Vec<_>>>();
    Some(
        issues
            .and_then(|issues| serde_json::to_string_pretty(&issues).ok())
            .unwrap_or_else(|| errors[0].to_string()),
    )
}
fn issue(error: &ValidationError<'_>, data: &Value, schema: &Value) -> Option<Value> {
    let pointer = error.instance_path().to_string();
    let mut parent = data;
    let mut path = vec![];
    for part in pointer.split('/').skip(1) {
        let key = part.replace("~1", "/").replace("~0", "~");
        if parent.is_array() {
            let i = key.parse::<usize>().ok()?;
            path.push(json!(i));
            parent = &parent[i];
        } else {
            path.push(json!(key));
            parent = &parent[&key];
        }
    }
    let schema_path = error.schema_path().to_string();
    let current = schema
        .pointer(schema_path.rsplit_once('/').map(|(p, _)| p).unwrap_or(""))
        .unwrap_or(schema);
    match error.kind() {
        K::Required { property } => {
            path.push(property.clone());
            let property_schema = &current["properties"][property.as_str()?];
            if let Some(values) = property_schema["enum"].as_array() {
                return Some(enum_issue(values, &path));
            }
            let expected = property_schema["type"].as_str()?;
            let expected = if expected == "integer" {
                "number"
            } else {
                expected
            };
            Some(
                json!({"expected":expected,"code":"invalid_type","path":path,"message":format!("Invalid input: expected {expected}, received undefined")}),
            )
        }
        K::Type { .. } => {
            if let Some(types) = current["type"].as_array() {
                let received = value_type(error.instance().as_ref());
                let errors = types.iter().map(|t| {
                    let expected=t.as_str().unwrap_or("unknown");
                    json!([{"expected":expected,"code":"invalid_type","path":path,"message":format!("Invalid input: expected {expected}, received {received}")}])
                }).collect::<Vec<_>>();
                return Some(
                    json!({"code":"invalid_union","errors":errors,"path":path,"message":"Invalid input"}),
                );
            }
            let expected = current["type"].as_str()?;
            let received = value_type(error.instance().as_ref());
            if expected == "integer" && error.instance().is_number() {
                return Some(
                    json!({"expected":"int","format":"safeint","code":"invalid_type","path":path,"message":"Invalid input: expected int, received number"}),
                );
            }
            let expected = if expected == "integer" {
                "number"
            } else {
                expected
            };
            Some(
                json!({"expected":expected,"code":"invalid_type","path":path,"message":format!("Invalid input: expected {expected}, received {received}")}),
            )
        }
        K::AdditionalProperties { unexpected } => {
            let keys = unexpected
                .iter()
                .map(|key| serde_json::to_string(key).unwrap())
                .collect::<Vec<_>>()
                .join(", ");
            Some(
                json!({"code":"unrecognized_keys","keys":unexpected,"path":path,"message":format!("Unrecognized key{}: {keys}", if unexpected.len()==1 {""} else {"s"})}),
            )
        }
        K::Enum { options } => Some(enum_issue(options.as_array()?, &path)),
        K::MultipleOf { multiple_of } => Some(
            json!({"origin":"number","code":"not_multiple_of","divisor":current["multipleOf"],"path":path,"message":format!("Invalid number: must be a multiple of {multiple_of}")}),
        ),
        K::OneOfMultipleValid { .. } => Some(
            json!({"code":"invalid_union","errors":[],"inclusive":false,"path":path,"message":"Invalid input"}),
        ),
        K::Constant { expected_value } => Some(
            json!({"code":"invalid_value","values":[expected_value.as_ref()],"path":path,"message":format!("Invalid input: expected {expected_value}")}),
        ),
        K::Minimum { limit }
        | K::ExclusiveMinimum { limit }
        | K::Maximum { limit }
        | K::ExclusiveMaximum { limit } => {
            let small = matches!(error.kind(), K::Minimum { .. } | K::ExclusiveMinimum { .. });
            let inclusive = matches!(error.kind(), K::Minimum { .. } | K::Maximum { .. });
            let mut issue = json!({"origin":"number","code":if small{"too_small"}else{"too_big"}});
            issue[if small { "minimum" } else { "maximum" }] = limit.clone();
            issue["inclusive"] = json!(inclusive);
            issue["path"] = json!(path);
            issue["message"] = json!(format!(
                "Too {}: expected number to be {}{}{}",
                if small { "small" } else { "big" },
                if small { ">" } else { "<" },
                if inclusive { "=" } else { "" },
                limit
            ));
            Some(issue)
        }
        K::AnyOf { context } | K::OneOfNotValid { context } => {
            let errors = context
                .iter()
                .map(|branch| {
                    branch
                        .iter()
                        .map(|error| {
                            let mut child = issue(error, data, schema)?;
                            // Zod union branch diagnostics are relative to the union;
                            // jsonschema supplies absolute instance paths.
                            let child_path = child["path"].as_array_mut()?;
                            child_path.drain(..path.len().min(child_path.len()));
                            Some(child)
                        })
                        .collect::<Option<Vec<_>>>()
                })
                .collect::<Option<Vec<_>>>()?;
            Some(
                json!({"code":"invalid_union","errors":errors,"path":path,"message":"Invalid input"}),
            )
        }
        K::MinLength { limit }
        | K::MaxLength { limit }
        | K::MinItems { limit }
        | K::MaxItems { limit } => {
            let small = matches!(error.kind(), K::MinLength { .. } | K::MinItems { .. });
            let string = matches!(error.kind(), K::MinLength { .. } | K::MaxLength { .. });
            let origin = if string { "string" } else { "array" };
            let mut issue = json!({"origin":origin,"code":if small{"too_small"}else{"too_big"}});
            issue[if small { "minimum" } else { "maximum" }] = json!(limit);
            issue["inclusive"] = json!(true);
            issue["path"] = json!(path);
            issue["message"] = json!(format!(
                "Too {}: expected {origin} to have {}={limit} {}",
                if small { "small" } else { "big" },
                if small { ">" } else { "<" },
                if string { "characters" } else { "items" }
            ));
            Some(issue)
        }
        K::Pattern { pattern } => Some(
            json!({"origin":"string","code":"invalid_format","format":"regex","pattern":format!("/{pattern}/"),"path":path,"message":format!("Invalid string: must match pattern /{pattern}/")}),
        ),
        _ => None,
    }
}

fn enum_issue(values: &[Value], path: &[Value]) -> Value {
    let message = if values.len() == 1 {
        format!("Invalid input: expected {}", values[0])
    } else {
        format!(
            "Invalid option: expected one of {}",
            values
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("|")
        )
    };
    json!({"code":"invalid_value","values":values,"path":path,"message":message})
}
