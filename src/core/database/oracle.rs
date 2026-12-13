use super::{
    CancelAction, Cell, DatabaseDriver, DriverKind, Execution, QUERY_TIMEOUT, QueryPreview,
    ROW_LIMIT, ResultSet, ServerConfig,
    catalog::{BrowseReply, BrowseRequest, RoutineAction, TableRef},
    server_catalog,
};
use ::oracle::{
    ConnStatus, Connection,
    sql_type::{OracleType, ToSql},
};
use anyhow::{Context, Result};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
mod design;
mod script;
mod table;
mod transfer;

fn descriptor(config: &ServerConfig) -> String {
    let protocol = if config.tls { "TCPS" } else { "TCP" };
    let security = if config.tls {
        "(SECURITY=(SSL_SERVER_DN_MATCH=YES))"
    } else {
        ""
    };
    format!(
        "(DESCRIPTION=(CONNECT_TIMEOUT=10)(TRANSPORT_CONNECT_TIMEOUT=10)(RETRY_COUNT=0)(ADDRESS=(PROTOCOL={protocol})(HOST={})(PORT={}))(CONNECT_DATA=(SERVICE_NAME={})){})",
        config.host, config.port, config.database, security
    )
}

pub(super) fn connect(
    config: &ServerConfig,
    password: &str,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    let connection = Connection::connect(&config.user, password, descriptor(config)).map_err(|error| {
        if error.dpi_code() == Some(1047) {
            anyhow::Error::new(error).context("找不到 Oracle 客户端库。请安装与 DevKit 位数一致的 Oracle Instant Client Basic，将其目录加入系统库搜索路径，再重启 DevKit")
        } else {
            anyhow::Error::new(error).context("Oracle 登录失败")
        }
    })?;
    connection
        .set_call_timeout(Some(QUERY_TIMEOUT))
        .context("设置 Oracle 调用超时失败（需要 Oracle Client 18.1 或以上）")?;
    let major = connection.server_version()?.0.major();
    let connection = Arc::new(connection);
    let interrupt = Arc::downgrade(&connection);
    Ok((
        Box::new(Oracle {
            connection,
            major,
            service: config.database.clone(),
        }),
        "Oracle".into(),
        Arc::new(move || {
            Ok(interrupt
                .upgrade()
                .context("Oracle 连接已关闭")?
                .break_execution()?)
        }),
    ))
}

struct Oracle {
    connection: Arc<Connection>,
    major: i32,
    service: String,
}

fn collect(
    rows: ::oracle::ResultSet<'_, ::oracle::Row>,
    limit: usize,
    preview: &mut QueryPreview,
    cancel: &AtomicBool,
) -> Result<ResultSet> {
    let mut data = ResultSet {
        columns: rows
            .column_info()
            .iter()
            .map(|c| c.name().to_owned())
            .collect(),
        ..Default::default()
    };
    for row in rows {
        anyhow::ensure!(!cancel.load(Ordering::Relaxed), "查询已取消");
        let row = row?;
        data.row_count += 1;
        if data.rows.len() < limit {
            data.rows.push(cells(&row)?);
            preview.observe(&data);
        }
    }
    Ok(data)
}

fn cells(row: &::oracle::Row) -> ::oracle::Result<Vec<Cell>> {
    row.sql_values()
        .iter()
        .map(|v| {
            Ok(if v.is_null()? {
                Cell::Null
            } else if matches!(
                v.oracle_type()?,
                OracleType::Raw(_) | OracleType::LongRaw | OracleType::BLOB
            ) {
                Cell::Binary(v.get()?)
            } else {
                Cell::Text(v.get()?)
            })
        })
        .collect()
}

impl Oracle {
    fn query(&self, sql: &str, params: &[&str]) -> Result<ResultSet> {
        let binds: Vec<&dyn ToSql> = params.iter().map(|p| p as &dyn ToSql).collect();
        collect(
            self.connection.query(sql, &binds)?,
            usize::MAX,
            &mut QueryPreview::default(),
            &AtomicBool::new(false),
        )
    }

    fn definition(&self, object_type: &str, table: &TableRef) -> Result<BrowseReply> {
        let schema = table.schema.as_deref().context("请选择模式")?;
        let ddl: String = self
            .connection
            .query_row_as(
                "SELECT SYS.DBMS_METADATA.GET_DDL(:1,:2,:3) FROM DUAL",
                &[&object_type, &table.name, &schema],
            )
            .context("无法读取对象定义，请检查对象名称和元数据访问权限")?;
        Ok(BrowseReply::Definition(if object_type == "FUNCTION" {
            format!("{}\n/", ddl.trim_end())
        } else {
            ddl
        }))
    }

