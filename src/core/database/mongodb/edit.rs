use crate::database::catalog::{
    TableRef,
    edit::{CommitOutcome, EditMetadata, RowChange},
};
use crate::database::nosql::editing::{
    WriteFailure, cell_text, edit_metadata, edit_text, json_object, write_failure,
};
use anyhow::{Context, Result, ensure};
use mongodb::{
    Client,
    bson::{Bson, Document, doc},
};

pub(super) fn metadata() -> EditMetadata {
    edit_metadata(&[("document", false, true)], 0, vec![])
}
fn mongo_document(text: &str) -> Result<Document> {
    Ok(
        Document::try_from(json_object(text)?.as_object().unwrap().clone())
            .context("MongoDB Extended JSON 格式错误")?,
    )
}

fn replacement_document(original: &Document, text: &str) -> Result<Document> {
    let document = mongo_document(text)?;
    ensure!(
        original.contains_key("_id") && original.get("_id") == document.get("_id"),
        "已有文档的 _id 不能修改或删除"
    );
    Ok(document)
}

pub fn validate_mongo_document_edit(text: &str, original: Option<&str>) -> Result<()> {
    match original {
        Some(original) => replacement_document(&mongo_document(original)?, text)?,
        None => mongo_document(text)?,
    };
    Ok(())
}
pub(super) enum MongoEdit {
    Insert(Document),
    Replace {
        original: Document,
        document: Document,
    },
    Delete(Document),
}
pub(super) fn plan(columns: &[String], changes: &[RowChange]) -> Result<Vec<MongoEdit>> {
    metadata().validate(columns, changes)?;
    changes
        .iter()
        .map(|change| {
            Ok(match change {
                RowChange::Insert { values } => {
                    let mut document = mongo_document(edit_text(&values[0])?)?;
                    if !document.contains_key("_id") {
                        document.insert("_id", mongodb::bson::oid::ObjectId::new());
                    }
                    MongoEdit::Insert(document)
                }
                RowChange::Update { original, values } => {
                    let original = mongo_document(cell_text(&original[0])?)?;
                    let document = replacement_document(&original, edit_text(&values[0])?)?;
                    MongoEdit::Replace { original, document }
                }
                RowChange::Delete { original } => {
                    let document = mongo_document(cell_text(&original[0])?)?;
                    ensure!(
                        document.contains_key("_id"),
                        "原始文档缺少 _id，无法安全删除"
                    );
                    MongoEdit::Delete(document)
                }
            })
        })
        .collect()
}
pub(super) fn write_error(error: mongodb::error::Error) -> WriteFailure {
    if matches!(error.kind.as_ref(), mongodb::error::ErrorKind::Command(_)) {
        WriteFailure::Rejected(error.into())
    } else {
        WriteFailure::Unknown(error.into())
    }
}
pub(super) async fn commit(
    client: &Client,
    table: &TableRef,
    plan: Vec<MongoEdit>,
) -> CommitOutcome {
    let database = client.database(&table.database);
    let total = plan.len();
    for (done, edit) in plan.into_iter().enumerate() {
        let (request, inserting) = match edit {
            MongoEdit::Insert(document) => (
                doc! { "insert": &table.name, "documents": [document], "ordered": true },
                true,
            ),
            edit => {
                let (original, document) = match edit {
                    MongoEdit::Replace { original, document } => (original, Some(document)),
                    MongoEdit::Delete(original) => (original, None),
                    _ => unreachable!(),
                };
                let mut request = doc! { "findAndModify": &table.name, "query": { "_id": original.get("_id").unwrap().clone(), "$expr": { "$eq": ["$$ROOT", { "$literal": original }] } }, "upsert": false };
                if let Some(document) = document {
                    request.insert("update", document);
                } else {
                    request.insert("remove", true);
                }
                (request, false)
            }
        };
        let reply = match database.run_command(request).await {
            Ok(reply) => reply,
            Err(error) => return write_failure(write_error(error), done),
        };
        if let Ok(error) = reply.get_document("writeConcernError") {
            return write_failure(
                WriteFailure::Unknown(anyhow::anyhow!(
                    "写入未获确认：{}",
                    error.get_str("errmsg").unwrap_or("服务端确认失败")
                )),
                done,
            );
        }
        if let Ok(errors) = reply.get_array("writeErrors") {
            if let Some(error) = errors.first().and_then(Bson::as_document) {
                return write_failure(
                    WriteFailure::Rejected(anyhow::anyhow!(
                        "{}",
                        error.get_str("errmsg").unwrap_or("写入被拒绝")
                    )),
                    done,
                );
            }
        }
        if inserting
            && reply
                .get_i32("n")
                .map(i64::from)
                .or_else(|_| reply.get_i64("n"))
                .ok()
                != Some(1)
        {
            return write_failure(
                WriteFailure::Unknown(anyhow::anyhow!("服务端未确认新增文档数量，请核对集合")),
                done,
            );
        }
        let applied = inserting || matches!(reply.get("value"), Some(Bson::Document(_)));
        if !applied {
            return write_failure(
                WriteFailure::Rejected(anyhow::anyhow!(
                    "文档已被其他客户端修改或删除，请刷新后重试"
                )),
                done,
            );
        }
    }
    CommitOutcome::Committed { rows: total }
}
