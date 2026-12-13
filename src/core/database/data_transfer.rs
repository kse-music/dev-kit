//! One-shot transfers. Read and validate the source before issuing any target DDL.
//! The unnamed spool preserves statement boundaries (including embedded SQL and newlines).
use super::{
    ConnectionConfig, DatabaseDriver, DriverKind,
    catalog::{BrowseReply, BrowseRequest, TableRef, transfer::export_file, validate_name},
    connect_driver,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashSet,
    io::{BufReader, BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[cfg(test)]
mod tests;

pub struct Endpoint {
    pub config: ConnectionConfig,
    pub password: String,
    pub schema: Option<String>,
}

impl Endpoint {
    fn table(&self, name: &str) -> TableRef {
        TableRef {
            database: self.config.database(),
            schema: self.schema.clone(),
            name: name.into(),
        }
    }

    fn connect(&self) -> Result<Box<dyn DatabaseDriver>> {
        self.config.validate()?;
        ensure!(
            self.config.kind().is_sql()
                && !self.config.database().is_empty()
                && (!self.config.kind().has_schema_catalog()
                    || self.schema.as_ref().is_some_and(|s| !s.is_empty())),
            "请选择数据库和模式"
        );
        Ok(connect_driver(&self.config, &self.password)?.0)
    }

    fn tables(&self, driver: &mut dyn DatabaseDriver) -> Result<Vec<String>> {
        let BrowseReply::Tables(tables) = driver.browse(&BrowseRequest::Tables {
            database: self.config.database(),
            schema: self.schema.clone(),
        })?
        else {
            bail!("未返回表目录")
        };
        Ok(tables.into_iter().map(|entry| entry.table.name).collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Gbk,
    Utf16Le,
}

pub enum Destination {
    Database(Endpoint),
    File(PathBuf, Encoding),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Create,
    Skip,
    Replace,
}

#[derive(Clone, Debug)]
pub struct Mapping {
    pub source: String,
    pub target: String,
    pub action: Action,
}

#[derive(Clone, Copy)]
pub struct Options {
    pub indexes: bool,
    pub foreign_keys: bool,
    pub triggers: bool,
    pub transaction: bool,
    pub batch: usize,
    pub stop_on_error: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            indexes: true,
            foreign_keys: true,
            triggers: false,
            transaction: true,
            batch: 1000,
            stop_on_error: true,
        }
    }
}

pub struct Transfer {
    pub source: Endpoint,
    pub destination: Destination,
    pub tables: Vec<Mapping>,
    pub options: Options,
}

pub enum Progress {
    Reading(usize),
    Writing(usize, u64),
    Written(usize, u64),
    Failed(usize),
}

pub fn name_key(kind: DriverKind, name: &str) -> String {
    if matches!(kind, DriverKind::Sqlite | DriverKind::SqlServer) {
        name.to_ascii_lowercase()
    } else {
        name.to_owned()
    }
}

pub fn check_names(kind: DriverKind, tables: &[Mapping]) -> Result<()> {
    let mut targets = HashSet::new();
    let mut sources = HashSet::new();
    for m in tables {
        validate_name(kind, &m.target)?;
        ensure!(sources.insert(&m.source), "重复选择了源表");
        let key = name_key(kind, &m.target);
        ensure!(targets.insert(key), "目标表名重复，请修改后继续");
    }
    ensure!(
        tables.iter().any(|m| m.action != Action::Skip),
        "没有需要传输的表，请检查选择和同名表处理方式"
    );
    Ok(())
}

pub fn check_pair(
    source: &ConnectionConfig,
    schema: Option<&str>,
    target: &ConnectionConfig,
    to: Option<&str>,
) -> Result<()> {
    ensure!(
        source.connection_type() == target.connection_type(),
        "请选择相同类型的数据库连接"
    );
    let same = if let (ConnectionConfig::Sqlite(a), ConnectionConfig::Sqlite(b)) = (source, target)
    {
        a.path.canonicalize()? == b.path.canonicalize()?
    } else {
        let (a, port, ..) = source.endpoint();
        let (b, other, ..) = target.endpoint();
        a.eq_ignore_ascii_case(b)
            && port == other
            && source.database().eq_ignore_ascii_case(&target.database())
            && schema
                .unwrap_or_default()
                .eq_ignore_ascii_case(to.unwrap_or_default())
    };
    ensure!(!same, "源和目标不能是同一个数据库和模式");
    Ok(())
}

pub fn check_output(config: &ConnectionConfig, path: &Path) -> Result<()> {
    if let ConnectionConfig::Sqlite(s) = config {
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let mut active = s.path.as_os_str().to_owned();
            active.push(suffix);
            let active = Path::new(&active);
            ensure!(
                active != path
                    && !(active.try_exists()?
                        && path.try_exists()?
                        && active.canonicalize()? == path.canonicalize()?),
                "请选择独立的 SQL 文件，不能覆盖数据库文件"
            );
        }
    }
    Ok(())
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "传输已停止");
    Ok(())
}

