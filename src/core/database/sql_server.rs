use super::{
    CancelAction, Cell, DatabaseDriver, DriverKind, Execution, QueryPreview, ROW_LIMIT, ResultSet,
    ServerConfig,
    catalog::{BrowseReply, BrowseRequest},
    nosql, server_catalog,
};
use anyhow::{Context, Result};
use futures::TryStreamExt;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tiberius::{
    AuthMethod, Client, ColumnData, Config, EncryptionLevel, FromSql, QueryItem, QueryStream,
};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};
mod transfer;

pub(super) fn connect(
    config: &ServerConfig,
    password: &str,
    trust_server_certificate: bool,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    let runtime = nosql::runtime()?;
    let mut options = Config::new();
    options.host(&config.host);
    options.port(config.port);
    options.authentication(AuthMethod::sql_server(&config.user, password));
    if !config.database.is_empty() {
        options.database(&config.database);
    }
    options.application_name("DevKit");
    if trust_server_certificate {
        options.trust_cert();
    }
    options.encryption(if config.tls {
        EncryptionLevel::Required
    } else {
        EncryptionLevel::Off
    });
    let client = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let tcp = TcpStream::connect((config.host.as_str(), config.port)).await?;
            tcp.set_nodelay(true)?;
            Client::connect(options, tcp.compat_write())
                .await
                .context("SQL Server 登录失败")
        })
        .await
        .context("SQL Server 连接超时")?
    })?;
    Ok((
        Box::new(SqlServer { runtime, client }),
        "SQL Server".into(),
        nosql::no_cancel_connection(),
    ))
}

struct SqlServer {
    runtime: tokio::runtime::Runtime,
    client: Client<Compat<TcpStream>>,
}

fn text<T: ToString>(value: Option<T>) -> Cell {
    value.map_or(Cell::Null, |v| Cell::Text(v.to_string()))
}

fn decimal(number: tiberius::numeric::Numeric) -> String {
    let scale = number.scale() as usize;
    let value = number.value();
    if scale == 0 {
        return value.to_string();
    }
    let mut digits = format!("{:0width$}", value.unsigned_abs(), width = scale + 1);
    digits.insert(digits.len() - scale, '.');
    if value < 0 {
        digits.insert(0, '-');
    }
    digits
}

fn cell(value: ColumnData<'static>) -> Result<Cell> {
    Ok(match value {
        ColumnData::U8(v) => text(v),
        ColumnData::I16(v) => text(v),
        ColumnData::I32(v) => text(v),
        ColumnData::I64(v) => text(v),
        ColumnData::F32(v) => text(v),
        ColumnData::F64(v) => text(v),
        ColumnData::Bit(v) => text(v),
        ColumnData::Guid(v) => text(v),
        ColumnData::Numeric(v) => v.map_or(Cell::Null, |n| Cell::Text(decimal(n))),
        ColumnData::String(v) => v.map_or(Cell::Null, |v| Cell::Text(v.into_owned())),
        ColumnData::Xml(v) => text(v.as_deref()),
        ColumnData::Binary(v) => v.map_or(Cell::Null, |v| Cell::Binary(v.into_owned())),
        ColumnData::Date(_) => text(chrono::NaiveDate::from_sql(&value)?),
        ColumnData::Time(_) => text(chrono::NaiveTime::from_sql(&value)?),
        ColumnData::DateTime(_) | ColumnData::DateTime2(_) | ColumnData::SmallDateTime(_) => {
            text(chrono::NaiveDateTime::from_sql(&value)?)
        }
        ColumnData::DateTimeOffset(_) => {
            text(chrono::DateTime::<chrono::FixedOffset>::from_sql(&value)?)
        }
    })
}

async fn collect(
    mut stream: QueryStream<'_>,
    limit: usize,
    preview: &mut QueryPreview,
    results: &mut Vec<ResultSet>,
) -> Result<()> {
    while let Some(item) = stream.try_next().await? {
        match item {
            QueryItem::Metadata(meta) => results.push(ResultSet {
                columns: meta.columns().iter().map(|c| c.name().to_owned()).collect(),
                ..Default::default()
            }),
            QueryItem::Row(row) => {
                let result = results.last_mut().context("结果集缺少列信息")?;
                result.row_count += 1;
                if result.rows.len() < limit {
                    result
                        .rows
                        .push(row.into_iter().map(cell).collect::<Result<_>>()?);
                    preview.observe(result);
                }
            }
        }
    }
    Ok(())
}

impl DatabaseDriver for SqlServer {
    fn read_transfer(&mut self, sql: &mut super::data_transfer::TableSql<'_>) -> Result<()> {
        self.transfer_table(sql)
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
        let mut output = Execution::default();
        let result = self.runtime.block_on(nosql::interruptible(cancel, async {
            let stream = self.client.simple_query(command).await?;
            collect(stream, ROW_LIMIT, preview, &mut output.results).await
        }));
        if let Err(error) = result {
            output.cancelled = cancel.load(Ordering::Relaxed);
            output.disconnected = output.cancelled
                || !matches!(
                    error.downcast_ref::<tiberius::error::Error>(),
                    Some(tiberius::error::Error::Server(_))
                );
            output.error = Some(format!("{error:#}"));
        }
        output
    }

    fn browse(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        server_catalog::browse(DriverKind::SqlServer, "", request, |sql, params| {
            self.runtime
                .block_on(nosql::interruptible(&AtomicBool::new(false), async {
                    let mut query = tiberius::Query::new(sql);
                    for param in params {
                        query.bind(*param);
                    }
                    let stream = query.query(&mut self.client).await?;
                    let mut results = Vec::new();
                    collect(
                        stream,
                        usize::MAX,
                        &mut QueryPreview::default(),
                        &mut results,
                    )
                    .await?;
                    results.pop().context("目录查询缺少结果集")
                }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiberius::numeric::Numeric;
    #[test]
    fn sql_server_decimal_preserves_sign_precision_and_scale() {
        for (value, scale, expected) in [
            (-1, 3, "-0.001"),
            (10, 1, "1.0"),
            (0, 0, "0"),
            (
                1234567890123456789012345678901,
                3,
                "1234567890123456789012345678.901",
            ),
        ] {
            let data = ColumnData::Numeric(Some(Numeric::new_with_scale(value, scale)));
            assert_eq!(cell(data).unwrap(), Cell::Text(expected.into()));
        }
        assert_eq!(cell(ColumnData::Numeric(None)).unwrap(), Cell::Null);
    }
}
