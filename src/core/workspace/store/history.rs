use super::{super::api_requests, Store, check_schema, connect, location::Location};
use crate::api::History;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const PAGE_SIZE: usize = 50;
const READ_BATCH: usize = PAGE_SIZE + 1;
const SEARCH_BATCH: usize = 256;
const DATE_PROBE_ROWS: usize = 256;
const LABEL_CACHE_BYTES: usize = 16 * 1024 * 1024;
const HISTORY_COLUMNS: &str = "id, position, timestamp, request, status, duration_ms, outcome";
// Strip subsecond digits before SQLite parses the timestamp so values just
// before midnight cannot round into the next date.
const EXECUTION_SECOND: &str = "unixepoch(substr(timestamp, 1, 19) ||
    CASE WHEN substr(timestamp, -1) = 'Z' THEN 'Z' ELSE substr(timestamp, -6) END)";

pub(super) fn create_date_index(db: &Connection) -> Result<()> {
    db.execute_batch(&format!(
        "CREATE INDEX api_history_execution_second ON api_history ({EXECUTION_SECOND})"
    ))
    .context("创建历史日期索引失败")
}

pub enum HistoryChange<'a> {
    /// Entries are supplied in execution order (oldest first).
    Append(&'a [History]),
    Delete(&'a str),
    Clear,
    ClearRange(&'a HistoryRange),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRange {
    /// Inclusive start and exclusive end, normalized to UTC.
    start: i64,
    end: i64,
}

impl HistoryRange {
    pub fn new(start: DateTime<Utc>, end: DateTime<Utc>) -> Result<Self> {
        ensure!(
            start < end && start.timestamp_subsec_nanos() == 0 && end.timestamp_subsec_nanos() == 0,
            "历史日期范围必须使用按秒对齐且有先后顺序的边界"
        );
        Ok(Self {
            start: start.timestamp(),
            end: end.timestamp(),
        })
    }
}

struct PreparedHistoryEntry<'a> {
    entry: &'a History,
    index: String,
    snapshot: Vec<u8>,
}

impl<'a> PreparedHistoryEntry<'a> {
    fn encode(entry: &History) -> Result<(String, Vec<u8>)> {
        let index = HistoryIndex::encode(entry)?;
        let snapshot = api_requests::encode_snapshot(&entry.request, Some(&entry.output))?;
        Ok((index, snapshot))
    }
}

enum PreparedHistory<'a> {
    Append(Vec<PreparedHistoryEntry<'a>>),
    Delete(&'a str),
    Clear,
    ClearRange(&'a HistoryRange),
}

impl<'a> HistoryChange<'a> {
    pub(super) fn apply(&self, db: &Connection) -> Result<()> {
        self.prepare()?.apply(db)
    }

    fn prepare(&self) -> Result<PreparedHistory<'a>> {
        Ok(match *self {
            Self::Append(entries) => PreparedHistory::Append(
                entries
                    .iter()
                    .map(|entry| {
                        let (index, snapshot) = PreparedHistoryEntry::encode(entry)?;
                        Ok(PreparedHistoryEntry {
                            entry,
                            index,
                            snapshot,
                        })
                    })
                    .collect::<Result<_>>()?,
            ),
            Self::Delete(id) => PreparedHistory::Delete(id),
            Self::Clear => PreparedHistory::Clear,
            Self::ClearRange(range) => PreparedHistory::ClearRange(range),
        })
    }
}

impl PreparedHistory<'_> {
    fn apply(&self, db: &Connection) -> Result<()> {
        match *self {
            Self::Append(ref entries) => {
                let mut position: i64 = db.query_row(
                    "SELECT COALESCE(MIN(position), 1) FROM api_history",
                    [],
                    |row| row.get(0),
                )?;
                for PreparedHistoryEntry {
                    entry,
                    index,
                    snapshot,
                } in entries
                {
                    position = position.checked_sub(1).context("历史排序位置超出范围")?;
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
            Self::ClearRange(range) => {
                let predicate = format!("{EXECUTION_SECOND} >= ?1 AND {EXECUTION_SECOND} < ?2");
                db.execute(
                    &format!(
                        "DELETE FROM api_history_snapshots WHERE history_id IN (
                        SELECT id FROM api_history WHERE {predicate})"
                    ),
                    params![range.start, range.end],
                )?;
                db.execute(
                    &format!("DELETE FROM api_history WHERE {predicate}"),
                    params![range.start, range.end],
                )?;
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryIndex {
    id: String,
    summary: String,
}

impl HistoryIndex {
    fn encode(history: &History) -> Result<String> {
        let label = HistoryLabel::from(history);
        Ok(serde_json::to_string(&Self {
            id: history.request.id.clone(),
            summary: STANDARD.encode(api_requests::encode_json(&label)?),
        })?)
    }

    fn label(&self) -> Result<HistoryLabel> {
        let data = STANDARD.decode(&self.summary)?;
        api_requests::decode_json(data)
    }

    fn read(index: &str) -> Result<Self> {
        serde_json::from_str(index).map_err(|_| anyhow::anyhow!("执行历史索引格式无效"))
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
}

struct SearchLabel {
    request_id: String,
    label: HistoryLabel,
    terms: [String; 3],
}

#[derive(Default)]
pub(super) struct HistoryLabels {
    bytes: usize,
    entries: HashMap<String, Arc<SearchLabel>>,
}

impl HistoryLabels {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    fn get(&mut self, source: &str) -> Result<Arc<SearchLabel>> {
        if let Some(entry) = self.entries.get(source) {
            return Ok(entry.clone());
        }
        let index = HistoryIndex::read(source)?;
        let label = index.label().context("读取执行历史摘要失败")?;
        let terms = [
            label.name.to_lowercase(),
            label.request_url.to_lowercase(),
            label
                .response_url
                .as_deref()
                .unwrap_or_default()
                .to_lowercase(),
        ];
        let cost = 256
            + source.len()
            + index.id.len()
            + label.name.len()
            + label.method.len()
            + label.request_url.len()
            + label.response_url.as_ref().map_or(0, String::len)
            + terms.iter().map(String::len).sum::<usize>();
        let entry = Arc::new(SearchLabel {
            request_id: index.id,
            label,
            terms,
        });
        if cost <= LABEL_CACHE_BYTES {
            if self.bytes + cost > LABEL_CACHE_BYTES {
                self.clear();
            }
            self.bytes += cost;
            self.entries.insert(source.to_owned(), entry.clone());
        }
        Ok(entry)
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
    pub next: Option<HistoryCursor>,
}

#[derive(Clone, Debug)]
pub struct HistoryCursor(i64, String);

/// Owns the read location so history queries can run off the UI thread.
pub struct HistoryReader {
    path: PathBuf,
    location: Option<Location>,
    labels: Arc<Mutex<HistoryLabels>>,
}

pub struct HistoryWriter(HistoryReader);

impl Store {
    pub fn history_reader(&self) -> Result<HistoryReader> {
        ensure!(!self.unavailable(), "当前工作区无法读取执行历史");
        Ok(HistoryReader {
            path: self.path.clone(),
            location: self.location.clone(),
            labels: self.history_labels.clone(),
        })
    }

    pub fn prepare_history_write(
        &self,
    ) -> Result<impl FnOnce(HistoryChange<'_>) -> Result<()> + Send + 'static + use<>> {
        let writer = self.history_writer()?;
        Ok(move |change: HistoryChange<'_>| writer.write(change))
    }

    pub fn history_writer(&self) -> Result<HistoryWriter> {
        Ok(HistoryWriter(self.history_reader()?))
    }
}

impl HistoryWriter {
    fn check_location(&self) -> Result<()> {
        if let Some(location) = &self.0.location {
            location.check_current(&self.0.path)?;
        }
        Ok(())
    }

    pub fn write(&self, change: HistoryChange<'_>) -> Result<()> {
        self.check_location()?;
        let prepared = change.prepare().context("准备执行历史写入失败")?;
        self.commit(prepared)
    }

    /// The serialized snapshot is sufficient once SQLite begins the write.
    pub fn append(&self, mut entry: History) -> Result<()> {
        self.check_location()?;
        let (index, snapshot) =
            PreparedHistoryEntry::encode(&entry).context("准备执行历史写入失败")?;
        entry.output = Arc::default();
        self.commit(PreparedHistory::Append(vec![PreparedHistoryEntry {
            entry: &entry,
            index,
            snapshot,
        }]))
    }

    fn commit(&self, prepared: PreparedHistory<'_>) -> Result<()> {
        let mut db = connect(&self.0.path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.check_location()?;
        check_schema(&tx)?;
        prepared.apply(&tx).context("写入执行历史失败")?;
        tx.commit().context("提交执行历史失败")?;
        if !matches!(prepared, PreparedHistory::Append(_)) {
            self.0
                .labels
                .lock()
                .expect("执行历史摘要缓存锁已中毒")
                .clear();
        }
        Ok(())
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
        self.page_after(query, None, page, None, cancel)
    }

    pub fn page_after(
        &self,
        query: &str,
        range: Option<&HistoryRange>,
        page: usize,
        after: Option<&HistoryCursor>,
        cancel: &AtomicBool,
    ) -> Result<HistoryPage> {
        ensure!(!cancel.load(Ordering::Relaxed), "已取消读取执行历史");
        let Some(db) = self.connect()? else {
            return Ok(HistoryPage::default());
        };
        let query = query.to_lowercase();
        let offset = if after.is_some() { 0 } else { page }
            .checked_mul(PAGE_SIZE)
            .context("历史分页位置超出范围")?;
        let mut sql_offset = if query.is_empty() {
            i64::try_from(offset)?
        } else {
            0
        };
        let mut skip = if query.is_empty() { 0 } else { offset };
        let batch_size = if query.is_empty() {
            READ_BATCH
        } else {
            SEARCH_BATCH
        };
        let limit = batch_size as i64;
        let date_probe_rows = if query.is_empty() {
            DATE_PROBE_ROWS
        } else {
            SEARCH_BATCH * 4
        };
        let date_filter = range.map_or_else(String::new, |_| {
            format!("AND {EXECUTION_SECOND} >= ?5 AND {EXECUTION_SECOND} < ?6")
        });
        let by_position =
            format!("SELECT {HISTORY_COLUMNS} FROM api_history WHERE (position, id) > (?1, ?2)");
        let mut statement = db.prepare(&format!(
            "{by_position} {date_filter} ORDER BY position, id LIMIT ?3 OFFSET ?4"
        ))?;
        // Dense ranges can fill a batch in position order without sorting all date matches.
        let mut probe = if range.is_some() && sql_offset == 0 {
            Some(db.prepare(&format!(
                "SELECT * FROM ({by_position} ORDER BY position, id LIMIT {date_probe_rows})
                 WHERE {EXECUTION_SECOND} >= ?5 AND {EXECUTION_SECOND} < ?6
                 ORDER BY position, id LIMIT ?3 OFFSET ?4"
            ))?)
        } else {
            None
        };
        let mut cursor = after
            .cloned()
            .unwrap_or_else(|| HistoryCursor(i64::MIN, String::new()));
        let mut selected_cursor = None;
        let mut entries = Vec::with_capacity(PAGE_SIZE);
        loop {
            ensure!(!cancel.load(Ordering::Relaxed), "已取消读取执行历史");
            let batch = if let Some(range) = range {
                let args = params![
                    cursor.0,
                    cursor.1,
                    limit,
                    sql_offset,
                    range.start,
                    range.end
                ];
                let nearby = match &mut probe {
                    Some(probe) => HistoryRow::batch(probe.query(args)?)?,
                    None => Vec::new(),
                };
                if nearby.len() == batch_size {
                    nearby
                } else {
                    HistoryRow::batch(statement.query(args)?)?
                }
            } else {
                HistoryRow::batch(statement.query(params![cursor.0, cursor.1, limit, sql_offset])?)?
            };
            let Some(last) = batch.last() else { break };
            cursor = HistoryCursor(last.position, last.id.clone());
            sql_offset = 0;
            let scan_more = !query.is_empty() && batch.len() == batch_size;
            for row in batch {
                ensure!(!cancel.load(Ordering::Relaxed), "已取消读取执行历史");
                let entry = self
                    .labels
                    .lock()
                    .expect("执行历史摘要缓存锁已中毒")
                    .get(&row.index)?;
                if !query.is_empty() && !entry.terms.iter().any(|term| term.contains(&query)) {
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
                        next: selected_cursor,
                    });
                }
                let label = &entry.label;
                selected_cursor = Some(HistoryCursor(row.position, row.id.clone()));
                entries.push(HistorySummary {
                    id: row.id,
                    request_id: entry.request_id.clone(),
                    name: label.name.clone(),
                    method: label.method.clone(),
                    address: label.address().to_owned(),
                    timestamp: row.timestamp,
                    status: row.status,
                    duration_ms: row.duration_ms,
                });
            }
            if !scan_more {
                break;
            }
        }
        Ok(HistoryPage {
            entries,
            has_next: false,
            next: None,
        })
    }

    pub fn entry(&self, id: &str) -> Result<History> {
        let mut db = self.connect()?.context("历史记录不存在")?;
        let tx = db.transaction()?;
        let row = {
            let mut statement = tx.prepare(&format!(
                "SELECT {HISTORY_COLUMNS} FROM api_history WHERE id = ?1"
            ))?;
            let mut rows = statement.query([id])?;
            HistoryRow::read(rows.next()?.context("历史记录不存在")?)?
        };
        let snapshot = row.snapshot(&tx)?;
        tx.commit()?;
        row.open_snapshot(snapshot)
    }
}

struct HistoryRow {
    id: String,
    position: i64,
    timestamp: String,
    index: String,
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
        Ok(Self {
            id: row.get(0)?,
            position: row.get(1)?,
            timestamp: row.get(2)?,
            index: row.get(3)?,
            status: row.get(4)?,
            duration_ms: u64::try_from(row.get::<_, i64>(5)?)?,
            outcome: row.get(6)?,
        })
    }

    fn snapshot(&self, db: &Connection) -> Result<Vec<u8>> {
        db.query_row(
            "SELECT ciphertext FROM api_history_snapshots WHERE history_id = ?1",
            [&self.id],
            |row| row.get(0),
        )
        .optional()?
        .context("执行历史缺少快照")
    }

    fn open_snapshot(&self, bytes: Vec<u8>) -> Result<History> {
        let index = HistoryIndex::read(&self.index)?;
        let (request, output) =
            api_requests::open(&index.id, bytes).context("恢复 API 执行历史失败")?;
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