    fn plan(&self, command: &str, cancel: &AtomicBool) -> Result<ResultSet> {
        let sql = command.trim().trim_end_matches(';').trim_end();
        let tag = format!("DK{}", &uuid::Uuid::new_v4().simple().to_string()[..24]);
        self.connection.execute(
            &format!("EXPLAIN PLAN SET STATEMENT_ID = '{tag}' FOR {sql}"),
            &[],
        )?;
        let result = (|| -> Result<_> {
            collect(self.connection.query(
                "SELECT PLAN_TABLE_OUTPUT FROM TABLE(SYS.DBMS_XPLAN.DISPLAY('PLAN_TABLE',:1,'TYPICAL'))",
                &[&tag])?, ROW_LIMIT, &mut QueryPreview::default(), cancel)
        })();
        self.connection
            .execute("DELETE FROM PLAN_TABLE WHERE STATEMENT_ID=:1", &[&tag])
            .context("清理本次执行计划失败")?;
        result
    }

    fn ddl_script(&self, ty: &str, object: &str, owner: &str) -> Result<String> {
        let mut stmt=self.connection.statement("DECLARE h NUMBER; d NUMBER;
            BEGIN h:=SYS.DBMS_METADATA.OPEN(:ty);
              SYS.DBMS_METADATA.SET_FILTER(h,'SCHEMA',:owner);
              SYS.DBMS_METADATA.SET_FILTER(h,'NAME',:name);
              d:=SYS.DBMS_METADATA.ADD_TRANSFORM(h,'DDL');
              SYS.DBMS_METADATA.SET_TRANSFORM_PARAM(d,'SQLTERMINATOR',TRUE);
              :ddl:=SYS.DBMS_METADATA.FETCH_CLOB(h); SYS.DBMS_METADATA.CLOSE(h);
            EXCEPTION WHEN OTHERS THEN IF h IS NOT NULL THEN SYS.DBMS_METADATA.CLOSE(h); END IF; RAISE;
            END;").build()?;
        stmt.execute_named(&[
            ("ty", &ty),
            ("owner", &owner),
            ("name", &object),
            ("ddl", &OracleType::CLOB),
        ])?;
        Ok(stmt.bind_value("ddl")?)
    }

    fn function_call(&self, table: &TableRef) -> Result<BrowseReply> {
        let owner = table.schema.as_deref().context("请选择模式")?;
        let name = table.qualified_name(DriverKind::Oracle)?;
        let args=self.query("SELECT POSITION,IN_OUT,DATA_TYPE,TYPE_OWNER,TYPE_NAME,TYPE_SUBNAME
            FROM ALL_ARGUMENTS WHERE OWNER=:1 AND OBJECT_NAME=:2 AND PACKAGE_NAME IS NULL AND DATA_LEVEL=0 ORDER BY POSITION",
            &[owner,&table.name])?;
        let (result, params) = args.rows.split_first().context("缺少函数签名或无权访问")?;
        anyhow::ensure!(result[0].text() == "0", "缺少函数返回类型");
        let needs_block = params.iter().any(|r| r[1].text() != "IN")
            || args.rows.iter().any(|r| {
                r[2].text().starts_with("PL/SQL")
                    || matches!(r[2].text().as_str(), "BOOLEAN" | "REF CURSOR" | "RECORD")
            });
        let sql = if needs_block {
            let variable_type = |row: &[Cell]| -> Result<String> {
                if row[4] != Cell::Null {
                    return Ok(row[3..=5]
                        .iter()
                        .filter(|c| **c != Cell::Null)
                        .map(|c| table::quote(&c.text()))
                        .collect::<Vec<_>>()
                        .join("."));
                }
                let ty = row[2].text();
                Ok(match ty.trim_start_matches("PL/SQL ") {
                    "VARCHAR2" | "VARCHAR" | "CHAR" | "LONG" => "VARCHAR2(32767)".into(),
                    "NVARCHAR2" | "NCHAR" => "NVARCHAR2(16383)".into(),
                    "RAW" | "LONG RAW" => "RAW(32767)".into(),
                    "REF CURSOR" => "SYS_REFCURSOR".into(),
                    t => t.to_owned(),
                })
            };
            let mut declarations = format!("  v_result {};\n", variable_type(result)?);
            let mut arguments = Vec::new();
            for row in params {
                if row[1].text() == "IN" {
                    arguments.push("NULL".into());
                } else {
                    let var = format!("v_arg_{}", row[0].text());
                    declarations.push_str(&format!("  {var} {};\n", variable_type(row)?));
                    arguments.push(var);
                }
            }
            format!(
                "DECLARE\n{declarations}BEGIN\n  v_result := {name}({});\nEND;\n/",
                arguments.join(", ")
            )
        } else {
            format!(
                "SELECT {name}({}) FROM DUAL;",
                vec!["NULL"; params.len()].join(", ")
            )
        };
        Ok(BrowseReply::Definition(format!(
            "-- 请填入参数值后运行。\n{sql}"
        )))
    }

    fn run(
        &self,
        command: &str,
        cancel: &AtomicBool,
        preview: &mut QueryPreview,
    ) -> Result<ResultSet> {
        let mut statement = self.connection.statement(command).build()?;
        if statement.is_query() {
            collect(statement.query(&[])?, ROW_LIMIT, preview, cancel)
        } else {
            statement.execute(&[])?;
            if let Some(warning) = self.connection.last_warning()
                && warning.oci_code() == Some(24344)
            {
                return Err(anyhow::Error::new(warning)
                    .context("对象已创建，但编译失败，请检查 ALL_ERRORS"));
            }
            Ok(ResultSet {
                affected_rows: Some(statement.row_count()?),
                ..Default::default()
            })
        }
    }
}

impl DatabaseDriver for Oracle {
    fn read_transfer(&mut self, sql: &mut super::data_transfer::TableSql<'_>) -> Result<()> {
        self.transfer_table(sql)
    }
    fn commit_open_table_transaction(
        &mut self,
        table: &TableRef,
        columns: &[String],
        changes: &[crate::database::catalog::edit::RowChange],
    ) -> crate::database::catalog::edit::CommitOutcome {
        self.save_rows(table, columns, changes)
    }
    fn explain(&mut self, command: &str, cancel: &AtomicBool) -> Execution {
        match self.plan(command, cancel) {
            Ok(plan) => Execution {
                results: vec![plan],
                ..Default::default()
            },
            Err(error) => Execution {
                error: Some(format!("{error:#}")),
                cancelled: cancel.load(Ordering::Relaxed),
                disconnected: !matches!(self.connection.status(), Ok(ConnStatus::Normal)),
                ..Default::default()
            },
        }
    }
    fn execute(&mut self, command: &str, cancel: &AtomicBool) -> Execution {
        self.execute_with_preview(command, cancel, &mut QueryPreview::default())
    }

