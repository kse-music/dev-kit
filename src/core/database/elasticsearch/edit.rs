use super::{ElasticsearchDriver, HttpFailure};
use crate::database::Cell;
use crate::database::catalog::{
    TableRef,
    edit::{CommitOutcome, EditMetadata, EditValue, RowChange},
};
use crate::database::nosql::editing::{
    WriteFailure, cell_text, edit_metadata, edit_text, json_object, write_failure,
};
use anyhow::{Context, Result, ensure};
use reqwest::{Method, Url};

pub(super) fn metadata() -> EditMetadata {
    edit_metadata(
        &[
            ("_id", false, false),
            ("_source", false, true),
            ("_seq_no", true, false),
            ("_primary_term", true, false),
        ],
        2,
        vec![0],
    )
}
pub(super) struct EsEdit {
    id: String,
    source: Option<String>,
    version: Option<(u64, u64)>,
}
pub(super) fn plan(columns: &[String], changes: &[RowChange]) -> Result<Vec<EsEdit>> {
    metadata().validate(columns, changes)?;
    changes
        .iter()
        .map(|change| {
            let (original, values) = match change {
                RowChange::Insert { values } => (None, Some(values)),
                RowChange::Update { original, values } => (Some(original), Some(values)),
                RowChange::Delete { original } => (Some(original), None),
            };
            let id = if let Some(original) = original {
                cell_text(&original[0])?.to_string()
            } else {
                match &values.unwrap()[0] {
                    EditValue::Default => uuid::Uuid::new_v4().to_string(),
                    value => edit_text(value)?.to_string(),
                }
            };
            ensure!(
                !id.is_empty(),
                "文档 ID 不能为空；选择自动生成可由应用生成 ID"
            );
            let source = values
                .map(|values| -> Result<String> {
                    if let Some(original) = original {
                        ensure!(
                            !matches!(original[1], Cell::Null),
                            "原文档未返回 _source，不能安全替换内容"
                        );
                    }
                    Ok(json_object(edit_text(&values[1])?)?.to_string())
                })
                .transpose()?;
            let version = original
                .map(|row| -> Result<(u64, u64)> {
                    Ok((
                        cell_text(&row[2])?
                            .parse()
                            .context("缺少有效的文档并发版本，请刷新")?,
                        cell_text(&row[3])?
                            .parse()
                            .context("缺少有效的文档并发版本，请刷新")?,
                    ))
                })
                .transpose()?;
            Ok(EsEdit {
                id,
                source,
                version,
            })
        })
        .collect()
}
fn document_path(index: &str, action: &str, id: &str) -> String {
    let mut url = Url::parse("http://localhost/").expect("static URL");
    url.path_segments_mut()
        .unwrap()
        .push(index)
        .push(action)
        .push(id);
    url.path().into()
}
impl ElasticsearchDriver {
    pub(super) async fn commit_documents(
        &self,
        table: &TableRef,
        plan: Vec<EsEdit>,
    ) -> CommitOutcome {
        let total = plan.len();
        for (done, edit) in plan.into_iter().enumerate() {
            let mut path = document_path(
                &table.name,
                if edit.version.is_none() {
                    "_create"
                } else {
                    "_doc"
                },
                &edit.id,
            );
            path.push_str("?refresh=wait_for");
            if let Some((seq, term)) = edit.version {
                path.push_str(&format!("&if_seq_no={seq}&if_primary_term={term}"));
            }
            let result = self
                .request(
                    if edit.source.is_some() {
                        Method::PUT
                    } else {
                        Method::DELETE
                    },
                    &path,
                    edit.source.as_deref(),
                )
                .await;
            match result {
                Ok(value)
                    if value["result"].as_str().is_some_and(|value| {
                        ["created", "updated", "deleted"].contains(&value)
                    }) => {}
                Ok(_) => {
                    return write_failure(
                        WriteFailure::Unknown(anyhow::anyhow!("服务端未确认文档变更结果")),
                        done,
                    );
                }
                Err(error) => {
                    let rejected = error.downcast_ref::<HttpFailure>().is_some_and(|error| {
                        (400..500).contains(&error.status) && error.status != 408
                    });
                    return write_failure(
                        if rejected {
                            WriteFailure::Rejected(error)
                        } else {
                            WriteFailure::Unknown(error)
                        },
                        done,
                    );
                }
            }
        }
        CommitOutcome::Committed { rows: total }
    }
}
