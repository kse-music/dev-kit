mod browse;
pub mod catalog;
mod design;
mod edit;
mod table_change;
mod transfer;
use crate::database::catalog::{BrowseReply, BrowseRequest};
use crate::database::{
    CancelAction, Cell, DatabaseDriver, Execution, QUERY_TIMEOUT, ROW_LIMIT, ResultSet,
    ServerConfig,
};
use ::mysql::prelude::Queryable;
use anyhow::{Context, Result};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

pub(super) fn connect(
    server: &ServerConfig,
    password: &str,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    let opts = mysql::Opts::from(
        mysql::OptsBuilder::default()
            .ip_or_hostname(Some(server.host.trim()))
            .tcp_port(server.port)
            .user(Some(server.user.clone()))
            .pass(Some(password.to_string()))
            .db_name((!server.database.is_empty()).then(|| server.database.clone()))
            .prefer_socket(false)
            .tcp_connect_timeout(Some(Duration::from_secs(8)))
            .read_timeout(Some(QUERY_TIMEOUT))
            .write_timeout(Some(QUERY_TIMEOUT))
            .ssl_opts(server.tls.then(mysql::SslOpts::default)),
    );
    let mut connection = mysql::Conn::new(opts.clone()).context("MySQL 连接失败")?;
    let id = connection.connection_id();
    let version: String = connection
        .query_first("SELECT VERSION()")?
        .context("缺少 MySQL 服务器版本")?;
    let vendor = if version.to_ascii_lowercase().contains("mariadb") {
        "MariaDB"
    } else {
        "MySQL"
    };
    let cancel: CancelAction = Arc::new(move || {
        let mut control = mysql::Conn::new(opts.clone()).context("无法创建查询取消连接")?;
        control
            .query_drop(format!("KILL QUERY {id}"))
            .context("取消 MySQL 查询失败")
    });
    Ok((
        Box::new(MysqlDriver(connection)),
        format!("{vendor} {version}"),
        cancel,
    ))
}

struct MysqlDriver(mysql::Conn);
impl DatabaseDriver for MysqlDriver {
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
        let mut execution = Execution::default();
        let result: Result<()> = (|| {
            let mut query = self.0.query_iter(command)?;
            while let Some(mut result) = query.iter() {
                let columns = result.columns().as_ref().to_vec();
                let mut data = ResultSet {
                    columns: columns
                        .iter()
                        .map(|column| column.name_str().into_owned())
                        .collect(),
                    affected_rows: columns.is_empty().then(|| result.affected_rows()),
                    last_insert_id: result.last_insert_id(),
                    ..Default::default()
                };
                for row in &mut result {
                    let row = row?;
                    if data.rows.len() < ROW_LIMIT {
                        data.push(
                            row.unwrap()
                                .into_iter()
                                .zip(&columns)
                                .map(|(value, column)| mysql_cell(value, column))
                                .collect(),
                        );
                    } else {
                        data.row_count += 1;
                    }
                }
                execution.results.push(data);
            }
            Ok(())
        })();
        if let Err(error) = result {
            execution.disconnected = error
                .downcast_ref::<mysql::Error>()
                .is_some_and(|error| error.is_connectivity_error());
            execution.error = Some(format!("{error:#}"));
        }
        execution
    }
}
fn mysql_cell(value: mysql::Value, column: &mysql::Column) -> Cell {
    use mysql::{Value, consts::ColumnType};
    match value {
        Value::NULL => Cell::Null,
        Value::Bytes(value) => {
            let binary = column.character_set() == 63
                && matches!(
                    column.column_type(),
                    ColumnType::MYSQL_TYPE_BLOB
                        | ColumnType::MYSQL_TYPE_TINY_BLOB
                        | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
                        | ColumnType::MYSQL_TYPE_LONG_BLOB
                        | ColumnType::MYSQL_TYPE_VAR_STRING
                        | ColumnType::MYSQL_TYPE_STRING
                        | ColumnType::MYSQL_TYPE_VARCHAR
                        | ColumnType::MYSQL_TYPE_BIT
                        | ColumnType::MYSQL_TYPE_GEOMETRY
                );
            if binary {
                Cell::Binary(value)
            } else {
                match String::from_utf8(value) {
                    Ok(value) => Cell::Text(value),
                    Err(error) => Cell::Binary(error.into_bytes()),
                }
            }
        }
        value @ (Value::Date(..) | Value::Time(..)) => {
            Cell::Text(value.as_sql(true).trim_matches('\'').to_string())
        }
        other => Cell::Text(other.as_sql(true)),
    }
}
