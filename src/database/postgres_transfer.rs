use super::*;
use futures::{SinkExt, StreamExt};
use std::fs::File;
use std::io::{BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use tokio_postgres::Transaction;

#[path = "postgres_xlsx.rs"]
pub(super) mod xlsx;

const CHUNK_SIZE: usize = 64 * 1024;
// PostgreSQL supports at most 1600 columns with identifiers of up to 63 bytes by default.
const MAX_HEADER_BYTES: u64 = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Csv,
    Tsv,
    Xlsx,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Xlsx => "xlsx",
        }
    }

    pub(super) fn delimiter(self) -> u8 {
        match self {
            Self::Csv | Self::Xlsx => b',',
            Self::Tsv => b'\t',
        }
    }

    fn copy_options(self) -> &'static str {
        match self {
            Self::Csv | Self::Xlsx => "FORMAT csv, ENCODING 'UTF8'",
            Self::Tsv => "FORMAT csv, DELIMITER E'\\t', ENCODING 'UTF8'",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transfer {
    Import { path: PathBuf, format: Format },
    Export { path: PathBuf, format: Format },
}

impl PostgresDriver {
    pub(super) fn transfer_table(
        &mut self,
        table: &TableRef,
        transfer: &Transfer,
    ) -> Result<BrowseReply> {
        self.runtime.block_on(async {
            match transfer {
                Transfer::Import { path, format } => {
                    let count = match format {
                        Format::Xlsx => xlsx::import(&mut self.client, table, path).await?,
                        _ => import(&mut self.client, table, path, *format).await?,
                    };
                    Ok(BrowseReply::PgImported(count))
                }
                Transfer::Export { path, format } => {
                    match format {
                        Format::Xlsx => xlsx::export(&mut self.client, table, path).await?,
                        _ => export(&mut self.client, table, path, *format).await?,
                    }
                    Ok(BrowseReply::PgExported)
                }
            }
        })
    }
}

async fn server<T>(operation: impl Future<Output = Result<T, tokio_postgres::Error>>) -> Result<T> {
    tokio::time::timeout(QUERY_TIMEOUT, operation)
        .await
        .context("等待 PostgreSQL 文件传输响应超时")?
        .map_err(server_error)
}

fn server_error(error: tokio_postgres::Error) -> anyhow::Error {
    // Data conversion errors and server CONTEXT can contain values from the imported file.
    let message = if let Some(error) = error.as_db_error() {
        let code = error.code().code();
        let detail = match code {
            "22P04" => "文件分隔符、引号或数据列数有误",
            "22P02" | "22003" | "22007" | "22008" => "文件中有不符合目标列类型的数据",
            "22021" => "文件中有无效的 UTF-8 数据",
            "23502" => "非空列缺少值",
            "23503" => "数据违反外键约束",
            "23505" => "数据违反唯一约束，可能存在重复主键",
            "23514" => "数据违反检查约束",
            "42501" => "当前角色缺少所需权限",
            "0A000" => "目标表或其权限策略不支持此传输",
            "42P01" | "42703" => "目标表或列已改变，请刷新后重试",
            _ => "PostgreSQL 拒绝了文件传输",
        };
        format!("{detail}（SQLSTATE {code}）")
    } else {
        "PostgreSQL 文件传输连接失败".into()
    };
    anyhow::Error::new(error).context(message)
}

struct TransferColumn {
    name: String,
    generated: bool,
    type_oid: u32,
}

impl TransferColumn {
    fn quoted_name(&self) -> String {
        quote_identifier(DriverKind::Postgres, &self.name)
    }
}

async fn columns(tx: &Transaction<'_>, table: &TableRef) -> Result<Vec<TransferColumn>> {
    let schema = table.schema.as_ref().context("请选择 PostgreSQL 模式")?;
    let rows = server(tx.query(
        "SELECT a.attname::text, a.attgenerated <> '', a.atttypid
         FROM pg_catalog.pg_attribute a
         JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p')
         AND a.attnum > 0 AND NOT a.attisdropped
         ORDER BY a.attnum",
        &[schema, &table.name],
    ))
    .await?;
    ensure!(!rows.is_empty(), "目标须为包含字段的 PostgreSQL 表");
    Ok(rows
        .into_iter()
        .map(|row| TransferColumn {
            name: row.get(0),
            generated: row.get(1),
            type_oid: row.get(2),
        })
        .collect())
}

async fn table_transaction<'a>(
    client: &'a mut tokio_postgres::Client,
    name: &str,
    lock: &str,
) -> Result<Transaction<'a>> {
    let tx = server(client.transaction()).await?;
    server(tx.batch_execute(&format!(
        "LOCK TABLE ONLY {name} IN {lock} MODE; SET LOCAL DateStyle = ISO; SET LOCAL IntervalStyle = postgres"
    ))).await?;
    Ok(tx)
}

