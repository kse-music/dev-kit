mod design;
mod edit;
mod transfer;
use super::catalog::{
    BrowseReply, BrowseRequest, CatalogEntry, CatalogNamespace, ChatSchema, PgObjectKind,
    SqlObjectKind, data_page, edit::EditMetadata, quote_identifier,
};
use super::nosql::{interruptible, no_cancel_connection, runtime};
use super::{
    CancelAction, Cell, DatabaseDriver, DriverKind, Execution, QUERY_TIMEOUT, ROW_LIMIT, ResultSet,
    ServerConfig,
};
use anyhow::{Context, Result};
use dm_rust::{ConnectOptions, Connection, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub(super) fn connect(
    config: &ServerConfig,
    password: &str,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    let runtime = runtime()?;
    let mut options = ConnectOptions::new(&config.host, config.port, &config.user, password);
    options.app_name = "DevKit".into();
    options.request_timeout = Some(QUERY_TIMEOUT);
    options.require_tls = config.tls;
    options.schema = (!config.database.is_empty()).then(|| config.database.clone());
    let connection = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), Connection::connect(&options))
            .await
            .context("达梦连接超时")?
            .context("达梦登录失败")
    })?;
    let description = format!("达梦 {}", connection.server_version().unwrap_or("DM8"));
    Ok((
        Box::new(DamengDriver {
            runtime,
            connection,
        }),
        description,
        no_cancel_connection(),
    ))
}

struct DamengDriver {
    runtime: tokio::runtime::Runtime,
    connection: Connection,
}

fn cell(value: Value) -> Cell {
    match value {
        Value::Bytes(bytes) => Cell::Binary(bytes.to_vec()),
        Value::String(text) => Cell::Text(text),
        value => value.to_text().map_or(Cell::Null, Cell::Text),
    }
}

fn result_set(result: dm_rust::ResultSet) -> ResultSet {
    match result {
        dm_rust::ResultSet::Query(result) => query_result(result, ROW_LIMIT),
        dm_rust::ResultSet::Update(update) if !update.print_msg.is_empty() => {
            let mut result = ResultSet {
                columns: vec!["服务器输出".into()],
                ..Default::default()
            };
            for line in update.print_msg.lines() {
                result.push(vec![Cell::Text(line.into())]);
            }
            result.affected_rows = update.rows_affected.try_into().ok();
            result
        }
        dm_rust::ResultSet::Update(update) => ResultSet {
            affected_rows: update.rows_affected.try_into().ok(),
            ..Default::default()
        },
    }
}

fn single_statement(sql: &str) -> Result<&str> {
    let sql = sql.trim().strip_suffix(';').unwrap_or(sql.trim()).trim();
    anyhow::ensure!(!sql.is_empty(), "请选择单条 SQL 语句");
    let mut bytes = sql.as_bytes().iter().copied().peekable();
    while let Some(ch) = bytes.next() {
        match ch {
            b'\'' | b'"' => loop {
                let next = bytes.next().context("SQL 引号不完整")?;
                if next == ch && bytes.next_if_eq(&ch).is_none() {
                    break;
                }
            },
            b'-' if bytes.next_if_eq(&b'-').is_some() => {
                for next in bytes.by_ref() {
                    if next == b'\n' {
                        break;
                    }
                }
            }
            b'/' if bytes.next_if_eq(&b'*').is_some() => loop {
                let next = bytes.next().context("SQL 注释不完整")?;
                if next == b'*' && bytes.next_if_eq(&b'/').is_some() {
                    break;
                }
            },
            b';' | 0 => anyhow::bail!("请选择单条 SQL 语句"),
            _ => {}
        }
    }
    Ok(sql)
}

fn query_result(result: dm_rust::QueryResult, limit: usize) -> ResultSet {
    ResultSet {
        columns: result.columns.iter().map(|col| col.name.clone()).collect(),
        row_count: result.rows.len() as u64,
        rows: result
            .rows
            .into_iter()
            .take(limit)
            .map(|row| row.values.into_iter().map(cell).collect())
            .collect(),
        ..Default::default()
    }
}