    fn execute_with_preview(
        &mut self,
        command: &str,
        cancel: &AtomicBool,
        preview: &mut QueryPreview,
    ) -> Execution {
        let mut execution = Execution::default();
        let result = (|| -> Result<()> {
            let statements = script::statements(command)?;
            for (i, statement) in statements.into_iter().enumerate() {
                anyhow::ensure!(!cancel.load(Ordering::Relaxed), "查询已取消");
                execution.results.push(
                    self.run(statement, cancel, preview)
                        .with_context(|| format!("第 {} 条语句失败", i + 1))?,
                );
            }
            Ok(())
        })();
        if let Err(error) = result {
            execution.error = Some(format!("{error:#}"));
            execution.cancelled = cancel.load(Ordering::Relaxed);
            execution.disconnected = !matches!(self.connection.status(), Ok(ConnStatus::Normal));
        }
        execution
    }

    fn browse(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        match request {
            BrowseRequest::Design { table } => {
                Ok(BrowseReply::Design(Box::new(self.table_design(table)?)))
            }
            BrowseRequest::ChangeTable { table, change } => self.change_table(table, change),
            BrowseRequest::PgTransfer { table, transfer } => self.transfer(table, transfer),
            BrowseRequest::PgDump { table, path, data } => self.dump(table, path, *data),
            BrowseRequest::Data { table, page } | BrowseRequest::PgRelation { table, page } => {
                self.page(table, *page, &Default::default())
            }
            BrowseRequest::PgFind {
                table, page, find, ..
            } => self.page(table, *page, find),
            BrowseRequest::Commit {
                table,
                columns,
                changes,
            } => Ok(BrowseReply::Commit(self.save_rows(table, columns, changes))),
            BrowseRequest::OracleRoutine { table, action } => match action {
                RoutineAction::Definition => self.definition("FUNCTION", table),
                RoutineAction::Call => self.function_call(table),
                RoutineAction::Drop => {
                    let name = table.qualified_name(DriverKind::Oracle)?;
                    self.connection
                        .execute(&format!("DROP FUNCTION {name}"), &[])?;
                    Ok(BrowseReply::TableChanged)
                }
            },
            BrowseRequest::PgViewDefinition {
                table,
                materialized,
            } => self.definition(
                if *materialized {
                    "MATERIALIZED_VIEW"
                } else {
                    "VIEW"
                },
                table,
            ),
            BrowseRequest::DropView {
                table,
                materialized,
            } => {
                let object_type = if *materialized {
                    "MATERIALIZED VIEW"
                } else {
                    "VIEW"
                };
                let name = table.qualified_name(DriverKind::Oracle)?;
                self.connection
                    .execute(&format!("DROP {object_type} {name}"), &[])?;
                Ok(BrowseReply::TableChanged)
            }
            BrowseRequest::CreateSqlView {
                table,
                view,
                replace,
            } => {
                self.connection
                    .set_current_schema(table.schema.as_deref().context("请选择模式")?)?;
                self.connection
                    .execute(&view.create_sql(DriverKind::Oracle, table, *replace)?, &[])?;
                Ok(BrowseReply::TableChanged)
            }
            BrowseRequest::PreviewSqlView {
                table,
                view,
                explain,
            } => {
                self.connection
                    .set_current_schema(table.schema.as_deref().context("请选择模式")?)?;
                let sql = view.preview_sql(DriverKind::Oracle, *explain)?;
                let data = if *explain {
                    self.plan(&sql, &AtomicBool::new(false))?
                } else {
                    self.connection.execute("SET TRANSACTION READ ONLY", &[])?;
                    self.query(&sql, &[])?
                };
                Ok(BrowseReply::ViewPreview(data))
            }
            _ => {
                server_catalog::browse(DriverKind::Oracle, &self.service, request, |sql, params| {
                    self.query(sql, params)
                })
            }
        }
    }
}
