use super::{
    super::api_requests, API_SCHEMA, APPLICATION_ID, SCHEMA_VERSION, Schema, Store, Workspace,
    backup_database, check_links, connect, read, schema,
};
use crate::api::Request;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::Deserialize;

impl Store {
    pub(super) fn upgrade_v9(&self, defer_outputs: bool) -> Result<(i64, Workspace)> {
        let mut db = connect(self.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("无法锁定旧版工作区")?;
        self.check_location()?;
        // Check the format again under the writer lock in case another instance upgraded it.
        let backup = if matches!(schema(&tx)?, Schema::V9) {
            check_links(&tx)?;
            let backup = tempfile::Builder::new()
                .prefix("workspace.sqlite3-v9-")
                .suffix(".bak")
                .tempfile_in(self.data_directory())
                .context("无法创建旧版工作区备份")?;
            backup_database(self.path(), backup.path()).context("备份旧版工作区失败")?;
            convert(&tx)?;
            Some(backup)
        } else {
            None
        };
        let snapshot = self.read_workspace(&tx, defer_outputs)?;
        self.check_location()?;
        if let Some(backup) = backup {
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            backup
                .as_file()
                .sync_all()
                .context("无法同步旧版工作区备份")?;
            backup.keep().context("无法保留旧版工作区备份")?;
        }
        tx.commit().context("无法提交工作区升级")?;
        Ok(snapshot)
    }
}

fn convert(db: &Connection) -> Result<()> {
    db.execute_batch(
        "DROP INDEX IF EXISTS api_history_position;
         DROP INDEX IF EXISTS api_history_execution_second;
         ALTER TABLE api_requests RENAME TO v9_requests;
         ALTER TABLE api_open_tabs RENAME TO v9_open_tabs;
         ALTER TABLE api_state RENAME TO v9_state;
         ALTER TABLE api_history RENAME TO v9_history;
         ALTER TABLE api_history_snapshots RENAME TO v9_history_snapshots;",
    )?;
    db.execute_batch(API_SCHEMA)?;
    copy_requests(db)?;
    copy_history(db)?;
    db.execute_batch(
        "INSERT INTO api_open_tabs SELECT * FROM v9_open_tabs;
         INSERT INTO api_state SELECT * FROM v9_state;
         INSERT INTO api_history_snapshots (history_id, snapshot)
             SELECT history_id, ciphertext FROM v9_history_snapshots;
         DROP TABLE v9_history_snapshots;
         DROP TABLE v9_history;
         DROP TABLE v9_state;
         DROP TABLE v9_open_tabs;
         DROP TABLE api_request_snapshots;
         DROP TABLE v9_requests;",
    )?;
    Ok(())
}

fn copy_requests(db: &Connection) -> Result<()> {
    let mut insert_request = db.prepare(
        "INSERT INTO api_requests (id, position, parent, definition) VALUES (?1, ?2, ?3, ?4)",
    )?;
    let mut insert_output =
        db.prepare("INSERT INTO api_request_outputs (request_id, output) VALUES (?1, ?2)")?;
    read::each(
        db,
        "SELECT r.*, s.ciphertext AS snapshot FROM v9_requests r
            LEFT JOIN api_request_snapshots s ON s.request_id=r.id ORDER BY r.position",
        |row| {
            let id: String = row.get("id")?;
            let parent: String = row.get("parent")?;
            let (request, output) = if let Some(data) = row.get("snapshot")? {
                api_requests::decode_legacy_snapshot(&id, data).context("恢复旧版请求快照失败")?
            } else {
                (
                    Request {
                        id: id.clone(),
                        name: row.get("name")?,
                        parent: Some(parent.clone()),
                        method: row.get("method")?,
                        url: row.get("url")?,
                        path_params: vec![],
                        query: read::json(row, "query")?,
                        headers: read::json(row, "headers")?,
                        raw_headers: None,
                        body: read::json(row, "body")?,
                        assertions: read::json(row, "assertions")?,
                        cookies: row.get("cookies")?,
                    },
                    None,
                )
            };
            ensure!(
                request.parent.as_deref() == Some(&parent),
                "旧版请求所属目录无效"
            );
            let position: i64 = row.get("position")?;
            insert_request.execute(params![
                id,
                position,
                parent,
                api_requests::encode_request(&request)?
            ])?;
            if let Some(output) = output {
                insert_output.execute(params![id, api_requests::encode_output(&output)?])?;
            }
            Ok(())
        },
    )
}

fn copy_history(db: &Connection) -> Result<()> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct HistoryIndex {
        id: String,
        summary: String,
    }

    let mut insert = db.prepare(
        "INSERT INTO api_history (id, position, timestamp, request_id, summary, status, duration_ms, outcome)
         SELECT id, position, timestamp, ?2, ?3, status, duration_ms, outcome FROM v9_history WHERE id=?1",
    )?;
    read::each(db, "SELECT id, request FROM v9_history", |row| {
        let id: String = row.get(0)?;
        let source: String = row.get(1)?;
        // Preserve unreadable records so history reports the error when opened.
        let (request_id, summary) = match serde_json::from_str::<HistoryIndex>(&source) {
            Ok(index) => (
                index.id,
                unwrap_summary(&index.summary)
                    .unwrap_or_else(|_| serde_json::Value::String(index.summary).to_string()),
            ),
            Err(_) => (String::new(), serde_json::Value::String(source).to_string()),
        };
        insert.execute(params![id, request_id, summary])?;
        Ok(())
    })
}

fn unwrap_summary(summary: &str) -> Result<String> {
    let bytes = zeroize::Zeroizing::new(STANDARD.decode(summary)?);
    Ok(std::str::from_utf8(api_requests::legacy_snapshot_json(&bytes)?)?.to_owned())
}