impl DamengDriver {
    fn definition(&mut self, kind: &str, owner: &str, name: &str) -> Result<BrowseReply> {
        Ok(BrowseReply::Definition(self.object_ddl(kind, owner, name)?))
    }
    fn object_ddl(&mut self, kind: &str, owner: &str, name: &str) -> Result<String> {
        self.names(
            "SELECT DBMS_METADATA.GET_DDL(?, ?, ?) FROM DUAL",
            &[
                Value::String(kind.into()),
                Value::String(name.into()),
                Value::String(owner.into()),
            ],
        )?
        .pop()
        .context("未找到对象定义")
    }

    fn names(&mut self, sql: &str, params: &[Value]) -> Result<Vec<String>> {
        self.catalog_query(sql, params)?
            .rows
            .into_iter()
            .map(|row| match row.into_iter().next() {
                Some(Cell::Text(name)) => Ok(name),
                _ => anyhow::bail!("达梦目录返回了无效的名称"),
            })
            .collect()
    }

    fn ddl(&mut self, sql: &str) -> Result<BrowseReply> {
        let reply = self.execute(sql, &AtomicBool::new(false));
        if let Some(error) = reply.error {
            if reply.disconnected {
                anyhow::bail!("连接中断，操作结果未确认，请刷新核对：{error}");
            }
            anyhow::bail!("{error}");
        }
        Ok(BrowseReply::TableChanged)
    }

    fn catalog_query(&mut self, sql: &str, params: &[Value]) -> Result<ResultSet> {
        self.runtime.block_on(async {
            let result = tokio::time::timeout(QUERY_TIMEOUT, self.connection.query(sql, params))
                .await
                .context("达梦目录查询超时")??;
            Ok(query_result(result, usize::MAX))
        })
    }
}

impl DatabaseDriver for DamengDriver {
    fn commit_open_table_transaction(
        &mut self,
        table: &super::catalog::TableRef,
        columns: &[String],
        changes: &[super::catalog::edit::RowChange],
    ) -> super::catalog::edit::CommitOutcome {
        self.save_rows(table, columns, changes)
    }
    fn explain(&mut self, command: &str, cancel: &AtomicBool) -> Execution {
        let sql = match single_statement(command) {
            Ok(sql) => sql,
            Err(error) => return super::nosql::syntax_error(error),
        };
        let result = self.runtime.block_on(interruptible(cancel, async {
            let plan = self.connection.explain(sql).await?;
            let mut grid = ResultSet {
                columns: vec!["执行计划".into()],
                ..Default::default()
            };
            for line in plan.lines() {
                grid.push(vec![Cell::Text(line.to_owned())]);
            }
            Ok(grid)
        }));
        let mut reply = super::nosql::execution(result, cancel);
        reply.disconnected |= self.connection.is_broken();
        reply
    }

    fn execute(&mut self, command: &str, cancel: &AtomicBool) -> Execution {
        let result = self.runtime.block_on(interruptible(cancel, async {
            let control = command.trim().trim_end_matches(';').trim();
            if control.eq_ignore_ascii_case("BEGIN")
                || control.eq_ignore_ascii_case("BEGIN TRANSACTION")
            {
                self.connection.begin().await?;
                return Ok(dm_rust::MultiResult::default());
            }
            if control.eq_ignore_ascii_case("COMMIT") || control.eq_ignore_ascii_case("ROLLBACK") {
                if control.eq_ignore_ascii_case("COMMIT") {
                    self.connection.commit().await?;
                } else {
                    self.connection.rollback().await?;
                }
                return Ok(dm_rust::MultiResult::default());
            }
            Ok(self.connection.query_multi(command, &[]).await?)
        }));
        match result {
            Ok(reply) => Execution {
                results: reply.results.into_iter().map(result_set).collect(),
                ..Default::default()
            },
            Err(error) => {
                let cancelled = cancel.load(Ordering::Relaxed);
                let disconnected = cancelled
                    || self.connection.is_broken()
                    || !matches!(
                        error.downcast_ref::<dm_rust::Error>(),
                        Some(dm_rust::Error::Server { .. } | dm_rust::Error::Batch(_))
                    );
                Execution {
                    error: Some(format!("{error:#}")),
                    cancelled,
                    disconnected,
                    ..Default::default()
                }
            }
        }
    }

