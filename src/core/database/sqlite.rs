use super::{
    CancelAction, Cell, DatabaseDriver, DriverKind, Execution, QueryPreview, ResultSet,
    SqliteConfig,
    catalog::{
        self, BrowseReply, BrowseRequest, CatalogEntry, ChatSchema, PageCursor, PageCursors,
        PageKey, TABLE_PAGE_SIZE, TableChange, TableRef,
        design::{
            DesignCatalog, DesignSnapshot, FieldDesign, ItemGroup, TableDefinition, TableObjects,
            cell,
        },
        edit::{CommitOutcome, EditColumn, EditMetadata, rejected},
        mysql_catalog::{Find, Operator},
    },
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{
    Batch, Connection, OpenFlags, Params, Statement,
    fallible_iterator::FallibleIterator,
    hooks::{AuthAction, AuthContext, Authorization},
    params, params_from_iter,
    types::{Value, ValueRef},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

mod copy;
mod design;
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
    // Omitting CREATE and URI keeps a missing or mistyped path from creating another database.
    let db = Connection::open_with_flags(&config.path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .context("无法打开所选 SQLite 文件")?;
    ensure!(
        !db.is_readonly(rusqlite::MAIN_DB)?,
        "SQLite 数据库文件需要读写权限"
    );
    db.busy_timeout(Duration::from_secs(3))?;
    db.pragma_update(None, "foreign_keys", true)?;
    db.query_row("SELECT count(*) FROM main.sqlite_schema", [], |r| {
        r.get::<_, i64>(0)
    })
    .context("无法读取 SQLite 数据库目录")?;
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
    Ok((
        Box::new(Sqlite { db, cancelled }),
        format!("SQLite {} · 读写", rusqlite::version()),
        cancel,
    ))
}

struct Sqlite {
    db: Connection,
    cancelled: Arc<AtomicBool>,
}

fn quote(s: &str) -> String {
    catalog::quote_identifier(DriverKind::Sqlite, s)
}

fn rows(statement: &mut Statement<'_>, values: impl Params, limit: bool) -> Result<ResultSet> {
    Ok(rows_with_keys(statement, values, limit, &[], &mut QueryPreview::default())?.0)
}

fn rows_with_keys(
    statement: &mut Statement<'_>,
    values: impl Params,
    limit: bool,
    key_columns: &[usize],
    preview: &mut QueryPreview,
) -> Result<(ResultSet, Vec<Vec<PageKey>>)> {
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
    let mut keys = Vec::new();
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
        if !key_columns.is_empty() && keys.len() < TABLE_PAGE_SIZE {
            keys.push(
                key_columns
                    .iter()
                    .map(|&column| {
                        Ok(match row.get::<_, Value>(column)? {
                            Value::Null => PageKey::Null,
                            Value::Integer(number) => PageKey::Integer(number),
                            Value::Real(number) => PageKey::Real(number.to_bits()),
                            Value::Text(text) => PageKey::Text(text),
                            Value::Blob(bytes) => PageKey::Blob(bytes),
                        })
                    })
                    .collect::<rusqlite::Result<_>>()?,
            );
        }
        result.row_count += 1;
        preview.observe(&result);
    }
    Ok((result, keys))
}

fn value(cell: &Cell) -> Value {
    match cell {
        Cell::Null => Value::Null,
        Cell::Text(s) => Value::Text(s.clone()),
        Cell::Binary(b) => Value::Blob(b.clone()),
    }
}

fn metadata(db: &Connection, table: &TableRef) -> Result<EditMetadata> {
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
    info.read_only_reason = (relation != "table").then(|| "视图、虚拟表及其内部表只供浏览".into());
    Ok(info)
}

fn edit_metadata(db: &Connection, table: &TableRef) -> Result<EditMetadata> {
    let mut info = metadata(db, table)?;
    if info.read_only_reason.is_none()
        && info.primary_key.is_empty()
        && let Some(alias) =
            design::free_rowid_name(info.columns.iter().map(|field| field.name.as_str()))
    {
        let key = info.columns.len();
        info.columns.push(EditColumn {
            name: alias.into(),
            generated: true,
            binary: false,
            json_type: None,
        });
        info.primary_key.push(key);
        info.hidden_columns = 1;
    }
    Ok(info)
}

fn edit_projection(info: &EditMetadata) -> String {
    if info.hidden_columns == 1 {
        let alias = quote(&info.columns.last().unwrap().name);
        format!("*, {alias} AS {alias}")
    } else {
        "*".into()
    }
}

fn table_definition(db: &Connection, table: &TableRef) -> Result<String> {
    db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE name=?1 AND type IN ('table','view')",
        [&table.name],
        |row| row.get(0),
    )
    .context("无法读取 SQLite 表定义")
}