fn read_header(file: &mut File, format: Format) -> Result<Vec<String>> {
    let (header, offset) = {
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(format.delimiter())
            .from_reader((&mut *file).take(MAX_HEADER_BYTES));
        let header = reader
            .headers()
            .context("无法读取首行列名，请检查文件格式和 UTF-8 编码")?
            .clone();
        (header, reader.position().byte())
    };
    ensure!(!header.is_empty(), "文件首行须包含目标表列名");
    ensure!(offset < MAX_HEADER_BYTES, "文件首行列名过长");
    file.seek(SeekFrom::Start(offset.saturating_sub(1)))
        .context("无法定位文件数据起点")?;
    // The CSV parser may stop a record at CR before stepping over the LF of a CRLF pair.
    let mut edge = (&mut *file).take(2);
    let mut bytes = Vec::with_capacity(2);
    edge.read_to_end(&mut bytes).context("无法读取表头结束符")?;
    let start = offset + u64::from(bytes == b"\r\n");
    file.seek(SeekFrom::Start(start))
        .context("无法定位文件数据起点")?;
    Ok(header.iter().map(str::to_owned).collect())
}

fn import_columns<'a>(
    header: &[String],
    columns: &'a [TransferColumn],
) -> Result<Vec<&'a TransferColumn>> {
    let mut seen = std::collections::HashSet::new();
    header
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let number = index + 1;
            ensure!(seen.insert(name), "表头第 {number} 列与之前的列名重复");
            let column = columns
                .iter()
                .find(|column| &column.name == name)
                .with_context(|| format!("表头第 {number} 列与目标表列名不匹配"))?;
            ensure!(
                !column.generated,
                "表头第 {number} 列为生成列，请从导入文件移除该列"
            );
            Ok(column)
        })
        .collect()
}

async fn export_columns(tx: &Transaction<'_>, table: &TableRef) -> Result<Vec<TransferColumn>> {
    let mut columns = columns(tx, table).await?;
    columns.retain(|column| !column.generated);
    ensure!(!columns.is_empty(), "表中没有可导出的非生成列");
    Ok(columns)
}

async fn copy_input(
    tx: &Transaction<'_>,
    name: &str,
    columns: &[&TransferColumn],
    format: Format,
) -> Result<tokio_postgres::CopyInSink<Cursor<Vec<u8>>>> {
    let columns = columns
        .iter()
        .map(|column| column.quoted_name())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "COPY {name} ({columns}) FROM STDIN WITH ({})",
        format.copy_options()
    );
    server(tx.copy_in(&sql)).await
}

#[derive(Default)]
enum LineStart {
    #[default]
    Empty,
    Slash,
    Marker,
    Data,
}

#[derive(Default)]
struct CopyMarkerGuard {
    quoted: bool,
    start: LineStart,
}

impl CopyMarkerGuard {
    fn check(&mut self, data: &[u8]) -> Result<()> {
        for &byte in data {
            self.start = match byte {
                b'"' => {
                    self.quoted = !self.quoted;
                    LineStart::Data
                }
                b'\r' | b'\n' if !self.quoted => {
                    self.check_end()?;
                    LineStart::Empty
                }
                b'\\' if matches!(self.start, LineStart::Empty) => LineStart::Slash,
                b'.' if matches!(self.start, LineStart::Slash) => LineStart::Marker,
                _ => LineStart::Data,
            };
        }
        Ok(())
    }
    fn check_end(&self) -> Result<()> {
        ensure!(
            !matches!(self.start, LineStart::Marker),
            r#"发现单独一行未加引号的 \.，请写成 "\." 后再导入"#
        );
        Ok(())
    }
}

