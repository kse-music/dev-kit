use super::*;
use crate::database::catalog::edit::{CommitOutcome, EditMetadata, EditValue, RowChange};
use crate::database::nosql::editing::{
    WriteFailure, cell_text, edit_metadata, edit_text, write_failure,
};
use serde_json::Value;
pub(super) const SNAPSHOT: &str = include_str!("snapshot.lua");
const COMMIT: &str = include_str!("commit.lua");
pub(super) fn metadata() -> EditMetadata {
    edit_metadata(
        &[
            ("key", false, false),
            ("type", false, false),
            ("value", false, false),
            ("ttl", false, false),
            ("version", true, false),
        ],
        1,
        vec![0, 1],
    )
}
fn bytes_json(bytes: &[u8]) -> Value {
    match std::str::from_utf8(bytes) {
        Ok(value) => Value::String(value.into()),
        Err(_) => serde_json::json!({"$binary":hex::encode(bytes)}),
    }
}
fn json_bytes(value: &Value) -> Result<Vec<u8>> {
    if let Some(text) = value.as_str() {
        return Ok(text.as_bytes().to_vec());
    }
    let object = value
        .as_object()
        .context("值必须是字符串或 {$binary:十六进制} 对象")?;
    ensure!(object.len() == 1, "二进制对象只能包含 $binary");
    Ok(hex::decode(
        object
            .get("$binary")
            .and_then(Value::as_str)
            .context("缺少 $binary 十六进制内容")?,
    )
    .context("二进制十六进制格式错误")?)
}
fn redis_bytes(value: &RedisValue) -> Result<Vec<u8>> {
    match value {
        RedisValue::BulkString(value) => Ok(value.clone()),
        RedisValue::SimpleString(value) => Ok(value.as_bytes().to_vec()),
        _ => anyhow::bail!("Redis 返回了无效的字节值"),
    }
}
fn array(value: &RedisValue) -> Result<&[RedisValue]> {
    match value {
        RedisValue::Array(values) => Ok(values),
        _ => anyhow::bail!("Redis 返回了无效的数组"),
    }
}
fn pairs(values: &[RedisValue]) -> Result<Value> {
    ensure!(values.len().is_multiple_of(2), "Redis 键值对响应不完整");
    Ok(Value::Array(
        values
            .chunks_exact(2)
            .map(|pair| {
                Ok(Value::Array(
                    pair.iter()
                        .map(|value| Ok(bytes_json(&redis_bytes(value)?)))
                        .collect::<Result<_>>()?,
                ))
            })
            .collect::<Result<_>>()?,
    ))
}
pub(super) fn snapshot_row(key: Vec<u8>, snapshot: RedisValue) -> Result<Option<Vec<Cell>>> {
    if snapshot == RedisValue::Nil {
        return Ok(None);
    }
    let values = array(&snapshot)?;
    ensure!(values.len() == 4, "Redis 键快照不完整");
    let kind = String::from_utf8(redis_bytes(&values[0])?)?;
    let RedisValue::Int(ttl) = values[1] else {
        anyhow::bail!("Redis 过期时间格式错误")
    };
    let payload = match kind.as_str() {
        "string" => value_cell(&values[3]),
        "list" | "set" => Cell::Text(serde_json::to_string_pretty(&Value::Array(
            array(&values[3])?
                .iter()
                .map(|value| Ok(bytes_json(&redis_bytes(value)?)))
                .collect::<Result<_>>()?,
        ))?),
        "hash" | "zset" => Cell::Text(serde_json::to_string_pretty(&pairs(array(&values[3])?)?)?),
        "stream" => {
            let entries = array(&values[3])?.iter().map(|entry| -> Result<Value> {
                let entry = array(entry)?;
                ensure!(entry.len() == 2, "Redis stream 条目格式错误");
                Ok(serde_json::json!({"id": String::from_utf8(redis_bytes(&entry[0])?)?, "fields": pairs(array(&entry[1])?)?}))
            }).collect::<Result<Vec<_>>>()?;
            Cell::Text(serde_json::to_string_pretty(&entries)?)
        }
        _ => value_cell(&values[3]),
    };
    Ok(Some(vec![
        value_cell(&RedisValue::BulkString(key)),
        Cell::Text(kind),
        payload,
        Cell::Text(if ttl < 0 { ttl } else { (ttl + 999) / 1000 }.to_string()),
        value_cell(&values[2]),
    ]))
}
struct RedisEdit {
    key: Vec<u8>,
    mode: &'static str,
    expected: String,
    ttl: String,
    kind: String,
    commands: Vec<Vec<Vec<u8>>>,
}
fn cell_bytes(cell: &Cell) -> Result<Vec<u8>> {
    match cell {
        Cell::Text(value) => Ok(value.as_bytes().to_vec()),
        Cell::Binary(value) => Ok(value.clone()),
        Cell::Null => anyhow::bail!("键和值不能为 NULL"),
    }
}
fn value_bytes(value: &EditValue) -> Result<Vec<u8>> {
    match value {
        EditValue::Value(cell) => cell_bytes(cell),
        _ => anyhow::bail!("请填写键和值"),
    }
}
fn sequence(text: &str) -> Result<Vec<Value>> {
    match serde_json::from_str(text).context("集合值必须是 JSON 数组")? {
        Value::Array(values) => Ok(values),
        _ => anyhow::bail!("集合值必须是 JSON 数组"),
    }
}
fn stream_entries(text: &str) -> Result<Vec<(String, Vec<Vec<u8>>)>> {
    sequence(text)?
        .into_iter()
        .map(|value| {
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("*")
                .to_string();
            let fields = value
                .get("fields")
                .and_then(Value::as_array)
                .context("stream 条目必须包含 fields 键值对数组")?;
            ensure!(!fields.is_empty(), "stream fields 不能为空");
            let mut args = Vec::new();
            for pair in fields {
                let pair = pair
                    .as_array()
                    .filter(|pair| pair.len() == 2)
                    .context("fields 每项必须有字段和值")?;
                args.extend([json_bytes(&pair[0])?, json_bytes(&pair[1])?]);
            }
            Ok((id, args))
        })
        .collect()
}
fn commands(kind: &str, value: &EditValue, original: Option<&[Cell]>) -> Result<Vec<Vec<Vec<u8>>>> {
    if kind == "string" {
        return Ok(vec![vec![b"SET".to_vec(), value_bytes(value)?]]);
    }
    let text = edit_text(value)?;
    if kind == "stream" {
        let current = stream_entries(text)?;
        let mut previous: std::collections::HashMap<_, _> = original
            .map(|row| stream_entries(cell_text(&row[2])?))
            .transpose()?
            .unwrap_or_default()
            .into_iter()
            .collect();
        let mut commands = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (id, fields) in current {
            ensure!(id == "*" || seen.insert(id.clone()), "stream ID 不能重复");
            let old = previous.remove(&id);
            if old.as_ref() == Some(&fields) {
                continue;
            }
            let id = if old.is_some() {
                commands.push(vec![b"XDEL".to_vec(), id.into_bytes()]);
                "*".to_string()
            } else {
                id
            };
            let mut command = vec![b"XADD".to_vec(), id.into_bytes()];
            command.extend(fields);
            commands.push(command);
        }
        for id in previous.into_keys() {
            commands.push(vec![b"XDEL".to_vec(), id.into_bytes()]);
        }
        ensure!(
            original.is_some() || !commands.is_empty(),
            "新 stream 至少需要一个条目"
        );
        return Ok(commands);
    }
    let values = sequence(text)?;
    ensure!(
        !values.is_empty(),
        "Redis 集合不能为空；移除整个键请使用删除按钮"
    );
    let mut args = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for value in values {
        match kind {
            "list" | "set" => args.push(json_bytes(&value)?),
            "hash" | "zset" => {
                let pair = value
                    .as_array()
                    .filter(|pair| pair.len() == 2)
                    .context("hash/zset 每项必须是二元数组")?;
                let member = json_bytes(&pair[0])?;
                ensure!(seen.insert(member.clone()), "字段或成员不能重复");
                if kind == "hash" {
                    args.extend([member, json_bytes(&pair[1])?]);
                } else {
                    let score = pair[1]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| pair[1].to_string());
                    ensure!(
                        score.parse::<f64>().is_ok_and(f64::is_finite),
                        "有序集合分数必须是有限数值"
                    );
                    args.extend([score.into_bytes(), member]);
                }
            }
            _ => anyhow::bail!("不支持编辑该 Redis 模块类型的值；仍可删除该键"),
        }
    }
    let command = match kind {
        "list" => "RPUSH",
        "set" => "SADD",
        "hash" => "HSET",
        "zset" => "ZADD",
        _ => unreachable!(),
    };
    let size = if matches!(kind, "hash" | "zset") {
        200
    } else {
        100
    };
    Ok(args
        .chunks(size)
        .map(|chunk| {
            let mut args = vec![command.as_bytes().to_vec()];
            args.extend_from_slice(chunk);
            args
        })
        .collect())
}
fn temporary_key(key: &[u8], clustered: bool) -> String {
    let id = uuid::Uuid::new_v4().simple();
    if !clustered {
        return format!("__devkit_edit_{id}");
    }
    use redis::cluster_routing::Slot;
    use std::{collections::HashMap, sync::LazyLock};
    // A numeric hash tag per slot also works for binary keys and empty or unmatched braces.
    static TAGS: LazyLock<HashMap<Slot, u32>> = LazyLock::new(|| {
        let mut tags = HashMap::new();
        for tag in 0u32.. {
            tags.entry(Slot::for_key(tag.to_string())).or_insert(tag);
            if tags.len() == 16384 {
                break;
            }
        }
        tags
    });
    let tag = TAGS[&Slot::for_key(key)];
    format!("__devkit_edit_{{{tag}}}_{id}")
}