    fn browse(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        match request {
            BrowseRequest::Databases => {
                let schemas = CatalogNamespace::from_rows(self.catalog_query(
                    "SELECT s.NAME, CASE
                     WHEN s.NAME IN ('SYS','SYSDBA','SYSSSO','SYSAUDITOR') THEN 1
                     WHEN s.NAME='SYSDBO' AND EXISTS (SELECT 1 FROM SYS.SYSOBJECTS u
                       WHERE u.ID=s.PID AND u.TYPE$='UR' AND u.NAME='SYSDBO') THEN 1
                     WHEN s.NAME IN ('CTISYS','SYSJOB','SYSREP','SYSCPT','DBG_PKG','INFORMATION_SCHEMA','INFO_SCHEM')
                       AND EXISTS (SELECT 1 FROM SYS.SYSOBJECTS o WHERE o.SCHID=s.ID AND
                         (o.SUBTYPE$='STAB' OR (o.SUBTYPE$='VIEW' AND BITAND(o.INFO1,16)<>0)
                          OR (o.SUBTYPE$ IN ('PKG','PROC') AND BITAND(o.INFO1,4)<>0)
                          OR (s.NAME='CTISYS' AND o.NAME='SYSCONTEXTINDEXES')
                          OR (s.NAME='SYSJOB' AND o.NAME='SYSJOBS'))) THEN 1
                     ELSE 0 END FROM SYS.SYSOBJECTS s WHERE s.TYPE$='SCH' ORDER BY s.NAME",
                    &[],
                )?)?;
                let current = self.names("SELECT SYS_CONTEXT('USERENV','CURRENT_SCHEMA') FROM DUAL", &[])?
                    .pop().context("达梦没有返回当前模式")?;
                Ok(BrowseReply::DamengSchemas { current, schemas })
            }
            BrowseRequest::ChatSchema { database } => {
                let data = self.catalog_query(
                    "SELECT c.OWNER, c.TABLE_NAME, t.COMMENT$, c.COLUMN_NAME, c.DATA_TYPE, f.COMMENT$
                     FROM SYS.ALL_TAB_COLUMNS c JOIN SYS.ALL_TABLES a ON a.OWNER=c.OWNER AND a.TABLE_NAME=c.TABLE_NAME
                     LEFT JOIN SYS.SYSTABLECOMMENTS t ON t.SCHNAME=c.OWNER AND t.TVNAME=c.TABLE_NAME
                     LEFT JOIN SYS.SYSCOLUMNCOMMENTS f ON f.SCHNAME=c.OWNER AND f.TVNAME=c.TABLE_NAME AND f.COLNAME=c.COLUMN_NAME
                     WHERE c.OWNER=? ORDER BY c.TABLE_NAME,c.COLUMN_ID", &[Value::String(database.clone())])?;
                Ok(BrowseReply::ChatSchema(ChatSchema::from_rows(DriverKind::Dameng, data)?))
            }
            BrowseRequest::ColumnNames { table } => Ok(BrowseReply::Names(self.names(
                "SELECT COLUMN_NAME FROM SYS.ALL_TAB_COLUMNS WHERE OWNER=? AND TABLE_NAME=? ORDER BY COLUMN_ID",
                &[Value::String(table.database.clone()), Value::String(table.name.clone())])?)),
            BrowseRequest::PgObjects { database, kind, .. } => {
                let sql = match kind {
                    PgObjectKind::MaterializedView => "SELECT m.MVIEW_NAME,o.OWNER,t.COMMENT$ FROM SYS.USER_MVIEWS m JOIN SYS.SYSOBJECTS s ON
                 s.ID=m.SCHID JOIN SYS.ALL_OBJECTS o ON o.OWNER=s.NAME AND o.OBJECT_NAME=m.MVIEW_NAME AND
                 o.OBJECT_TYPE IN ('VIEW','MATERIALIZED VIEW') LEFT JOIN SYS.SYSTABLECOMMENTS t ON
                 t.SCHNAME=o.OWNER AND t.TVNAME=m.MVIEW_NAME WHERE o.OWNER=? ORDER BY m.MVIEW_NAME",
                    PgObjectKind::Function => "SELECT o.OBJECT_NAME,o.OWNER,a.DATA_TYPE,o.STATUS FROM SYS.ALL_OBJECTS o LEFT JOIN
                 SYS.ALL_ARGUMENTS a ON a.OBJECT_ID=o.OBJECT_ID AND a.POSITION=0 AND a.DATA_LEVEL=0 WHERE
                 o.OWNER=? AND o.OBJECT_TYPE='FUNCTION' ORDER BY o.OBJECT_NAME",
                    PgObjectKind::View => "SELECT v.VIEW_NAME,v.OWNER,t.COMMENT$ FROM SYS.ALL_VIEWS v LEFT JOIN SYS.SYSTABLECOMMENTS t ON
                 t.SCHNAME=v.OWNER AND t.TVNAME=v.VIEW_NAME WHERE v.OWNER=? AND NOT EXISTS (SELECT 1 FROM
                 SYS.USER_MVIEWS m JOIN SYS.SYSOBJECTS s ON s.ID=m.SCHID WHERE s.NAME=v.OWNER AND
                 m.MVIEW_NAME=v.VIEW_NAME) ORDER BY v.VIEW_NAME",
                };
                let data = self.catalog_query(sql, &[Value::String(database.clone())])?;
                Ok(BrowseReply::Tables(CatalogEntry::from_rows(database, None, data)?))
            }
            BrowseRequest::PgViewDefinition { table, materialized } => {
                let kind = if *materialized { "MATERIALIZED_VIEW" } else { "VIEW" };
                self.definition(kind, &table.database, &table.name)
            }
            BrowseRequest::PgFunction { database, signature } => self.definition("FUNCTION", database, signature),
            BrowseRequest::PgRoutineCall { database, signature } => {
                let args = self.names("SELECT ARGUMENT_NAME FROM SYS.ALL_ARGUMENTS WHERE OWNER=? AND OBJECT_NAME=? AND PACKAGE_NAME IS
                 NULL AND POSITION>0 AND DATA_LEVEL=0 ORDER BY POSITION",
                    &[Value::String(database.clone()), Value::String(signature.clone())])?;
                let args = vec!["NULL"; args.len()].join(", ");
                let q = |s| quote_identifier(DriverKind::Dameng, s);
                Ok(BrowseReply::Definition(format!("-- 请填入参数值后运行。\nSELECT {}.{}({args}) FROM DUAL;", q(database), q(signature))))
            }
            BrowseRequest::DropView { table, materialized } => {
                anyhow::ensure!(table.database!="SYS","系统视图只供浏览");
                let kind = if *materialized { "MATERIALIZED VIEW" } else { "VIEW" };
                self.ddl(&format!("DROP {kind} {}", table.qualified_name(DriverKind::Dameng)?))
            }
            BrowseRequest::PgDropFunction { database, signature } => self.ddl(&format!("DROP FUNCTION {}.{}", quote_identifier(DriverKind::Dameng, database), quote_identifier(DriverKind::Dameng, signature))),
            BrowseRequest::CreateSqlView { table, view, replace } => {
                anyhow::ensure!(table.database!="SYS","系统模式只供浏览");
                single_statement(view.definition())?;
                self.ddl(&view.create_sql(DriverKind::Dameng, table, *replace)?)
            }
            BrowseRequest::PreviewSqlView { view, explain, .. } => {
                single_statement(view.definition())?;
                let sql = view.preview_sql(DriverKind::Dameng, false)?;
                self.connection.set_auto_commit(false);
                self.catalog_query("SET TRANSACTION READ ONLY", &[])?;
                let result = if *explain {self.explain(&sql, &AtomicBool::new(false))} else {self.execute(&sql, &AtomicBool::new(false))};
                self.runtime.block_on(async {tokio::time::timeout(QUERY_TIMEOUT, self.connection.rollback()).await})??;
                if let Some(error) = result.error { anyhow::bail!("{error}"); }
                Ok(BrowseReply::ViewPreview(result.results.into_iter().next().context("未收到预览结果")?))
            }
            BrowseRequest::Tables {
                database,
                schema: None,
            }
            | BrowseRequest::SqlObjects {
                database,
                kind: SqlObjectKind::View,
            } => {
                let sql = if matches!(request, BrowseRequest::Tables { .. }) {
                    "SELECT a.TABLE_NAME,a.OWNER,'TABLE',t.COMMENT$ FROM SYS.ALL_TABLES a LEFT JOIN
                 SYS.SYSTABLECOMMENTS t ON t.SCHNAME=a.OWNER AND t.TVNAME=a.TABLE_NAME WHERE a.OWNER=? AND NOT
                 EXISTS (SELECT 1 FROM SYS.ALL_OBJECTS o WHERE o.OWNER=a.OWNER AND o.OBJECT_NAME=a.TABLE_NAME
                 AND o.OBJECT_TYPE='MATERIALIZED VIEW') ORDER BY a.TABLE_NAME"
                } else {
                    "SELECT VIEW_NAME FROM SYS.ALL_VIEWS WHERE OWNER = ? ORDER BY VIEW_NAME"
                };
                let data = self.catalog_query(sql, &[Value::String(database.clone())])?;
                Ok(BrowseReply::Tables(CatalogEntry::from_rows(
                    database, None, data,
                )?))
            }
            BrowseRequest::PgChange {database:None,change}=>{
                use super::catalog::PgCatalogChange::*;
                let sql=match change{
                    Create{name}=>format!("CREATE SCHEMA {}",edit::quote(name)),
                    Drop{name}=>{
                        let protected=self.names("SELECT USER FROM DUAL UNION SELECT SYS_CONTEXT('USERENV','CURRENT_SCHEMA') FROM DUAL",&[])?;
                        anyhow::ensure!(name!="SYS" && !protected.contains(name),"当前模式及系统模式受保护");
                        format!("DROP SCHEMA {} RESTRICT",edit::quote(name))
                    }
                    Rename{..}=>anyhow::bail!("达梦不支持直接重命名模式")
                };
                self.ddl(&sql)
            }
            BrowseRequest::Design { table } => Ok(BrowseReply::Design(Box::new(self.table_design(table)?))),
            BrowseRequest::ChangeTable { table, change } => self.change_table(table,change),
            BrowseRequest::PgTransfer { table, transfer } => self.transfer(table,transfer),
            BrowseRequest::PgDump { table, path, data } => self.dump(table,path,*data),
            BrowseRequest::PgFind { table, page, find, .. } => self.filtered(table,*page,find),
            BrowseRequest::Commit { table, columns, changes } => Ok(BrowseReply::Commit(self.save_rows(table,columns,changes))),
            BrowseRequest::Data { table, page } => {
                let editing = self.editing(table)?;
                data_page(self,DriverKind::Dameng,table,*page,editing)
            }
            BrowseRequest::PgRelation { table, page } => data_page(
                self,
                DriverKind::Dameng,
                table,
                *page,
                EditMetadata {
                    read_only_reason: Some("达梦数据浏览为只读".into()),
                    ..Default::default()
                },
            ),
            BrowseRequest::Structure { table } => {
                let params = [
                    Value::String(table.database.clone()),
                    Value::String(table.name.clone()),
                ];
                let columns = self.catalog_query(
                    r#"SELECT COLUMN_NAME AS "列名", DATA_TYPE AS "类型", DATA_LENGTH AS "字节长度", NULLABLE AS "可为空" FROM SYS.ALL_TAB_COLUMNS WHERE OWNER = ? AND TABLE_NAME = ? ORDER BY COLUMN_ID"#,
                    &params)?;
                let indexes = self.catalog_query(
                    r#"SELECT INDEX_NAME AS "索引", COLUMN_NAME AS "列名", COLUMN_POSITION AS "位置" FROM SYS.ALL_IND_COLUMNS WHERE TABLE_OWNER = ? AND TABLE_NAME = ? ORDER BY INDEX_NAME, COLUMN_POSITION"#,
                    &params)?;
                Ok(BrowseReply::Structure { columns, indexes })
            }
            _ => anyhow::bail!("达梦不支持该目录操作"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::single_statement;
    #[test]
    fn explain_and_preview_accept_literal_semicolons_and_reject_extra_statements() {
        assert_eq!(
            single_statement("SELECT 'a;''b' FROM DUAL;").unwrap(),
            "SELECT 'a;''b' FROM DUAL"
        );
        assert!(single_statement("SELECT 1 /* ; */ FROM DUAL").is_ok());
        assert!(single_statement("SELECT 1 FROM DUAL; DELETE FROM t").is_err());
        assert!(single_statement("SELECT 'unfinished").is_err());
    }
}