fn table_structure(db: &Connection, table: &TableRef) -> Result<(ResultSet, ResultSet)> {
    let columns = rows(&mut db.prepare("SELECT name AS 字段,type AS 类型,\"notnull\" AS 非空,dflt_value AS 默认值,pk AS 主键顺序,hidden AS 隐藏或生成 FROM pragma_table_xinfo(?1,'main') ORDER BY cid")?,[&table.name],false)?;
    let indexes = rows(&mut db.prepare("SELECT name AS 索引,\"unique\" AS 唯一索引, origin AS 来源,partial AS 部分索引 FROM pragma_index_list(?1,'main') ORDER BY seq")?,[&table.name],false)?;
    Ok((columns, indexes))
}

impl Sqlite {
    fn data(
        &self,
        table: &TableRef,
        page: u64,
        find: &Find,
        seek: Option<(&PageCursor, bool)>,
    ) -> Result<BrowseReply> {
        let info = edit_metadata(&self.db, table)?;
        let field = |name: &str| -> Result<String> {
            ensure!(
                info.columns[..info.columns.len() - info.hidden_columns]
                    .iter()
                    .any(|c| c.name == name),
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
            "SELECT {} FROM {}",
            edit_projection(&info),
            table.qualified_name(DriverKind::Sqlite)?
        );
        let mut order = Vec::<(String, bool)>::new();
        for (name, desc) in &find.order {
            field(name)?;
            order.push((name.clone(), *desc));
        }
        for &i in &info.primary_key {
            let name = &info.columns[i].name;
            if !find.order.iter().any(|(chosen, _)| chosen == name) {
                order.push((name.clone(), false));
            }
        }
        let key_columns = self.page_key_columns(table, &info, &order)?;
        let seek = seek.filter(|(boundary, _)| {
            !key_columns.is_empty()
                && boundary.driver == DriverKind::Sqlite
                && &boundary.table == table
                && boundary.order == order
                && boundary.values.len() == key_columns.len()
                && !boundary.values.contains(&PageKey::Null)
        });
        let backwards = seek.is_some_and(|(_, backwards)| backwards);
        let mut predicates = Vec::new();
        if !conditions.is_empty() {
            predicates.push(format!(
                "({})",
                conditions.join(if find.match_any { " OR " } else { " AND " })
            ));
        }
        if let Some((boundary, _)) = seek {
            predicates.push(sqlite_seek_predicate(
                &order,
                &boundary.values,
                backwards,
                &mut args,
            ));
        }
        if !predicates.is_empty() {
            sql.push_str(&format!(" WHERE {}", predicates.join(" AND ")));
        }
        if !order.is_empty() {
            let order_sql = order
                .iter()
                .map(|(name, desc)| {
                    format!(
                        "{} {}",
                        quote(name),
                        if *desc ^ backwards { "DESC" } else { "ASC" }
                    )
                })
                .collect::<Vec<_>>();
            sql.push_str(&format!(" ORDER BY {}", order_sql.join(", ")));
        }
        sql.push_str(&format!(" LIMIT {}", TABLE_PAGE_SIZE + 1));
        if seek.is_none() && page > 0 {
            let offset = page
                .checked_mul(TABLE_PAGE_SIZE as u64)
                .and_then(|v| i64::try_from(v).ok())
                .context("分页位置超出范围")?;
            sql.push_str(&format!(" OFFSET {offset}"));
        }
        let (mut result, mut keys) = rows_with_keys(
            &mut self.db.prepare(&sql)?,
            params_from_iter(args),
            false,
            &key_columns,
            &mut QueryPreview::default(),
        )?;
        if seek.is_some()
            && (result.rows.is_empty() || backwards && result.rows.len() < TABLE_PAGE_SIZE)
        {
            return self.data(table, page, find, None);
        }
        if backwards {
            result.rows.truncate(TABLE_PAGE_SIZE);
            result.rows.reverse();
            keys.reverse();
        }
        let mut reply = catalog::finish_data_page(result, page, info);
        if let BrowseReply::Data {
            page_cursors,
            has_more,
            ..
        } = &mut reply
        {
            if let Some((first, last)) = keys.first().zip(keys.last()) {
                *page_cursors = Some(PageCursors {
                    first: PageCursor {
                        driver: DriverKind::Sqlite,
                        table: table.clone(),
                        order: order.clone(),
                        values: first.clone(),
                    },
                    last: PageCursor {
                        driver: DriverKind::Sqlite,
                        table: table.clone(),
                        order,
                        values: last.clone(),
                    },
                });
            }
            *has_more |= backwards;
        }
        Ok(reply)
    }

    fn page_key_columns(
        &self,
        table: &TableRef,
        info: &EditMetadata,
        order: &[(String, bool)],
    ) -> Result<Vec<usize>> {
        if info.read_only_reason.is_some() || info.primary_key.is_empty() {
            return Ok(vec![]);
        }
        let mut st = self.db.prepare(
            "SELECT name FROM pragma_table_xinfo(?1,'main') WHERE \"notnull\" = 1
             OR (pk = 1 AND lower(type) = 'integer' AND NOT EXISTS (
                 SELECT 1 FROM pragma_index_list(?1,'main') WHERE origin = 'pk'))",
        )?;
        let required = st
            .query_map([&table.name], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()?;
        Ok(order
            .iter()
            .map(|(name, _)| {
                let position = info
                    .columns
                    .iter()
                    .position(|column| column.name == *name)?;
                (required.contains(name)
                    || (info.hidden_columns == 1 && position + 1 == info.columns.len()))
                .then_some(position)
            })
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default())
    }
}

fn sqlite_seek_predicate(
    order: &[(String, bool)],
    boundary: &[PageKey],
    backwards: bool,
    args: &mut Vec<Value>,
) -> String {
    let fields = order
        .iter()
        .map(|(name, _)| quote(name))
        .collect::<Vec<_>>();
    let start = args.len() + 1;
    args.extend(boundary.iter().map(|key| match key {
        PageKey::Null => Value::Null,
        PageKey::Integer(number) => Value::Integer(*number),
        PageKey::Unsigned(_) => unreachable!("SQLite cursors use signed integers"),
        PageKey::Real(bits) => Value::Real(f64::from_bits(*bits)),
        PageKey::Text(text) => Value::Text(text.clone()),
        PageKey::Blob(bytes) => Value::Blob(bytes.clone()),
    }));
    let markers = (start..start + boundary.len())
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>();
    let compare = |index: usize| if order[index].1 ^ backwards { "<" } else { ">" };
    if fields.len() == 1 {
        return format!("{} {} {}", fields[0], compare(0), markers[0]);
    }
    if order.iter().all(|(_, desc)| *desc == order[0].1) {
        return format!(
            "({}) {} ({})",
            fields.join(", "),
            compare(0),
            markers.join(", ")
        );
    }
    let branches = fields
        .iter()
        .enumerate()
        .map(|(index, field)| {
            let mut terms = (0..index)
                .map(|previous| format!("{} = {}", fields[previous], markers[previous]))
                .collect::<Vec<_>>();
            terms.push(format!("{field} {} {}", compare(index), markers[index]));
            format!("({})", terms.join(" AND "))
        })
        .collect::<Vec<_>>();
    format!("({})", branches.join(" OR "))
}

impl DatabaseDriver for Sqlite {
    fn read_transfer(&mut self, sql: &mut super::data_transfer::TableSql<'_>) -> Result<()> {
        self.transfer_table(sql)
    }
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
        self.execute_with_preview(sql, cancel, &mut QueryPreview::default())
    }

    fn execute_with_preview(
        &mut self,
        sql: &str,
        cancel: &AtomicBool,
        preview: &mut QueryPreview,
    ) -> Execution {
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
                let (mut set, _) = rows_with_keys(&mut statement, [], true, &[], preview)?;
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

    fn explain(&mut self, sql: &str, cancel: &AtomicBool) -> Execution {
        self.cancelled.store(false, Ordering::Relaxed);
        let result = (|| -> Result<Option<ResultSet>> {
            // SQLite can act on some PRAGMAs during preparation, even with EXPLAIN.
            self.db
                .authorizer(Some(|context: AuthContext<'_>| match context.action {
                    AuthAction::Select
                    | AuthAction::Recursive
                    | AuthAction::Read { .. }
                    | AuthAction::Function { .. }
                    | AuthAction::Insert { .. }
                    | AuthAction::Update { .. }
                    | AuthAction::Delete { .. } => Authorization::Allow,
                    _ => Authorization::Deny,
                }))?;
            let plan = (|| {
                let sql = format!("EXPLAIN QUERY PLAN\n{sql}");
                let mut batch = Batch::new(&self.db, &sql);
                let mut statement = batch.next()?.context("请输入要解释的 SQL 语句")?;
                ensure!(batch.next()?.is_none(), "一次只能解释一条 SQL 语句");
                if cancel.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                Ok(Some(rows(&mut statement, [], true)?))
            })();
            self.db
                .authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
            plan
        })();
        match result {
            Ok(plan) => Execution {
                results: plan.into_iter().collect(),
                ..Default::default()
            },
            Err(error) => Execution {
                error: Some(format!("{error:#}")),
                ..Default::default()
            },
        }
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
            BrowseRequest::ChatSchema { .. } => BrowseReply::ChatSchema(ChatSchema::from_rows(
                DriverKind::Sqlite,
                rows(
                    &mut self.db.prepare(
                        "SELECT t.schema, t.name, NULL, c.name, c.type, NULL
                         FROM pragma_table_list t
                         LEFT JOIN pragma_table_xinfo(t.name, 'main') c ON c.hidden <> 1
                         WHERE t.schema = 'main' AND t.type IN ('table', 'virtual')
                           AND t.name NOT GLOB 'sqlite_*'
                         ORDER BY t.name, c.cid",
                    )?,
                    [],
                    false,
                )?,
            )?),
            BrowseRequest::ColumnNames { table } => {
                ensure!(
                    table.database == "main" && table.schema.is_none(),
                    "SQLite 表仅支持 main"
                );
                let mut columns = self.db.prepare(
                    "SELECT name FROM pragma_table_xinfo(?1, 'main') WHERE hidden<>1 ORDER BY cid",
                )?;
                BrowseReply::Names(
                    columns
                        .query_map([&table.name], |row| row.get(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?,
                )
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
            BrowseRequest::SqliteDesignTables { object } => {
                let (kind, name) = object.as_ref().map_or((None, None), |(kind, name)| {
                    (Some(kind.keyword()), Some(name.as_str()))
                });
                let mut tables = self.db.prepare(
                    "SELECT t.name FROM pragma_table_list t
                     WHERE t.schema='main' AND t.type='table' AND t.name NOT GLOB 'sqlite_*'
                       AND (?1 IS NULL OR EXISTS (
                           SELECT 1 FROM main.sqlite_schema s
                           WHERE s.tbl_name=t.name AND s.type=?1 AND s.name=?2
                       )) ORDER BY t.name COLLATE NOCASE",
                )?;
                BrowseReply::Names(
                    tables
                        .query_map(params![kind, name], |row| row.get(0))?
                        .collect::<rusqlite::Result<_>>()?,
                )
            }
            BrowseRequest::DropView {
                table,
                materialized: false,
            } => {
                ensure!(!table.name.starts_with("sqlite_"), "系统对象受保护");
                self.db
                    .execute(&format!("DROP VIEW main.{}", quote(&table.name)), [])?;
                BrowseReply::TableChanged
            }
            BrowseRequest::Data { table, page } => {
                return self.data(table, *page, &Find::default(), None);
            }
            BrowseRequest::SqliteFind { table, page, find } => {
                return self.data(table, *page, find, None);
            }
            BrowseRequest::SqlSeek {
                table,
                page,
                find,
                boundary,
                backwards,
            } => {
                return self.data(table, *page, find, Some((boundary, *backwards)));
            }
            BrowseRequest::SqliteTransfer { table, transfer } => {
                self.transfer_data(table, transfer)?
            }
            BrowseRequest::Structure { table } => {
                let (columns, indexes) = table_structure(&self.db, table)?;
                BrowseReply::Structure { columns, indexes }
            }
            BrowseRequest::Design { table } => {
                let tx = self.db.transaction()?;
                let writable = metadata(&tx, table)?.read_only_reason.is_none();
                let sqlite_definition = table_definition(&tx, table)?;
                let (columns, indexes) = table_structure(&tx, table)?;
                let mut objects = TableObjects::default();
                *objects.items_mut(ItemGroup::Index) = design::read_indexes(&tx, table)?;
                if writable {
                    *objects.items_mut(ItemGroup::ForeignKey) =
                        catalog::design::sqlite::foreign::read(
                            &sqlite_definition,
                            columns.rows.len(),
                        )?;
                    for group in [ItemGroup::Unique, ItemGroup::Check] {
                        *objects.items_mut(group) = catalog::design::sqlite::constraints::read(
                            &sqlite_definition,
                            columns.rows.len(),
                            group,
                        )?;
                    }
                    *objects.items_mut(ItemGroup::Trigger) = design::read_triggers(&tx, table)?;
                    objects.options = catalog::design::sqlite::read_options(&sqlite_definition)?;
                }
                tx.commit()?;
                let mut fields: Vec<_> = columns
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(index, row)| FieldDesign {
                        source: Some(index),
                        name: cell(row, 0),
                        data_type: cell(row, 1),
                        not_null: cell(row, 2) == "1",
                        sqlite_default: cell(row, 3),
                        key: cell(row, 4).parse::<usize>().ok().filter(|key| *key != 0),
                        generated: matches!(cell(row, 5).as_str(), "2" | "3").then(String::new),
                        sqlite_virtual: cell(row, 5) == "2",
                        ..FieldDesign::for_driver(DriverKind::Sqlite)
                    })
                    .collect();
                if writable {
                    catalog::design::sqlite::read_field_options(&sqlite_definition, &mut fields)?;
                }
                BrowseReply::SqliteDesign {
                    catalog: Box::new(DesignCatalog {
                        snapshot: DesignSnapshot {
                            definition: TableDefinition {
                                fields,
                                objects,
                                ..Default::default()
                            },
                            sqlite_definition: Some(sqlite_definition),
                            ..Default::default()
                        },
                    }),
                    columns,
                    indexes,
                    writable,
                }
            }
            BrowseRequest::ChangeTable { table, change } => {
                if let TableChange::Design(edit) = change {
                    self.save_design(table, edit)?;
                    return Ok(BrowseReply::TableChanged);
                }
                let tx = self
                    .db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                ensure!(
                    metadata(&tx, table)?.read_only_reason.is_none(),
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
