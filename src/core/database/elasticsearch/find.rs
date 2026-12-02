use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ElasticsearchFind {
    pub must: String,
    pub should: String,
    pub must_not: String,
    pub order: String,
}

impl ElasticsearchFind {
    pub fn search(&self) -> Result<Value> {
        let mut groups = Map::new();
        for (key, label, source) in [
            ("must", "MUST", &self.must),
            ("should", "SHOULD", &self.should),
            ("must_not", "MUST_NOT", &self.must_not),
        ] {
            let clauses = (|| {
                split_clauses(source)?
                    .into_iter()
                    .map(predicate)
                    .collect::<Result<Vec<_>>>()
            })()
            .with_context(|| format!("{label} 条件无效"))?;
            if !clauses.is_empty() {
                groups.insert(key.into(), Value::Array(clauses));
            }
        }
        let mut search = if groups.is_empty() {
            json!({"query": {"match_all": {}}})
        } else {
            json!({"query": {"bool": groups}})
        };
        let sort = (|| {
            split_clauses(&self.order)?
                .into_iter()
                .map(sort_clause)
                .collect::<Result<Vec<_>>>()
        })()
        .context("ORDER 排序无效")?;
        if !sort.is_empty() {
            search["sort"] = Value::Array(sort);
        }
        Ok(search)
    }
}

fn split_clauses(source: &str) -> Result<Vec<&str>> {
    if source.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut clauses = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, ch) in source.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' && quoted {
            escaped = true;
        } else if ch == '"' {
            quoted = !quoted;
        } else if ch == ',' && !quoted {
            clauses.push(source[start..index].trim());
            start = index + 1;
        }
    }
    ensure!(!quoted, "字符串的双引号未闭合");
    clauses.push(source[start..].trim());
    ensure!(
        clauses.iter().all(|clause| !clause.is_empty()),
        "请补全逗号分隔的条件"
    );
    Ok(clauses)
}

fn predicate(clause: &str) -> Result<Value> {
    let split = clause
        .find(|ch: char| ch == '=' || ch.is_whitespace())
        .context("请输入字段、操作符和值，例如 name = hello")?;
    let (field, tail) = clause.split_at(split);
    ensure!(valid_field(field), "字段名无效");
    let tail = tail.trim_start();
    let (operator, value) = if let Some(value) = tail.strip_prefix('=') {
        ("match", value)
    } else {
        let (operator, value) = tail
            .split_once(char::is_whitespace)
            .context("请输入操作符和值，例如 tag term active")?;
        let operator = if operator.eq_ignore_ascii_case("term") {
            "term"
        } else if operator.eq_ignore_ascii_case("match") {
            "match"
        } else {
            anyhow::bail!("操作符须为 =、match 或 term");
        };
        (operator, value)
    };
    let value = value.trim();
    ensure!(!value.is_empty(), "请填写筛选值");
    let value = if value.starts_with('"') {
        Value::String(serde_json::from_str(value).context("请输入有效的双引号字符串")?)
    } else {
        match serde_json::from_str::<Value>(value) {
            Ok(value @ (Value::Number(_) | Value::Bool(_))) => value,
            _ => Value::String(value.into()),
        }
    };
    Ok(json!({ (operator): { (field): value } }))
}

fn sort_clause(clause: &str) -> Result<Value> {
    let mut parts = clause.split_whitespace();
    let (Some(field), Some(direction), None) = (parts.next(), parts.next(), parts.next()) else {
        anyhow::bail!("请输入字段和排序方向，例如 createdAt desc");
    };
    ensure!(valid_field(field), "排序字段名无效");
    let direction = direction.to_ascii_lowercase();
    ensure!(
        matches!(direction.as_str(), "asc" | "desc"),
        "排序方向须为 asc 或 desc"
    );
    Ok(json!({ (field): direction }))
}

fn valid_field(field: &str) -> bool {
    !field.is_empty() && !field.contains(['=', '<', '>', '!', '"', '\''])
}
