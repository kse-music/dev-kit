use super::{
    CancelAction, Cell, DatabaseDriver, DriverKind, Execution, ResultSet, SqliteConfig,
    catalog::{
        self, BrowseReply, BrowseRequest, CatalogEntry, TABLE_PAGE_SIZE, TableChange, TableRef,
        edit::{CommitOutcome, EditColumn, EditMetadata, rejected},
        mysql_catalog::{Find, Operator},
    },
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{
    Batch, Connection, OpenFlags, Params, Statement,
    fallible_iterator::FallibleIterator,
    params, params_from_iter,
    types::{Value, ValueRef},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

mod copy;
mod dump;
mod editing;
mod transfer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    Table,
    View,
    Index,
    Trigger,
}

impl ObjectKind {
    fn keyword(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::View => "view",
            Self::Index => "index",
            Self::Trigger => "trigger",
        }
    }
}

impl SqliteConfig {
    pub fn create_file(path: &std::path::Path) -> Result<()> {
        let parent = path.parent().context("请选择新文件的位置")?;
        let temporary = tempfile::NamedTempFile::new_in(parent)?.into_temp_path();
        {
            let db = Connection::open_with_flags(&temporary, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            // Materialize the SQLite 3 header even when the new database has no tables.
            db.pragma_update(None, "user_version", 0)?;
        }
        temporary
            .persist_noclobber(path)
            .context("无法新建数据库，请选择尚不存在的文件名")?;
        Ok(())
    }
}

pub(super) fn connect(
    config: &SqliteConfig,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    let flags = if config.read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    // Omitting CREATE and URI keeps a missing or mistyped path from creating another database.
    let db =
        Connection::open_with_flags(&config.path, flags).context("无法打开所选 SQLite 文件")?;
    db.busy_timeout(Duration::from_secs(3))?;
    db.pragma_update(None, "foreign_keys", true)?;
    db.query_row("SELECT count(*) FROM main.sqlite_schema", [], |r| {
        r.get::<_, i64>(0)
    })
    .context("无法读取 SQLite 数据库目录")?;
    if config.read_only {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        db.pragma_update(None, "query_only", true)?;
        db.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Attach { .. } => Authorization::Deny,
            AuthAction::Pragma {
                pragma_name,
                pragma_value: Some(_),
            } if pragma_name.eq_ignore_ascii_case("query_only") => Authorization::Deny,
            _ => Authorization::Allow,
        }))?;
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let progress = cancelled.clone();
    db.progress_handler(4096, Some(move || progress.load(Ordering::Relaxed)))?;
    let signal = cancelled.clone();
    let interrupt = db.get_interrupt_handle();
    let cancel: CancelAction = Arc::new(move || {
        signal.store(true, Ordering::Relaxed);
        interrupt.interrupt();
        Ok(())
    });
    let mode = if config.read_only { "只读" } else { "读写" };
    Ok((
        Box::new(Sqlite {
            db,
            read_only: config.read_only,
            cancelled,
        }),
        format!("SQLite {} · {mode}", rusqlite::version()),
        cancel,
    ))
}

struct Sqlite {
    db: Connection,
    read_only: bool,
    cancelled: Arc<AtomicBool>,
}

fn quote(s: &str) -> String {
    catalog::quote_identifier(DriverKind::Sqlite, s)
}

fn rows(statement: &mut Statement<'_>, values: impl Params, limit: bool) -> Result<ResultSet> {
    let columns: Vec<_> = statement
        .column_names()
        .iter()
        .map(|v| v.to_string())
        .collect();
    let mut result = ResultSet {
        columns,
        ..Default::default()
    };
    let mut cursor = statement.query(values)?;
    while let Some(row) = cursor.next()? {
        if limit && result.rows.len() == super::ROW_LIMIT {
            result.row_count += 1;
            continue;
        }
        let mut cells = Vec::with_capacity(result.columns.len());
        for i in 0..result.columns.len() {
            cells.push(match row.get_ref(i)? {
                ValueRef::Null => Cell::Null,
                ValueRef::Integer(n) => Cell::Text(n.to_string()),
                ValueRef::Real(n) => Cell::Text(n.to_string()),
                ValueRef::Text(v) => Cell::Text(
                    std::str::from_utf8(v)
                        .context("字段含有无效 UTF-8 文本")?
                        .into(),
                ),
                ValueRef::Blob(v) => Cell::Binary(v.to_vec()),
            });
        }
        result.rows.push(cells);
        result.row_count += 1;
    }
    Ok(result)
}