pub(super) struct TableSql<'a> {
    pub source: &'a TableRef,
    pub target: &'a TableRef,
    pub options: Options,
    pub mappings: &'a [Mapping],
    pub deferred: &'a mut Vec<String>,
    pub rows: u64,
    pub cancel: &'a AtomicBool,
    pub out: &'a mut dyn Write,
    pub batch: String,
    pub batch_rows: usize,
}

impl TableSql<'_> {
    pub fn statement(&mut self, sql: &str) -> Result<()> {
        self.flush()?;
        self.emit(sql)
    }
    fn emit(&mut self, sql: &str) -> Result<()> {
        check_cancel(self.cancel)?;
        self.out.write_all(&(sql.len() as u64).to_le_bytes())?;
        self.out.write_all(sql.as_bytes())?;
        Ok(())
    }
    pub fn row(&mut self, prefix: &str, values: &str) -> Result<()> {
        check_cancel(self.cancel)?;
        if self.batch_rows == 0 {
            self.batch.push_str(prefix)
        } else {
            self.batch.push(',')
        }
        self.batch.push('(');
        self.batch.push_str(values);
        self.batch.push(')');
        self.rows += 1;
        self.batch_rows += 1;
        if self.batch_rows >= self.options.batch || self.batch.len() >= 512 * 1024 {
            self.flush()?
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        if self.batch_rows != 0 {
            let mut sql = std::mem::take(&mut self.batch);
            self.emit(&sql)?;
            sql.clear();
            self.batch = sql;
            self.batch_rows = 0;
        }
        Ok(())
    }
}

fn encode(out: &mut impl Write, encoding: Encoding, text: &str) -> Result<()> {
    match encoding {
        Encoding::Utf8 => out.write_all(text.as_bytes())?,
        Encoding::Gbk => {
            let (bytes, _, bad) = encoding_rs::GBK.encode(text);
            ensure!(!bad, "数据含有 GBK 无法表示的字符，请使用 UTF-8");
            out.write_all(&bytes)?;
        }
        Encoding::Utf16Le => {
            for unit in text.encode_utf16() {
                out.write_all(&unit.to_le_bytes())?
            }
        }
    }
    Ok(())
}

fn execute(db: &mut dyn DatabaseDriver, sql: &str, cancel: &AtomicBool) -> Result<()> {
    check_cancel(cancel)?;
    let reply = db.execute(sql, cancel);
    ensure!(!reply.cancelled, "传输已停止");
    if let Some(error) = reply.error {
        return Err(anyhow::Error::msg(error).context("目标执行失败，请检查权限、约束及依赖对象"));
    }
    ensure!(!reply.disconnected, "目标连接中断，请核对实际结果");
    if sql == "PRAGMA foreign_key_check" {
        ensure!(
            !reply.results.iter().any(|result| result.row_count > 0),
            "目标存在外键冲突，请检查依赖表"
        );
    }
    Ok(())
}

