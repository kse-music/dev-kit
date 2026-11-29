use crate::database::{
    Cell, QUERY_TIMEOUT,
    catalog::edit::{CommitOutcome, EditColumn, EditMetadata, EditValue},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::future::Future;

pub(in crate::database) enum WriteFailure {
    Rejected(anyhow::Error),
    Unknown(anyhow::Error),
}
pub(in crate::database) fn write_failure(error: WriteFailure, rows: usize) -> CommitOutcome {
    match error {
        WriteFailure::Rejected(error) if rows == 0 => CommitOutcome::Rejected {
            message: format!("{error:#}"),
        },
        WriteFailure::Rejected(error) => CommitOutcome::Partial {
            rows,
            message: format!("{error:#}；后续改动未执行"),
        },
        WriteFailure::Unknown(error) => CommitOutcome::Unknown {
            message: format!("已确认 {rows} 项写入；当前操作结果未知，后续未执行：{error:#}"),
        },
    }
}
pub(in crate::database) async fn bounded_commit(
    work: impl Future<Output = CommitOutcome>,
) -> CommitOutcome {
    tokio::time::timeout(QUERY_TIMEOUT, work)
        .await
        .unwrap_or_else(|_| CommitOutcome::Unknown {
            message: "提交超过 30 秒，部分写入可能已生效；请核对后清除暂存并刷新，勿重复提交"
                .into(),
        })
}
pub(in crate::database) fn edit_metadata(
    columns: &[(&str, bool, bool)],
    hidden_columns: usize,
    immutable_columns: Vec<usize>,
) -> EditMetadata {
    EditMetadata {
        columns: columns
            .iter()
            .map(|&(name, generated, json)| EditColumn {
                name: name.into(),
                generated,
                binary: false,
                json_type: json.then_some("json"),
            })
            .collect(),
        primary_key: vec![0],
        hidden_columns,
        immutable_columns,
        ..Default::default()
    }
}
pub(in crate::database) fn cell_text(cell: &Cell) -> Result<&str> {
    match cell {
        Cell::Text(value) => Ok(value),
        _ => anyhow::bail!("请输入文本或 JSON，不能使用 NULL"),
    }
}
pub(in crate::database) fn edit_text(value: &EditValue) -> Result<&str> {
    match value {
        EditValue::Value(cell) => cell_text(cell),
        EditValue::Default => anyhow::bail!("请填写必需字段"),
    }
}
pub(in crate::database) fn json_object(text: &str) -> Result<Value> {
    let value: Value = serde_json::from_str(text).context("JSON 格式错误")?;
    ensure!(value.is_object(), "文档必须是 JSON 对象");
    Ok(value)
}