fn value(cell: &Cell) -> Value {
    match cell {
        Cell::Null => Value::Null,
        Cell::Text(s) => Value::Text(s.clone()),
        Cell::Binary(b) => Value::Blob(b.clone()),
    }
}

fn metadata(db: &Connection, table: &TableRef, read_only: bool) -> Result<EditMetadata> {
    let relation: String = db
        .query_row(
            "SELECT type FROM pragma_table_list WHERE schema='main' AND name=?1",
            [&table.name],
            |r| r.get(0),
        )
        .context("表或视图已不存在")?;
    let mut info = EditMetadata::default();
    let mut keys = Vec::new();
    let mut st = db.prepare(
        "SELECT name,pk,hidden FROM pragma_table_xinfo(?1,'main') WHERE hidden<>1 ORDER BY cid",
    )?;
    let mut cursor = st.query([&table.name])?;
    while let Some(row) = cursor.next()? {
        let pk = row.get::<_, u32>(1)?;
        if pk > 0 {
            keys.push((pk, info.columns.len()));
        }
        info.columns.push(EditColumn {
            name: row.get(0)?,
            generated: row.get::<_, u8>(2)? != 0,
            binary: false,
            json_type: None,
        });
    }
    keys.sort_unstable();
    info.primary_key = keys.into_iter().map(|(_, index)| index).collect();
    info.read_only_reason = if read_only {
        Some("连接以只读方式打开".into())
    } else if relation != "table" {
        Some("视图、虚拟表及其内部表只供浏览".into())
    } else {
        None
    };
    Ok(info)
}

impl Sqlite {
    fn data(&self, table: &TableRef, page: u64, find: &Find) -> Result<BrowseReply> {
        let info = metadata(&self.db, table, self.read_only)?;
        let field = |name: &str| -> Result<String> {
            ensure!(
                info.columns.iter().any(|c| c.name == name),
                "字段已不存在，请刷新表"
            );
            Ok(quote(name))
        };
        let mut conditions = Vec::new();
        let mut args = Vec::new();
        for (name, op, cell) in &find.filters {
            let col = field(name)?;
            let predicate = match (op, cell) {
                (Operator::Equal, Cell::Null) => format!("{col} IS NULL"),
                (Operator::NotEqual, Cell::Null) => format!("{col} IS NOT NULL"),
                (_, Cell::Null) => bail!("NULL 仅支持相等或不相等筛选"),
                (op, v) => {
                    if matches!(op, Operator::Contains | Operator::NotContains) {
                        args.push(value(v));
                        let comparison = if *op == Operator::Contains { ">" } else { "=" };
                        format!("instr({col}, ?) {comparison} 0")
                    } else {
                        let comparison = match op {
                            Operator::Equal => "=",
                            Operator::NotEqual => "<>",
                            Operator::Less => "<",
                            Operator::Greater => ">",
                            _ => unreachable!(),
                        };
                        let operand = if let Cell::Text(s) = v
                            && let Ok(real) = s.parse::<f64>()
                        {
                            args.push(
                                s.parse::<i64>()
                                    .map(Value::Integer)
                                    .unwrap_or(Value::Real(real)),
                            );
                            args.push(Value::Real(real));
                            args.push(value(v));
                            format!(
                                "CASE typeof({col}) WHEN 'integer' THEN ? WHEN 'real' THEN ? ELSE ? END"
                            )
                        } else {
                            args.push(value(v));
                            "?".into()
                        };
                        format!("{col} {comparison} {operand}")
                    }
                }
            };
            conditions.push(predicate);
        }
        let mut sql = format!(
            "SELECT * FROM {}",
            table.qualified_name(DriverKind::Sqlite)?
        );
        if !conditions.is_empty() {
            sql.push_str(&format!(
                " WHERE {}",
                conditions.join(if find.match_any { " OR " } else { " AND " })
            ));
        }
        let mut order = Vec::new();
        for (name, desc) in &find.order {
            order.push(format!(
                "{} {}",
                field(name)?,
                if *desc { "DESC" } else { "ASC" }
            ));
        }
        for &i in &info.primary_key {
            let name = &info.columns[i].name;
            if !find.order.iter().any(|(chosen, _)| chosen == name) {
                order.push(quote(name));
            }
        }
        if !order.is_empty() {
            sql.push_str(&format!(" ORDER BY {}", order.join(", ")));
        }
        let offset = page
            .checked_mul(TABLE_PAGE_SIZE as u64)
            .and_then(|v| i64::try_from(v).ok())
            .context("分页位置超出范围")?;
        sql.push_str(&format!(" LIMIT {} OFFSET {offset}", TABLE_PAGE_SIZE + 1));
        let result = rows(&mut self.db.prepare(&sql)?, params_from_iter(args), false)?;
        Ok(catalog::finish_data_page(result, page, info))
    }
}

