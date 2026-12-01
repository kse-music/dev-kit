use crate::engine::{Output, Request};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::Value;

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
    ensure!(
        matches!(r.action.as_str(), "format" | "run"),
        "不支持的 JSON 操作：{}",
        r.action
    );
    ensure!(!r.input.trim().is_empty(), "请先输入 JSON 内容");
    let value = parse(&r.input)?;
    let indent = match r.option("indent") {
        "tab" => "\t",
        "4" => "    ",
        _ => "  ",
    };
    Ok(Output::text(stringify(&value, indent)))
}
