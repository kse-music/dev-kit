use crate::engine::{Output, Request};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};
use std::{
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

static WORDS: LazyLock<regex::Regex> = LazyLock::new(|| {
    let words = r"a-zA-Z0-9_\u{AD}\u{C0}-\u{D6}\u{D8}-\u{F6}\u{F8}-\u{2C6}\u{2C8}-\u{2D7}\u{2DE}-\u{2FF}\u{1E00}-\u{1EFF}";
    regex::Regex::new(&format!(r"(\r?\n)|[{words}]+|[^\S\n\r]+|[^{words}]")).unwrap()
});

const LINE_BUDGET: Duration = Duration::from_millis(80);
const WORD_BUDGET: Duration = Duration::from_millis(60);
const WORD_LINE_BYTES: usize = 8 * 1024;

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
    Ok(())
}
struct Line {
    number: usize,
    text: String,
    from: usize,
}
impl Line {
    fn value(&self) -> Value {
        json!({"number":self.number,"text":self.text,"from":self.from})
    }
}
fn lines(text: &str, cancel: &AtomicBool) -> Result<Vec<Line>> {
    if text.is_empty() {
        return Ok(vec![]);
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut from = 0;
    text.split('\n')
        .enumerate()
        .map(|(i, s)| {
            check_cancel(cancel)?;
            let offset = from;
            from += s.encode_utf16().count() + 1;
            Ok(Line {
                number: i + 1,
                text: s.into(),
                from: offset,
            })
        })
        .collect()
}
fn parts(a: &str, b: &str, deadline: Instant) -> (Vec<Value>, Vec<Value>) {
    let a: Vec<_> = WORDS.find_iter(a).map(|m| m.as_str()).collect();
    let b: Vec<_> = WORDS.find_iter(b).map(|m| m.as_str()).collect();
    let mut left = Vec::new();
    let mut right = Vec::new();
    fn add(parts: &mut Vec<(String, bool)>, tokens: &[&str], changed: bool) {
        if tokens.is_empty() {
            return;
        }
        if let Some((text, _)) = parts
            .last_mut()
            .filter(|(_, was_changed)| *was_changed == changed)
        {
            for token in tokens {
                text.push_str(token);
            }
        } else {
            parts.push((tokens.concat(), changed));
        }
    }
    for op in capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(deadline)) {
        let (tag, old, new) = op.as_tag_tuple();
        if tag != DiffTag::Insert {
            add(&mut left, &a[old], tag != DiffTag::Equal);
        }
        if tag != DiffTag::Delete {
            add(&mut right, &b[new], tag != DiffTag::Equal);
        }
    }
    let values = |parts: Vec<(String, bool)>| {
        parts
            .into_iter()
            .map(|(text, changed)| json!({"value":text,"changed":changed}))
            .collect()
    };
    (values(left), values(right))
}
pub fn execute(r: &Request, cancel: &AtomicBool) -> Result<Output> {
    let left = lines(&r.input, cancel)?;
    let right = lines(&r.secondary, cancel)?;
    let a: Vec<_> = left.iter().map(|l| l.text.as_str()).collect();
    let b: Vec<_> = right.iter().map(|l| l.text.as_str()).collect();
    let mut rows = Vec::new();
    let mut removed = Vec::<usize>::new();
    let mut added = Vec::<usize>::new();
    let line_deadline = Instant::now() + LINE_BUDGET;
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(line_deadline));
    check_cancel(cancel)?;
    let word_deadline = Instant::now() + WORD_BUDGET;
    let mut limited = Instant::now() >= line_deadline;
    let mut flush = |removed: &mut Vec<usize>,
                     added: &mut Vec<usize>,
                     rows: &mut Vec<Value>|
     -> Result<()> {
        for i in 0..removed.len().max(added.len()) {
            check_cancel(cancel)?;
            let a = removed.get(i).map(|j| &left[*j]);
            let b = added.get(i).map(|j| &right[*j]);
            let (lp, rp) = match (a, b) {
                (Some(a), Some(b))
                    if a.text.len() + b.text.len() <= WORD_LINE_BYTES
                        && Instant::now() < word_deadline =>
                {
                    parts(
                        &a.text,
                        &b.text,
                        word_deadline.min(Instant::now() + Duration::from_millis(5)),
                    )
                }
                (Some(_), Some(_)) => {
                    limited = true;
                    (vec![], vec![])
                }
                (Some(a), None) if !a.text.is_empty() => {
                    (vec![json!({"value":a.text,"changed":true})], vec![])
                }
                (None, Some(b)) if !b.text.is_empty() => {
                    (vec![], vec![json!({"value":b.text,"changed":true})])
                }
                _ => (vec![], vec![]),
            };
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
        Ok(())
    };
    for op in ops {
        check_cancel(cancel)?;
        let (tag, old, new) = op.as_tag_tuple();
        match tag {
            DiffTag::Delete => removed.extend(old),
            DiffTag::Insert => added.extend(new),
            DiffTag::Replace => {
                removed.extend(old);
                added.extend(new);
            }
            DiffTag::Equal => {
                flush(&mut removed, &mut added, &mut rows)?;
                for i in 0..old.len() {
                    check_cancel(cancel)?;
                    rows.push(json!({"type":"equal","left":left[old.start+i].value(),"right":right[new.start+i].value(),"leftParts":[],"rightParts":[]}));
                }
            }
        }
    }
    flush(&mut removed, &mut added, &mut rows)?;
    let mut text = Vec::new();
    for row in &rows {
        check_cancel(cancel)?;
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
        message: if limited {
            "较大的变更按行显示。".into()
        } else {
            String::new()
        },
        details: Value::Object(serde_json::Map::from_iter([(
            "rows".into(),
            Value::Array(rows),
        )])),
        ..Default::default()
    })
}
