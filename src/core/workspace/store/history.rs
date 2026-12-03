use super::{
    super::{api_requests, protected::protect},
    Store, check_schema, connect,
    location::Location,
};
use crate::api::History;
use anyhow::{Context, Result, ensure};
use api_requests::SnapshotKey;
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const PAGE_SIZE: usize = 50;
const READ_BATCH: usize = PAGE_SIZE + 1;

pub enum HistoryChange<'a> {
    /// Entries are supplied in execution order (oldest first).
    Append(&'a [History]),
    Delete(&'a str),
    Clear,
}

impl HistoryChange<'_> {
    pub(super) fn apply(&self, db: &Connection, path: &Path) -> Result<()> {
        match *self {
            Self::Append(entries) => {
                let mut position: i64 = db.query_row(
                    "SELECT COALESCE(MIN(position), 1) FROM api_history",
                    [],
                    |row| row.get(0),
                )?;
                for entry in entries {
                    position = position.checked_sub(1).context("历史排序位置超出范围")?;
                    let index = HistoryIndex::seal(path, entry)?;
                    let snapshot = api_requests::seal(
                        path,
                        SnapshotKey::History(&entry.id),
                        &entry.request,
                        Some(&entry.output),
                    )?;
                    db.execute(
                        "INSERT INTO api_history (id, position, timestamp, request, status, duration_ms, outcome)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![entry.id, position, entry.timestamp, index, entry.status,
                            i64::try_from(entry.duration_ms)?, entry.outcome],
                    )?;
                    db.execute(
                        "INSERT INTO api_history_snapshots (history_id, ciphertext) VALUES (?1, ?2)",
                        params![entry.id, snapshot],
                    )?;
                }
            }
            Self::Delete(id) => {
                db.execute(
                    "DELETE FROM api_history_snapshots WHERE history_id = ?1",
                    [id],
                )?;
                db.execute("DELETE FROM api_history WHERE id = ?1", [id])?;
            }
            Self::Clear => {
                db.execute_batch("DELETE FROM api_history_snapshots; DELETE FROM api_history;")?
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct HistoryIndex {
    id: String,
    #[serde(default)]
    summary: Option<String>,
}

impl HistoryIndex {
    fn seal(path: &Path, history: &History) -> Result<String> {
        let label = HistoryLabel::from(history);
        let binding = Self::binding(&history.id);
        let summary = protect(path, serde_json::to_vec(&label)?, binding.as_bytes(), true)?;
        Ok(serde_json::to_string(&Self {
            id: history.request.id.clone(),
            summary: Some(STANDARD.encode(summary)),
        })?)
    }

    fn binding(id: &str) -> String {
        format!("DevKit/api-history-summary/{id}")
    }

    fn label(&self, path: &Path, id: &str) -> Result<Option<HistoryLabel>> {
        let Some(summary) = &self.summary else {
            return Ok(None);
        };
        let binding = Self::binding(id);
        let json = zeroize::Zeroizing::new(protect(
            path,
            STANDARD.decode(summary)?,
            binding.as_bytes(),
            false,
        )?);
        Ok(Some(
            serde_json::from_slice(&json).map_err(|_| anyhow::anyhow!("执行历史摘要格式无效"))?,
        ))
    }
}

#[derive(Serialize, Deserialize)]
struct HistoryLabel {
    name: String,
    method: String,
    request_url: String,
    response_url: Option<String>,
}

impl From<&History> for HistoryLabel {
    fn from(history: &History) -> Self {
        Self {
            name: history.request.name.clone(),
            method: history.request.method.clone(),
            request_url: history.request.url.clone(),
            response_url: history.output.response.as_ref().map(|r| r.url.clone()),
        }
    }
}

impl HistoryLabel {
    fn address(&self) -> &str {
        self.response_url
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.request_url)
    }

    fn matches(&self, query: &str) -> bool {
        [
            &self.name,
            &self.request_url,
            self.response_url.as_ref().unwrap_or(&self.request_url),
        ]
        .into_iter()
        .any(|value| value.to_lowercase().contains(query))
    }
}

pub struct HistorySummary {
    pub id: String,
    pub request_id: String,
    pub name: String,
    pub method: String,
    pub address: String,
    pub timestamp: String,
    pub status: Option<u16>,
    pub duration_ms: u64,
}

#[derive(Default)]
pub struct HistoryPage {
    pub entries: Vec<HistorySummary>,
    pub has_next: bool,
}

/// Owns the read location so history queries can run off the UI thread.
pub struct HistoryReader {
    path: PathBuf,
    location: Option<Location>,
}

impl Store {
    pub fn history_reader(&self) -> Result<HistoryReader> {
        ensure!(!self.unavailable(), "当前工作区无法读取执行历史");
        Ok(HistoryReader {
            path: self.path.clone(),
            location: self.location.clone(),
        })
    }
}

impl HistoryReader {
    fn connect(&self) -> Result<Option<Connection>> {
        if let Some(location) = &self.location {
            location.check_current(&self.path)?;
        }
        if !self.path.try_exists().context("检查工作区路径失败")? {
            return Ok(None);
        }
        let db = connect(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        check_schema(&db)?;
        Ok(Some(db))
    }

    pub fn page(&self, query: &str, page: usize, cancel: &AtomicBool) -> Result<HistoryPage> {
        let Some(db) = self.connect()? else {
            return Ok(HistoryPage::default());
        };
        let query = query.to_lowercase();
        let offset = page
            .checked_mul(PAGE_SIZE)
            .context("历史分页位置超出范围")?;
        let sql_offset = if query.is_empty() {
            i64::try_from(offset)?
        } else {
            0
        };
        let mut skip = if query.is_empty() { 0 } else { offset };
        let limit = READ_BATCH as i64;
        let mut statement = db.prepare(
            "SELECT id, position, timestamp, request, status, duration_ms, outcome
             FROM api_history ORDER BY position, id LIMIT ?1 OFFSET ?2",
        )?;
        let mut batch = HistoryRow::batch(statement.query(params![limit, sql_offset])?)?;
        let mut next_batch = db.prepare(
            "SELECT id, position, timestamp, request, status, duration_ms, outcome
             FROM api_history WHERE (position, id) > (?1, ?2) ORDER BY position, id LIMIT ?3",
        )?;
        let mut entries = Vec::with_capacity(PAGE_SIZE);
        while let Some(last) = batch.last() {
            ensure!(!cancel.load(Ordering::Relaxed), "已取消读取执行历史");
            let cursor = (last.position, last.id.clone());
            let scan_more = !query.is_empty() && batch.len() == READ_BATCH;
            for row in batch {
                ensure!(!cancel.load(Ordering::Relaxed), "已取消读取执行历史");
                let label = match row
                    .index
                    .label(&self.path, &row.id)
                    .context("读取执行历史摘要失败")?
                {
                    Some(label) => label,
                    // Same-schema rows written before summaries were stored independently.
                    None => {
                        HistoryLabel::from(&row.open_snapshot(&self.path, row.ciphertext(&db)?)?)
                    }
                };
                if !query.is_empty() && !label.matches(&query) {
                    continue;
                }
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                if entries.len() == PAGE_SIZE {
                    return Ok(HistoryPage {
                        entries,
                        has_next: true,
                    });
                }
                let address = label.address().to_owned();
                entries.push(HistorySummary {
                    id: row.id,
                    request_id: row.index.id,
                    name: label.name,
                    method: label.method,
                    address,
                    timestamp: row.timestamp,
                    status: row.status,
                    duration_ms: row.duration_ms,
                });
            }
            if !scan_more {
                break;
            }
            ensure!(!cancel.load(Ordering::Relaxed), "已取消读取执行历史");
            batch = HistoryRow::batch(next_batch.query(params![cursor.0, cursor.1, limit])?)?;
        }
        Ok(HistoryPage {
            entries,
            has_next: false,
        })
    }

    pub fn entry(&self, id: &str) -> Result<History> {
        let mut db = self.connect()?.context("历史记录不存在")?;
        let tx = db.transaction()?;
        let row = {
            let mut statement = tx.prepare(
                "SELECT id, position, timestamp, request, status, duration_ms, outcome
                 FROM api_history WHERE id = ?1",
            )?;
            let mut rows = statement.query([id])?;
            HistoryRow::read(rows.next()?.context("历史记录不存在")?)?
        };
        let ciphertext = row.ciphertext(&tx)?;
        tx.commit()?;
        row.open_snapshot(&self.path, ciphertext)
    }
}

struct HistoryRow {
    id: String,
    position: i64,
    timestamp: String,
    index: HistoryIndex,
    status: Option<u16>,
    duration_ms: u64,
    outcome: String,
}

impl HistoryRow {
    fn batch(mut rows: rusqlite::Rows<'_>) -> Result<Vec<Self>> {
        let mut batch = Vec::with_capacity(READ_BATCH);
        while let Some(row) = rows.next()? {
            batch.push(Self::read(row)?);
        }
        Ok(batch)
    }

    fn read(row: &Row<'_>) -> Result<Self> {
        let index: String = row.get("request")?;
        Ok(Self {
            id: row.get("id")?,
            position: row.get("position")?,
            timestamp: row.get("timestamp")?,
            index: serde_json::from_str(&index)
                .map_err(|_| anyhow::anyhow!("执行历史索引格式无效"))?,
            status: row.get("status")?,
            duration_ms: u64::try_from(row.get::<_, i64>("duration_ms")?)?,
            outcome: row.get("outcome")?,
        })
    }

    fn ciphertext(&self, db: &Connection) -> Result<Vec<u8>> {
        db.query_row(
            "SELECT ciphertext FROM api_history_snapshots WHERE history_id = ?1",
            [&self.id],
            |row| row.get(0),
        )
        .optional()?
        .context("执行历史缺少快照")
    }

    fn open_snapshot(&self, path: &Path, bytes: Vec<u8>) -> Result<History> {
        let (request, output) =
            api_requests::open(path, SnapshotKey::History(&self.id), &self.index.id, bytes)
                .context("恢复 API 执行历史失败")?;
        Ok(History {
            id: self.id.clone(),
            timestamp: self.timestamp.clone(),
            request,
            output: Arc::new(output.context("执行历史快照缺少结果")?),
            status: self.status,
            duration_ms: self.duration_ms,
            outcome: self.outcome.clone(),
        })
    }
}
