use crate::engine::{Output, Request};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Map, Value, json};

/// Preserve JSON.parse/JSON.stringify number and property-order semantics in Rust.
pub fn parse(source: &str) -> Result<Value> {
    let mut value: Value = serde_json::from_str(source)
        .map_err(|e| anyhow::anyhow!("第 {} 行，第 {} 列：{e}", e.line(), e.column()))?;
    fn normalize(v: &mut Value) {
        match v {
            Value::Number(n) => {
                let f = n.to_string().parse::<f64>().unwrap_or(f64::NAN);
                *v = if f.is_finite() {
                    serde_json::from_str(ryu_js::Buffer::new().format(if f == 0.0 {
                        0.0
                    } else {
                        f
                    }))
                    .unwrap()
                } else {
                    Value::Number(n.clone())
                };
            }
            Value::Array(a) => a.iter_mut().for_each(normalize),
            Value::Object(o) => {
                o.values_mut().for_each(normalize);
                let old = std::mem::take(o);
                let mut indexed: Vec<_> = old
                    .iter()
                    .filter_map(|(k, _)| array_index(k).map(|n| (n, k.clone())))
                    .collect();
                indexed.sort_by_key(|(n, _)| *n);
                for (_, k) in indexed {
                    o.insert(k.clone(), old[&k].clone());
                }
                for (k, v) in old {
                    o.entry(k).or_insert(v);
                }
            }
            _ => {}
        }
    }
    normalize(&mut value);
    Ok(value)
}
fn array_index(s: &str) -> Option<u32> {
    let n = s.parse::<u32>().ok()?;
    (n != u32::MAX && n.to_string() == s).then_some(n)
}
pub fn stringify(value: &Value, indent: &str) -> String {
    fn serializable(v: &Value) -> Value {
        match v {
            Value::Number(n) => {
                let f = n.to_string().parse::<f64>().unwrap_or(f64::NAN);
                if f.is_finite() {
                    serde_json::from_str(ryu_js::Buffer::new().format(if f == 0.0 {
                        0.0
                    } else {
                        f
                    }))
                    .unwrap()
                } else {
                    Value::Null
                }
            }
            Value::Array(a) => Value::Array(a.iter().map(serializable).collect()),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), serializable(v)))
                    .collect(),
            ),
            _ => v.clone(),
        }
    }
    let value = serializable(value);
    if indent.is_empty() {
        return serde_json::to_string(&value).unwrap();
    }
    let mut out = Vec::new();
    let format = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    value
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut out, format,
        ))
        .unwrap();
    String::from_utf8(out).unwrap()
}
pub fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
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
        Value::Object(_) => "[object Object]".into(),
        _ => stringify(v, ""),
    }
}
pub fn execute(r: &Request) -> Result<Output> {
    ensure!(!r.input.trim().is_empty(), "请先输入 JSON 内容");
    let value = parse(&r.input)?;
    let indent = match r.option("indent") {
        "tab" => "\t",
        "4" => "    ",
        _ => "  ",
    };
    if r.action == "validate" {
        let schema = parse(&r.secondary).context("Schema 格式无效")?;
        let validator = jsonschema::draft202012::options()
            .should_validate_formats(true)
            .build(&schema)
            .map_err(|e| anyhow::anyhow!("Schema 无效：{e}"))?;
        let errors: Vec<_> = validator
            .iter_errors(&value)
            .map(|e| {
                format!(
                    "{} {}",
                    if e.instance_path().as_str().is_empty() {
                        "/"
                    } else {
                        e.instance_path().as_str()
                    },
                    e
                )
            })
            .collect();
        ensure!(errors.is_empty(), "{}", errors.join("；"));
        return Ok(Output {
            text: r.secondary.clone(),
            message: "Schema 校验通过".into(),
            ..Default::default()
        });
    }
    let value = if r.action == "schema" {
        let mut schema = json!({"$schema":"https://json-schema.org/draft/2020-12/schema"});
        schema
            .as_object_mut()
            .unwrap()
            .extend(infer(&value).as_object().unwrap().clone());
        schema
    } else {
        value
    };
    Ok(Output::text(stringify(
        &value,
        if r.action == "minify" { "" } else { indent },
    )))
}
fn is_match(pattern: &str, text: &str) -> bool {
    regex::Regex::new(pattern).unwrap().is_match(text)
}
pub fn infer(v: &Value) -> Value {
    match v {
        Value::Null => json!({"type":"null"}),
        Value::Bool(_) => json!({"type":"boolean"}),
        Value::Number(_) => json!({"type":"number"}),
        Value::String(s) => {
            let mut schema = json!({"type":"string"});
            let format = if is_match(r"^[^@\s]+@[^@\s]+\.[^@\s]+$", s) {
                Some("email")
            } else if s.starts_with("http://") || s.starts_with("https://") {
                Some("uri")
            } else if is_match(r"^\d{4}-\d{2}-\d{2}T", s) {
                Some("date-time")
            } else if is_match(r"^\d{4}-\d{2}-\d{2}$", s) {
                Some("date")
            } else if is_match(
                r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$",
                s,
            ) {
                Some("uuid")
            } else {
                None
            };
            if let Some(f) = format {
                schema["format"] = f.into();
            }
            schema
        }
        Value::Object(o) => {
            json!({"type":"object","properties":o.iter().map(|(k,v)|(k.clone(),infer(v))).collect::<Map<_,_>>(),"required":o.keys().collect::<Vec<_>>(),"additionalProperties":false})
        }
        Value::Array(a) => {
            let mut unique = Vec::new();
            for v in a {
                let s = infer(v);
                if !unique
                    .iter()
                    .any(|old| stringify(old, "") == stringify(&s, ""))
                {
                    unique.push(s);
                }
            }
            let items = match unique.len() {
                0 => json!({}),
                1 => unique.remove(0),
                _ => json!({"anyOf":unique}),
            };
            json!({"type":"array","items":items})
        }
    }
}
