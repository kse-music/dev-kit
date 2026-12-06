use crate::engine::{Output, Request};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::{Number, Value};

/// Normalize numbers to IEEE-754 and order integer property names first.
pub fn parse(source: &str) -> Result<Value> {
    parse_and_normalize(source, false)
}

fn parse_and_normalize(source: &str, non_finite_to_null: bool) -> Result<Value> {
    let mut value: Value = serde_json::from_str(source)
        .map_err(|e| anyhow::anyhow!("第 {} 行，第 {} 列：{e}", e.line(), e.column()))?;
    fn normalize(v: &mut Value, non_finite_to_null: bool) {
        match v {
            Value::Number(n) => {
                if let Some(number) = normalized_number(n) {
                    *v = number;
                } else if non_finite_to_null {
                    *v = Value::Null;
                }
            }
            Value::Array(a) => a
                .iter_mut()
                .for_each(|item| normalize(item, non_finite_to_null)),
            Value::Object(o) => {
                o.values_mut()
                    .for_each(|item| normalize(item, non_finite_to_null));
                if o.len() < 2 || !o.keys().any(|key| array_index(key).is_some()) {
                    return;
                }
                let mut numbered = Vec::new();
                let mut named = Vec::new();
                for (key, value) in std::mem::take(o) {
                    if let Some(index) = array_index(&key) {
                        numbered.push((index, key, value));
                    } else {
                        named.push((key, value));
                    }
                }
                numbered.sort_unstable_by_key(|(index, _, _)| *index);
                o.extend(numbered.into_iter().map(|(_, key, value)| (key, value)));
                o.extend(named);
            }
            _ => {}
        }
    }
    normalize(&mut value, non_finite_to_null);
    Ok(value)
}

fn normalized_number(number: &Number) -> Option<Value> {
    number.as_f64().map(|f| {
        serde_json::from_str(ryu_js::Buffer::new().format(if f == 0.0 { 0.0 } else { f })).unwrap()
    })
}

fn array_index(s: &str) -> Option<u32> {
    match s.as_bytes() {
        [b'0'] => Some(0),
        [b'1'..=b'9', ..] => s.parse().ok().filter(|&index| index != u32::MAX),
        _ => None,
    }
}
pub fn stringify(value: &Value, indent: &str) -> String {
    fn serializable(v: &Value) -> Value {
        match v {
            Value::Number(n) => normalized_number(n).unwrap_or(Value::Null),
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
    ensure!(
        matches!(r.action.as_str(), "format" | "run"),
        "不支持的 JSON 操作：{}",
        r.action
    );
    ensure!(!r.input.trim().is_empty(), "请先输入 JSON 内容");
    let value = parse_and_normalize(&r.input, true)?;
    Ok(Output::text(serde_json::to_string_pretty(&value)?))
}