async fn import(
    client: &mut tokio_postgres::Client,
    table: &TableRef,
    path: &Path,
    format: Format,
) -> Result<u64> {
    let mut file = File::open(path).context("无法打开所选导入文件")?;
    let header = read_header(&mut file, format)?;
    let name = table.qualified_name(DriverKind::Postgres)?;
    let tx = table_transaction(client, &name, "ROW EXCLUSIVE").await?;
    let available = columns(&tx, table).await?;
    let columns = import_columns(&header, &available)?;
    let sink = copy_input(&tx, &name, &columns, format).await?;
    futures::pin_mut!(sink);
    let mut marker = CopyMarkerGuard::default();
    loop {
        let mut chunk = Vec::with_capacity(CHUNK_SIZE);
        (&mut file)
            .take(CHUNK_SIZE as u64)
            .read_to_end(&mut chunk)
            .context("读取导入文件失败")?;
        if chunk.is_empty() {
            break;
        }
        marker.check(&chunk)?;
        server(sink.send(Cursor::new(chunk))).await?;
    }
    marker.check_end()?;
    let count = server(sink.as_mut().finish()).await?;
    commit_import(tx).await?;
    Ok(count)
}

async fn commit_import(tx: Transaction<'_>) -> Result<()> {
    let unknown = "导入提交结果未确认，请刷新表核对后再操作";
    match tokio::time::timeout(QUERY_TIMEOUT, tx.commit()).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) if error.as_db_error().is_some() => Err(server_error(error)),
        Ok(Err(error)) => Err(anyhow::Error::new(error).context(unknown)),
        Err(error) => Err(anyhow::Error::new(error).context(unknown)),
    }
}

pub(super) fn export_file(path: &Path) -> Result<tempfile::NamedTempFile> {
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    tempfile::NamedTempFile::new_in(directory).context("无法在保存目录创建临时文件")
}

async fn export(
    client: &mut tokio_postgres::Client,
    table: &TableRef,
    path: &Path,
    format: Format,
) -> Result<()> {
    let mut file = export_file(path)?;
    let name = table.qualified_name(DriverKind::Postgres)?;
    let tx = table_transaction(client, &name, "ACCESS SHARE").await?;
    let columns = export_columns(&tx, table)
        .await?
        .iter()
        .map(TransferColumn::quoted_name)
        .collect::<Vec<_>>();
    let sql = format!(
        "COPY (SELECT {} FROM {name}) TO STDOUT WITH ({}, HEADER true)",
        columns.join(", "),
        format.copy_options()
    );
    let stream = server(tx.copy_out(&sql)).await?;
    futures::pin_mut!(stream);
    {
        let mut writer = BufWriter::new(file.as_file_mut());
        while let Some(chunk) = server(async { stream.next().await.transpose() }).await? {
            writer.write_all(&chunk).context("无法写入导出文件")?;
        }
        writer.flush().context("无法完成导出文件写入")?;
    }
    server(tx.commit()).await?;
    file.persist(path).context("无法保存导出文件")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_utf8_header_keeps_the_first_data_byte_for_both_delimiters() {
        for (format, delimiter) in [(Format::Csv, ','), (Format::Tsv, '\t')] {
            for end in ["\r\n", "\n", "\r"] {
                let mut file = tempfile::tempfile().unwrap();
                let data =
                    format!("\u{feff}\"列{delimiter}名\"{delimiter}id{end}\"值\"{delimiter}1{end}");
                file.write_all(data.as_bytes()).unwrap();
                file.rewind().unwrap();
                assert_eq!(
                    read_header(&mut file, format).unwrap(),
                    [format!("列{delimiter}名"), "id".into()]
                );
                let mut remainder = String::new();
                file.read_to_string(&mut remainder).unwrap();
                assert_eq!(remainder, format!("\"值\"{delimiter}1{end}"));
            }
        }
    }

    #[test]
    fn potential_copy_end_markers_are_detected_across_chunks_and_at_eof() {
        let mut quoted = CopyMarkerGuard::default();
        quoted.check(b"\"first\n\\").unwrap();
        quoted.check(b".\nlast\"\n\"\\.\"\n").unwrap();
        quoted.check_end().unwrap();

        let mut guard = CopyMarkerGuard::default();
        guard.check(b"ok\r\n\\").unwrap();
        assert!(guard.check(b".\r\nrest\r\n").is_err());

        let mut guard = CopyMarkerGuard::default();
        guard.check(b"\\.").unwrap();
        assert!(guard.check_end().is_err());
    }
}
