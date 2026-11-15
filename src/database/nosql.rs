use super::*;
use catalog::{
    BrowseReply, TableRef,
    edit::{CommitOutcome, EditColumn, EditMetadata, EditValue, RowChange},
};
use serde_json::Value;
use std::future::Future;

mod editing;
mod elasticsearch;
mod mongo;
mod redis_driver;
use editing::*;
pub(super) use elasticsearch::connect_elasticsearch;
pub(super) use mongo::connect_mongo;
pub(super) use redis_driver::connect_redis;

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

// Cancellation drops the whole worker/runtime, so a partially sent write is
// never followed by another command or automatically retried.
async fn interruptible<T>(cancel: &AtomicBool, work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::select! {
        result = tokio::time::timeout(QUERY_TIMEOUT, work) => result.context("操作超过 30 秒，连接已关闭；写入结果请在重新连接后核对")?,
        _ = async {
            loop {
                if cancel.load(Ordering::Relaxed) { break; }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        } => anyhow::bail!("操作已取消，连接已关闭；已发送的写入可能已生效，请重新连接后核对"),
    }
}
fn execution(result: Result<ResultSet>, cancel: &AtomicBool) -> Execution {
    match result {
        Ok(data) => Execution {
            results: vec![data],
            ..Default::default()
        },
        Err(error) => {
            // A server-rejected command can be corrected in the same session.
            // A transport failure or cancellation must discard its connection.
            let disconnected = cancel.load(Ordering::Relaxed)
                || error.chain().any(|cause| {
                    cause.is::<tokio::time::error::Elapsed>()
                        || cause.is::<reqwest::Error>()
                        || cause
                            .downcast_ref::<redis::RedisError>()
                            .is_some_and(|error| error.is_io_error())
                        || cause
                            .downcast_ref::<mongodb::error::Error>()
                            .is_some_and(|error| {
                                !matches!(
                                    error.kind.as_ref(),
                                    mongodb::error::ErrorKind::Command(_)
                                )
                            })
                });
            Execution {
                error: Some(format!("{error:#}")),
                cancelled: cancel.load(Ordering::Relaxed),
                disconnected,
                ..Default::default()
            }
        }
    }
}
fn syntax_error(error: anyhow::Error) -> Execution {
    Execution {
        error: Some(format!("{error:#}")),
        ..Default::default()
    }
}
fn no_cancel_connection() -> CancelAction {
    Arc::new(|| Ok(()))
}

fn json_cell(value: &Value) -> Cell {
    match value {
        Value::Null => Cell::Null,
        Value::String(value) => Cell::Text(value.clone()),
        value => Cell::Text(value.to_string()),
    }
}
fn json_rows(values: &[Value]) -> ResultSet {
    let mut columns = Vec::new();
    for value in values.iter().take(ROW_LIMIT) {
        if let Some(object) = value.as_object() {
            for name in object.keys() {
                if !columns.contains(name) {
                    columns.push(name.clone());
                }
            }
        } else if !columns.iter().any(|name| name == "value") {
            columns.push("value".into());
        }
    }
    if columns.is_empty() {
        columns.push("document".into());
    }
    let mut result = ResultSet {
        columns,
        ..Default::default()
    };
    for value in values {
        if result.rows.len() < ROW_LIMIT {
            result.push(
                result
                    .columns
                    .iter()
                    .map(|column| {
                        if value.is_object() {
                            value.get(column).map(json_cell).unwrap_or(Cell::Null)
                        } else if column == "value" {
                            json_cell(value)
                        } else {
                            Cell::Null
                        }
                    })
                    .collect(),
            );
        } else {
            result.row_count += 1;
        }
    }
    result
}
fn editable_data(mut result: ResultSet, page: u64, editing: EditMetadata) -> BrowseReply {
    let has_more = result.rows.len() > catalog::TABLE_PAGE_SIZE;
    result.rows.truncate(catalog::TABLE_PAGE_SIZE);
    result.row_count = result.rows.len() as u64;
    BrowseReply::Data {
        result,
        page,
        has_more,
        editing,
    }
}
fn tables(database: &str, names: Vec<String>) -> BrowseReply {
    BrowseReply::Tables(
        names
            .into_iter()
            .map(|name| TableRef {
                database: database.into(),
                schema: None,
                name,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn json_results_keep_sparse_fields_nested_values_and_large_numbers() {
        let values: Vec<Value> = serde_json::from_str(
            r#"[{"id":9223372036854775807,"nested":{"a":1}},{"other":"中文","id":null}]"#,
        )
        .unwrap();
        let data = json_rows(&values);
        assert_eq!(data.columns, ["id", "nested", "other"]);
        assert_eq!(data.rows[0][0].text(), "9223372036854775807");
        assert_eq!(data.rows[0][1].text(), r#"{"a":1}"#);
        assert_eq!(data.rows[1][0], Cell::Null);
        assert_eq!(data.rows[1][2].text(), "中文");
    }
    #[test]
    fn cancellation_closes_session_and_editable_pages_keep_lookahead() {
        let cancelled = AtomicBool::new(true);
        let result = runtime().unwrap().block_on(interruptible(
            &cancelled,
            std::future::pending::<Result<ResultSet>>(),
        ));
        let outcome = execution(result, &cancelled);
        assert!(outcome.cancelled && outcome.disconnected);
        let data = json_rows(&vec![Value::Null; catalog::TABLE_PAGE_SIZE + 1]);
        let BrowseReply::Data {
            result,
            has_more,
            editing,
            ..
        } = editable_data(data, 0, EditMetadata::default())
        else {
            panic!()
        };
        assert_eq!(result.rows.len(), catalog::TABLE_PAGE_SIZE);
        assert!(has_more && editing.read_only_reason.is_none());
    }
}