impl Transfer {
    pub fn run(&self, cancel: &AtomicBool, mut progress: impl FnMut(Progress)) -> Result<()> {
        let kind = self.source.config.kind();
        check_cancel(cancel)?;
        check_names(kind, &self.tables)?;
        ensure!(self.options.batch > 0, "无效的批次大小");
        let mut file = None;
        let mut target = None;
        let mut encoding = Encoding::Utf8;
        let to = match &self.destination {
            Destination::Database(db) => {
                check_pair(
                    &self.source.config,
                    self.source.schema.as_deref(),
                    &db.config,
                    db.schema.as_deref(),
                )?;
                db
            }
            Destination::File(path, codec) => {
                ensure!(
                    self.tables.iter().all(|t| t.action == Action::Create),
                    "SQL 文件仅支持新建表"
                );
                check_output(&self.source.config, path)?;
                encoding = *codec;
                file = Some(export_file(path)?);
                &self.source
            }
        };
        let mut source = self.source.connect().context("无法打开源连接")?;
        let names = self
            .source
            .tables(&mut *source)
            .context("读取源表目录失败")?
            .into_iter()
            .collect::<HashSet<_>>();
        let mut stage = BufWriter::new(tempfile::tempfile().context("无法创建传输临时文件")?);
        let mut deferred = vec![];
        let mut prepared = vec![];
        let mut options = self.options;
        if matches!(kind, DriverKind::Oracle | DriverKind::Dameng) {
            options.batch = 1
        }
        if kind == DriverKind::SqlServer {
            options.batch = options.batch.min(1000)
        }
        let mut failures = 0;
        for (i, m) in self
            .tables
            .iter()
            .enumerate()
            .filter(|(_, m)| m.action != Action::Skip)
        {
            check_cancel(cancel)?;
            progress(Progress::Reading(i));
            ensure!(names.contains(&m.source), "源表已变化，请重新选择对象");
            let from = self.source.table(&m.source);
            let dest = to.table(&m.target);
            let offset = stage.stream_position()?;
            let len = deferred.len();
            let mut sql = TableSql {
                source: &from,
                target: &dest,
                options,
                mappings: &self.tables,
                deferred: &mut deferred,
                rows: 0,
                cancel,
                out: &mut stage,
                batch: String::new(),
                batch_rows: 0,
            };
            if let Err(err) = source.read_transfer(&mut sql).and_then(|_| sql.flush()) {
                progress(Progress::Failed(i));
                check_cancel(cancel)?;
                if options.stop_on_error || file.is_some() {
                    return Err(err.context(format!(
                        "读取表 {} 失败，未写入目标。请检查源表类型、权限和依赖",
                        m.source
                    )));
                }
                deferred.truncate(len);
                failures += 1;
                continue;
            }
            let count = sql.rows;
            prepared.push((i, offset, stage.stream_position()? - offset, count));
        }
        drop(source);
        check_cancel(cancel)?;
        ensure!(!prepared.is_empty(), "没有成功读取的表，未写入目标");
        let mut reader = BufReader::new(stage.into_inner().map_err(|e| e.into_error())?);
        if let Destination::Database(db) = &self.destination {
            let mut connection = db.connect().context("无法打开目标连接")?;
            let current = db
                .tables(&mut *connection)
                .context("读取目标表目录失败")?
                .into_iter()
                .map(|n| name_key(kind, &n))
                .collect::<HashSet<_>>();
            for m in &self.tables {
                let present = current.contains(&name_key(kind, &m.target));
                ensure!(
                    present == (m.action != Action::Create),
                    "目标表目录已变化，请返回并重新核对同名表"
                );
            }
            target = Some(connection);
        }
        let mut output = file.as_mut().map(|f| BufWriter::new(f.as_file_mut()));
        if let Some(out) = &mut output
            && encoding == Encoding::Utf16Le
        {
            out.write_all(&[0xff, 0xfe])?
        }
        let mut send = |sql: &str| -> Result<()> {
            check_cancel(cancel)?;
            if let Some(out) = &mut output {
                encode(out, encoding, sql)?;
                let end = if kind == DriverKind::Oracle && sql.trim_end().ends_with(';') {
                    "\n/\n"
                } else {
                    ";\n"
                };
                encode(out, encoding, end)
            } else {
                execute(
                    target.as_mut().context("目标连接不可用")?.as_mut(),
                    sql,
                    cancel,
                )
            }
        };
        // SQLite DROP TABLE can cascade deletes to unselected tables. Rebuild with
        // enforcement suspended on this connection and validate before committing.
        let atomic = match kind {
            DriverKind::Sqlite => {
                options.transaction || matches!(self.destination, Destination::Database(_))
            }
            DriverKind::Postgres | DriverKind::SqlServer => options.transaction,
            _ => false,
        };
        if kind == DriverKind::Sqlite && atomic {
            send("PRAGMA foreign_keys=OFF")?
        }
        if atomic {
            send(if kind == DriverKind::SqlServer {
                "BEGIN TRANSACTION"
            } else {
                "BEGIN"
            })?
        }
        if kind == DriverKind::Postgres {
            send("SET search_path=pg_catalog")?;
            send("SET standard_conforming_strings=on")?;
            send("SET DateStyle=ISO")?;
            send("SET IntervalStyle=postgres")?;
        }
        if kind == DriverKind::Mysql {
            send("SET @devkit_transfer_mode=@@SESSION.sql_mode")?;
            send(
                "SET SESSION sql_mode=CONCAT_WS(',',NULLIF(@@SESSION.sql_mode,''),'NO_AUTO_VALUE_ON_ZERO')",
            )?;
        }
        for (i, offset, bytes, rows) in prepared {
            let m = &self.tables[i];
            progress(Progress::Writing(i, rows));
            let mut apply = || -> Result<()> {
                if m.action == Action::Replace {
                    let name = to.table(&m.target).qualified_name(kind)?;
                    send(&format!("DROP TABLE {name}"))?;
                }
                reader.seek(std::io::SeekFrom::Start(offset))?;
                let mut stream = (&mut reader).take(bytes);
                let mut buf = vec![];
                while stream.limit() > 0 {
                    let mut size = [0; 8];
                    stream.read_exact(&mut size)?;
                    let len = u64::from_le_bytes(size);
                    ensure!(len <= stream.limit(), "传输临时文件不完整");
                    buf.resize(len.try_into()?, 0);
                    stream.read_exact(&mut buf)?;
                    send(std::str::from_utf8(&buf)?)?;
                }
                Ok(())
            };
            if let Err(e) = apply() {
                progress(Progress::Failed(i));
                check_cancel(cancel)?;
                return Err(e.context(format!(
                    "写入表 {} 失败，请检查目标约束、权限和实际写入结果",
                    m.target
                )));
            }
            progress(Progress::Written(i, rows));
        }
        for ddl in deferred {
            send(&ddl).context("创建外键失败，请检查目标依赖表")?
        }
        if kind == DriverKind::Sqlite
            && atomic
            && matches!(self.destination, Destination::Database(_))
        {
            send("PRAGMA foreign_key_check").context("外键校验未通过，已取消提交，请检查依赖表")?;
        }
        if atomic || kind == DriverKind::Oracle {
            send("COMMIT").context("提交失败，请核对目标数据，不会自动重试")?
        }
        if matches!(self.destination, Destination::File(..)) {
            if kind == DriverKind::Sqlite && atomic {
                send("PRAGMA foreign_keys=ON")?
            }
            if kind == DriverKind::Mysql {
                send("SET SESSION sql_mode=@devkit_transfer_mode")?
            }
        }
        if let Some(out) = output.as_mut() {
            out.flush()?
        }
        drop(output);
        if let (Some(file), Destination::File(path, _)) = (file, &self.destination) {
            check_cancel(cancel)?;
            file.persist(path).context("保存 SQL 文件失败")?;
        }
        ensure!(failures == 0, "部分源表读取失败，已传输其余表");
        Ok(())
    }
}
