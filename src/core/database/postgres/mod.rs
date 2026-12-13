mod browse;
mod design;
mod edit;
mod table_change;
mod transfer;
use crate::database::catalog::{BrowseReply, BrowseRequest};
use crate::database::{
    CancelAction, Cell, ConnectionType, DatabaseDriver, Execution, QUERY_TIMEOUT, QueryPreview,
    ROW_LIMIT, ResultSet, ServerConfig,
};
use anyhow::{Context, Result};
use futures::StreamExt;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(super) fn connect(
    server: &ServerConfig,
    password: &str,
    connection_type: ConnectionType,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    let product = connection_type.name();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut config = tokio_postgres::Config::new();
    config
        .host(server.host.trim())
        .port(server.port)
        .user(&server.user)
        .password(password)
        .connect_timeout(Duration::from_secs(8))
        .ssl_mode(if server.tls {
            tokio_postgres::config::SslMode::Require
        } else {
            tokio_postgres::config::SslMode::Disable
        });
    if !server.database.is_empty() {
        config.dbname(&server.database);
    }
    let tls = postgres_native_tls::MakeTlsConnector::new(native_tls::TlsConnector::new()?);
    let (client, connection) = runtime
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(10), config.connect(tls.clone())).await
        })
        .with_context(|| format!("{product} 连接超时"))?
        .with_context(|| format!("{product} 连接失败"))?;
    let connection_error = Arc::new(Mutex::new(None));
    let error = connection_error.clone();
    runtime.spawn(async move {
        if let Err(cause) = connection.await {
            *error.lock().expect("database error lock poisoned") = Some(format!("{cause}"));
        }
    });
    let version = runtime
        .block_on(async {
            tokio::time::timeout(QUERY_TIMEOUT, client.simple_query("SHOW server_version")).await
        })
        .with_context(|| format!("读取 {product} 版本超时"))??;
    let description = version
        .iter()
        .find_map(|message| match message {
            tokio_postgres::SimpleQueryMessage::Row(row) => row.get(0),
            _ => None,
        })
        .unwrap_or("")
        .to_string();
    let token = client.cancel_token();
    let cancel: CancelAction = Arc::new(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(10), token.cancel_query(tls.clone())).await
            })
            .with_context(|| format!("取消 {product} 查询超时"))?
            .with_context(|| format!("取消 {product} 查询失败"))
    });
    Ok((
        Box::new(PostgresDriver {
            connection_type,
            runtime,
            client,
            connection_error,
        }),
        format!("{product} {description}"),
        cancel,
    ))
}

struct PostgresDriver {
    connection_type: ConnectionType,
    runtime: tokio::runtime::Runtime,
    client: tokio_postgres::Client,
    connection_error: Arc<Mutex<Option<String>>>,
}
impl DatabaseDriver for PostgresDriver {
    fn read_transfer(&mut self, sql: &mut super::data_transfer::TableSql<'_>) -> Result<()> {
        self.stage_table(sql)
    }
    fn browse(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        self.browse_request(request)
    }
    fn commit_open_table_transaction(
        &mut self,
        table: &crate::database::catalog::TableRef,
        columns: &[String],
        changes: &[crate::database::catalog::edit::RowChange],
    ) -> crate::database::catalog::edit::CommitOutcome {
        self.commit_edits(table, columns, changes, true)
    }

    fn execute(&mut self, command: &str, _: &AtomicBool) -> Execution {
        self.execute_command(command, false, &mut QueryPreview::default())
    }

    fn execute_with_preview(
        &mut self,
        command: &str,
        _: &AtomicBool,
        preview: &mut QueryPreview,
    ) -> Execution {
        self.execute_command(command, false, preview)
    }

    fn explain(&mut self, command: &str, _: &AtomicBool) -> Execution {
        self.execute_command(command, true, &mut QueryPreview::default())
    }
}

impl PostgresDriver {
    fn execute_command(
        &self,
        command: &str,
        explain: bool,
        preview: &mut QueryPreview,
    ) -> Execution {
        let mut execution = Execution::default();
        let result = self.runtime.block_on(async {
            tokio::time::timeout(QUERY_TIMEOUT, async {
                if explain {
                    // The extended query protocol accepts only one statement.
                    let sql = format!("EXPLAIN (ANALYZE FALSE, FORMAT JSON)\n{command}");
                    let stream = self.client.query_typed_raw::<&str, _>(&sql, []).await?;
                    futures::pin_mut!(stream);
                    let mut plan = ResultSet {
                        columns: vec!["QUERY PLAN".into()],
                        ..Default::default()
                    };
                    while let Some(row) = stream.next().await {
                        let row = row?;
                        if plan.rows.len() < ROW_LIMIT {
                            let PlanJson(json) = row.try_get(0)?;
                            plan.push(vec![Cell::Text(json)]);
                        } else {
                            plan.row_count += 1;
                        }
                    }
                    execution.results.push(plan);
                    return Ok(());
                }
                let stream = self.client.simple_query_raw(command).await?;
                futures::pin_mut!(stream);
                let mut data = ResultSet::default();
                while let Some(message) = stream.next().await {
                    match message? {
                        tokio_postgres::SimpleQueryMessage::RowDescription(columns) => {
                            data = ResultSet {
                                columns: columns
                                    .iter()
                                    .map(|column| column.name().into())
                                    .collect(),
                                ..Default::default()
                            };
                        }
                        tokio_postgres::SimpleQueryMessage::Row(row) => {
                            if data.rows.len() < ROW_LIMIT {
                                data.push(
                                    (0..row.len())
                                        .map(|i| {
                                            row.get(i)
                                                .map(|value| Cell::Text(value.into()))
                                                .unwrap_or(Cell::Null)
                                        })
                                        .collect(),
                                );
                                preview.observe(&data);
                            } else {
                                data.row_count += 1;
                            }
                        }
                        tokio_postgres::SimpleQueryMessage::CommandComplete(count) => {
                            if data.columns.is_empty() {
                                data.affected_rows = Some(count);
                            }
                            execution.results.push(std::mem::take(&mut data));
                        }
                        _ => {}
                    }
                }
                Ok::<_, tokio_postgres::Error>(())
            })
            .await
        });
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                let message = if let Some(error) = error.as_db_error() {
                    format!(
                        "{}（SQLSTATE {}）{}",
                        error.message(),
                        error.code().code(),
                        error
                            .detail()
                            .map(|detail| format!("\n{detail}"))
                            .unwrap_or_default()
                    )
                } else {
                    let cause = self
                        .connection_error
                        .lock()
                        .expect("database error lock poisoned")
                        .clone();
                    format!(
                        "{error}{}",
                        cause.map(|cause| format!("：{cause}")).unwrap_or_default()
                    )
                };
                execution.error = Some(message);
                execution.disconnected = error.as_db_error().is_none() || self.client.is_closed();
            }
            Err(_) => {
                // Discard this session: a timed-out command can still be running
                // on the server, so it must never receive a subsequent query.
                execution.error =
                    Some("查询超过 30 秒，已关闭连接；请检查事务状态后重新连接".into());
                execution.disconnected = true;
            }
        }
        execution
    }
}

struct PlanJson(String);

impl<'a> tokio_postgres::types::FromSql<'a> for PlanJson {
    fn from_sql(
        _: &tokio_postgres::types::Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Self(std::str::from_utf8(raw)?.to_owned()))
    }

    fn accepts(kind: &tokio_postgres::types::Type) -> bool {
        *kind == tokio_postgres::types::Type::JSON
    }
}
