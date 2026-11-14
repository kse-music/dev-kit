use crate::engine::{Output, Request};
use anyhow::Result;
use serde_json::{Value, json};
use similar::{Algorithm, DiffTag, capture_diff_slices};
struct Line {
    number: usize,
    text: String,
    comparable: String,
    from: usize,
}
impl Line {
    fn value(&self) -> Value {
        json!({"number":self.number,"text":self.text,"comparable":self.comparable,"from":self.from})
    }
}
fn lines(text: &str, r: &Request) -> Vec<Line> {
    if text.is_empty() {
        return vec![];
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut from = 0;
    text.split('\n')
        .enumerate()
        .filter_map(|(i, s)| {
            let offset = from;
            from += s.encode_utf16().count() + 1;
            if r.option("ignoreBlankLines") == "true" && s.trim().is_empty() {
                return None;
            }
            let mut normalized = if r.option("ignoreWhitespace") == "true" {
                s.split_whitespace().collect::<Vec<_>>().join(" ")
            } else {
                s.into()
            };
            if r.option("ignoreCase") == "true" {
                normalized = normalized.to_lowercase();
            }
            Some(Line {
                number: i + 1,
                text: s.into(),
                comparable: normalized,
                from: offset,
            })
        })
        .collect()
}
fn parts(a: &str, b: &str) -> (Vec<Value>, Vec<Value>) {
    let words = r"a-zA-Z0-9_\u{AD}\u{C0}-\u{D6}\u{D8}-\u{F6}\u{F8}-\u{2C6}\u{2C8}-\u{2D7}\u{2DE}-\u{2FF}\u{1E00}-\u{1EFF}";
    let re = regex::Regex::new(&format!(r"(\r?\n)|[{words}]+|[^\S\n\r]+|[^{words}]")).unwrap();
    let a: Vec<_> = re.find_iter(a).map(|m| m.as_str()).collect();
    let b: Vec<_> = re.find_iter(b).map(|m| m.as_str()).collect();
    let mut left = Vec::new();
    let mut right = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &a, &b) {
        let (tag, old, new) = op.as_tag_tuple();
        if tag != DiffTag::Insert {
            for v in &a[old] {
                left.push(json!({"value":v,"changed":tag!=DiffTag::Equal}));
            }
        }
        if tag != DiffTag::Delete {
            for v in &b[new] {
                right.push(json!({"value":v,"changed":tag!=DiffTag::Equal}));
            }
        }
    }
    fn coalesce(parts: Vec<Value>) -> Vec<Value> {
        let mut joined: Vec<Value> = Vec::new();
        for part in parts {
            if let Some(last) = joined
                .last_mut()
                .filter(|last| last["changed"] == part["changed"])
            {
                last["value"] = format!(
                    "{}{}",
                    last["value"].as_str().unwrap(),
                    part["value"].as_str().unwrap()
                )
                .into();
            } else {
                joined.push(part);
            }
        }
        joined
    }
    (coalesce(left), coalesce(right))
}
pub fn execute(r: &Request) -> Result<Output> {
    let left = lines(&r.input, r);
    let right = lines(&r.secondary, r);
    let a: Vec<_> = left.iter().map(|l| l.comparable.as_str()).collect();
    let b: Vec<_> = right.iter().map(|l| l.comparable.as_str()).collect();
    let mut rows = Vec::new();
    let mut removed = Vec::<usize>::new();
    let mut added = Vec::<usize>::new();
    let flush = |removed: &mut Vec<usize>, added: &mut Vec<usize>, rows: &mut Vec<Value>| {
        for i in 0..removed.len().max(added.len()) {
            let a = removed.get(i).map(|j| &left[*j]);
            let b = added.get(i).map(|j| &right[*j]);
            let (lp, rp) = parts(
                a.map(|l| l.text.as_str()).unwrap_or(""),
                b.map(|l| l.text.as_str()).unwrap_or(""),
            );
            let mut row = json!({"type":if a.is_some()&&b.is_some(){"changed"}else if a.is_some(){"removed"}else{"added"},"leftParts":lp,"rightParts":rp});
            if let Some(a) = a {
                row["left"] = a.value();
            }
            if let Some(b) = b {
                row["right"] = b.value();
            }
            rows.push(row);
        }
        removed.clear();
        added.clear();
    };
    for op in capture_diff_slices(Algorithm::Myers, &a, &b) {
        let (tag, old, new) = op.as_tag_tuple();
        match tag {
            DiffTag::Delete => removed.extend(old),
            DiffTag::Insert => added.extend(new),
            DiffTag::Replace => {
                removed.extend(old);
                added.extend(new);
            }
            DiffTag::Equal => {
                flush(&mut removed, &mut added, &mut rows);
                for i in 0..old.len() {
                    rows.push(json!({"type":"equal","left":left[old.start+i].value(),"right":right[new.start+i].value(),"leftParts":[],"rightParts":[]}));
                }
            }
        }
    }
    flush(&mut removed, &mut added, &mut rows);
    let mut text = Vec::new();
    for row in &rows {
        if row["type"] == "equal" {
            text.push(format!("  {}", row["right"]["text"].as_str().unwrap_or("")));
        } else {
            if let Some(s) = row["left"]["text"].as_str() {
                text.push(format!("- {s}"));
            }
            if let Some(s) = row["right"]["text"].as_str() {
                text.push(format!("+ {s}"));
            }
        }
    }
    Ok(Output {
        text: text.join("\n"),
        details: json!({"rows":rows}),
        ..Default::default()
    })
}