impl DatabaseDriver for Sqlite {
    fn commit_open_table_transaction(
        &mut self,
        table: &TableRef,
        columns: &[String],
        changes: &[catalog::edit::RowChange],
    ) -> CommitOutcome {
        if let Err(error) = Self::write_rows(&self.db, table, columns, changes) {
            return match self.db.execute_batch("ROLLBACK") {
                Ok(()) => rejected(error),
                Err(rollback) => CommitOutcome::Unknown {
                    message: format!("提交失败且无法确认回滚：{error:#}；{rollback:#}"),
                },
            };
        }
        match self.db.execute_batch("COMMIT") {
            Ok(()) => CommitOutcome::Committed {
                rows: changes.len(),
            },
            Err(error) => CommitOutcome::Unknown {
                message: format!("未收到提交确认：{error:#}"),
            },
        }
    }

    fn execute(&mut self, sql: &str, cancel: &AtomicBool) -> Execution {
        self.cancelled.store(false, Ordering::Relaxed);
        let mut exec = Execution::default();
        let result = (|| -> Result<()> {
            let mut batch = Batch::new(&self.db, sql);
            while let Some(mut statement) = batch.next()? {
                if cancel.load(Ordering::Relaxed) {
                    exec.cancelled = true;
                    break;
                }
                let before = self.db.total_changes();
                let mut set = rows(&mut statement, [], true)?;
                if set.columns.is_empty() {
                    set.affected_rows = Some(if self.db.total_changes() == before {
                        0
                    } else {
                        self.db.changes()
                    });
                }
                exec.results.push(set);
            }
            Ok(())
        })();
        if let Err(error) = result {
            exec.error = Some(format!("{error:#}"));
        }
        exec
    }