pub fn validate_redis_key_edit(
    columns: &[String],
    original: Option<&[Cell]>,
    values: &[EditValue],
) -> Result<()> {
    let change = match original {
        Some(original) => RowChange::Update {
            original: original.to_vec(),
            values: values.to_vec(),
        },
        None => RowChange::Insert {
            values: values.to_vec(),
        },
    };
    plan(columns, &[change]).map(|_| ())
}

fn plan(columns: &[String], changes: &[RowChange]) -> Result<Vec<RedisEdit>> {
    metadata().validate(columns, changes)?;
    changes
        .iter()
        .map(|change| {
            let (original, values, mode) = match change {
                RowChange::Insert { values } => (None, Some(values), "insert"),
                RowChange::Update { original, values } => {
                    (Some(original.as_slice()), Some(values), "update")
                }
                RowChange::Delete { original } => (Some(original.as_slice()), None, "delete"),
            };
            let key = if let Some(row) = original {
                cell_bytes(&row[0])?
            } else {
                value_bytes(&values.unwrap()[0])?
            };
            let expected = original
                .map(|row| cell_text(&row[4]).map(str::to_string))
                .transpose()?
                .unwrap_or_default();
            let kind = if let Some(row) = original {
                cell_text(&row[1])?
            } else {
                edit_text(&values.unwrap()[1])?
            }
            .to_string();
            let ttl = if let Some(values) = values {
                if original.is_some_and(|row| values[3] == EditValue::Value(row[3].clone())) {
                    "keep".into()
                } else {
                    let seconds: i64 = edit_text(&values[3])?
                        .parse()
                        .context("TTL 必须是 -1 或正整数秒")?;
                    ensure!(seconds == -1 || seconds > 0, "TTL 必须是 -1 或正整数秒");
                    if seconds == -1 {
                        "-1".into()
                    } else {
                        seconds
                            .checked_mul(1000)
                            .context("TTL 超出范围")?
                            .to_string()
                    }
                }
            } else {
                "keep".into()
            };
            let commands = values
                .map(|values| commands(&kind, &values[2], original))
                .transpose()?
                .unwrap_or_default();
            Ok(RedisEdit {
                key,
                mode,
                expected,
                ttl,
                kind,
                commands,
            })
        })
        .collect()
}

pub(super) async fn commit(
    connection: &mut RedisConnection,
    columns: &[String],
    changes: &[RowChange],
) -> CommitOutcome {
    let plan = match plan(columns, changes) {
        Ok(plan) => plan,
        Err(error) => return write_failure(WriteFailure::Rejected(error), 0),
    };
    let total = plan.len();
    for (done, edit) in plan.into_iter().enumerate() {
        let mut command = redis::cmd("EVAL");
        command
            .arg(COMMIT)
            .arg(2)
            .arg(&edit.key)
            .arg(temporary_key(
                &edit.key,
                matches!(connection, RedisConnection::Cluster(_)),
            ))
            .arg(edit.mode)
            .arg(edit.expected)
            .arg(edit.ttl)
            .arg(edit.kind)
            .arg(edit.commands.len());
        for args in edit.commands {
            command.arg(args.len()).arg(args);
        }
        match connection.query::<(i64, String)>(&command).await {
            Ok((1, _)) => {}
            Ok((_, reason)) => {
                return write_failure(WriteFailure::Rejected(anyhow::anyhow!(reason)), done);
            }
            Err(error) => return write_failure(WriteFailure::Unknown(error.into()), done),
        }
    }
    CommitOutcome::Committed { rows: total }
}