    fn browse(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        if let Some(name) = request.database() {
            ensure!(name == "main", "请选择 main 数据库");
        }
        Ok(match request {
            BrowseRequest::CreateSqlView {
                table,
                view,
                replace,
            } => {
                ensure!(!self.read_only, "连接以只读方式打开");
                let sql = view.create_sql(DriverKind::Sqlite, table, *replace)?;
                let tx = self
                    .db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                let triggers = if *replace {
                    let mut query = tx.prepare(
                        "SELECT sql FROM main.sqlite_schema WHERE type='trigger' AND tbl_name=?1",
                    )?;
                    let triggers = query
                        .query_map([&table.name], |r| r.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    drop(query);
                    tx.execute(&format!("DROP VIEW main.{}", quote(&table.name)), [])?;
                    triggers
                } else {
                    Vec::new()
                };
                {
                    let mut batch = rusqlite::Batch::new(&tx, &sql);
                    let mut statement = batch.next()?.context("缺少视图定义")?;
                    ensure!(batch.next()?.is_none(), "视图定义只允许一条语句");
                    statement.execute([])?;
                }
                for trigger in triggers {
                    tx.execute_batch(&trigger)?;
                }
                tx.commit()?;
                BrowseReply::TableChanged
            }
            BrowseRequest::PreviewSqlView { view, explain, .. } => {
                let sql = view.preview_sql(DriverKind::Sqlite, *explain)?;
                let mut batch = rusqlite::Batch::new(&self.db, &sql);
                let mut statement = batch.next()?.context("缺少视图定义")?;
                ensure!(
                    statement.readonly() && batch.next()?.is_none(),
                    "预览只允许一条只读语句"
                );
                BrowseReply::ViewPreview(rows(&mut statement, [], true)?)
            }
            BrowseRequest::SqliteDump { table, path, data } => {
                self.dump(table.as_deref(), path, *data)?;
                BrowseReply::SqliteExported
            }
            BrowseRequest::Databases => BrowseReply::Names(vec!["main".into()]),
            BrowseRequest::Tables { schema: None, .. } => {
                let sql = "SELECT t.name, CASE WHEN EXISTS(SELECT 1 FROM main.sqlite_schema i WHERE i.type='index' AND i.tbl_name=t.name) THEN '是' ELSE '否' END,
                    CASE WHEN EXISTS(SELECT 1 FROM main.sqlite_schema g WHERE g.type='trigger' AND g.tbl_name=t.name) THEN '是' ELSE '否' END, t.rootpage
                    FROM main.sqlite_schema t WHERE t.type='table' AND t.name NOT GLOB 'sqlite_*' ORDER BY t.name COLLATE NOCASE";
                BrowseReply::Tables(CatalogEntry::from_rows(
                    "main",
                    None,
                    rows(&mut self.db.prepare(sql)?, [], false)?,
                )?)
            }
            BrowseRequest::SqliteObjects(kind) => {
                let mut st = self.db.prepare("SELECT name FROM main.sqlite_schema WHERE type=?1 AND name NOT GLOB 'sqlite_*' ORDER BY name COLLATE NOCASE")?;
                BrowseReply::Names(
                    st.query_map([kind.keyword()], |r| r.get(0))?
                        .collect::<rusqlite::Result<_>>()?,
                )
            }
            BrowseRequest::SqliteDefinition { kind, name } => BrowseReply::Definition(
                self.db
                    .query_row(
                        "SELECT sql FROM main.sqlite_schema WHERE type=?1 AND name=?2",
                        params![kind.keyword(), name],
                        |r| r.get(0),
                    )
                    .context("无法读取对象定义")?,
            ),
            BrowseRequest::DropView {
                table,
                materialized: false,
            } => {
                ensure!(!self.read_only, "连接以只读方式打开");
                ensure!(!table.name.starts_with("sqlite_"), "系统对象受保护");
                self.db
                    .execute(&format!("DROP VIEW main.{}", quote(&table.name)), [])?;
                BrowseReply::TableChanged
            }
            BrowseRequest::Data { table, page } => {
                return self.data(table, *page, &Find::default());
            }
            BrowseRequest::SqliteFind { table, page, find } => {
                return self.data(table, *page, find);
            }
            BrowseRequest::SqliteTransfer { table, transfer } => {
                self.transfer_data(table, transfer)?
            }
            BrowseRequest::Structure { table } => {
                let columns = rows(&mut self.db.prepare("SELECT name AS 字段,type AS 类型,\"notnull\" AS 非空,dflt_value AS 默认值,pk AS 主键顺序,hidden AS 隐藏或生成 FROM pragma_table_xinfo(?1,'main') ORDER BY cid")?,[&table.name],false)?;
                let indexes = rows(&mut self.db.prepare("SELECT name AS 索引,\"unique\" AS 唯一索引, origin AS 来源,partial AS 部分索引 FROM pragma_index_list(?1,'main') ORDER BY seq")?,[&table.name],false)?;
                BrowseReply::Structure { columns, indexes }
            }
            BrowseRequest::ChangeTable { table, change } => {
                ensure!(!self.read_only, "连接以只读方式打开");
                let tx = self
                    .db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                ensure!(
                    metadata(&tx, table, false)?.read_only_reason.is_none(),
                    "只能修改普通表"
                );
                change.validate(DriverKind::Sqlite, table)?;
                match change {
                    TableChange::Copy(name) | TableChange::CopyStructure(name) => copy::copy_table(
                        &tx,
                        &table.name,
                        name,
                        matches!(change, TableChange::Copy(_)),
                    )?,
                    TableChange::Rename(_) | TableChange::DeleteRows | TableChange::Drop => {
                        tx.execute(&change.statement(table, DriverKind::Sqlite)?, [])?;
                    }
                    _ => bail!("不支持此 SQLite 表操作"),
                }
                tx.commit()?;
                BrowseReply::TableChanged
            }
            BrowseRequest::Commit {
                table,
                columns,
                changes,
            } => BrowseReply::Commit(match self.commit_rows(table, columns, changes) {
                Ok(()) => CommitOutcome::Committed {
                    rows: changes.len(),
                },
                Err(e) => rejected(e),
            }),
            _ => bail!("SQLite 不支持此目录操作"),
        })
    }
}
