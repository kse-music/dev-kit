use super::{MysqlDriver, mysql_cell};
use crate::database::catalog::transfer::{Format, Transfer, export_file, xlsx};
use crate::database::catalog::{BrowseReply, TableRef, quote_identifier};
use crate::database::{Cell, DriverKind};
use ::mysql::prelude::Queryable;
use anyhow::{Context, Result, ensure};

use calamine::{DataRef, Reader, Xlsx};
use mysql::{Transaction, TxOpts, Value as SqlValue};
use std::io::Write;
use std::path::Path;

struct Column {
    name: String,
    kind: String,
    binary: bool,
}
fn columns(tx: &mut Transaction<'_>, table: &TableRef, import: bool) -> Result<Vec<Column>> {
    let qualified = table.qualified_name(DriverKind::Mysql)?;
    tx.query_drop(format!("SELECT * FROM {qualified} LIMIT 0"))?;
    // Match the names returned by the catalog, even on servers with case-sensitive tables
    // and a case-insensitive information_schema collation.
    let transactional: Option<String> = tx.exec_first(
        "SELECT e.TRANSACTIONS FROM information_schema.TABLES t
         JOIN information_schema.ENGINES e ON t.ENGINE = e.ENGINE
         WHERE BINARY t.TABLE_SCHEMA = BINARY ? AND BINARY t.TABLE_NAME = BINARY ?
           AND t.TABLE_TYPE = 'BASE TABLE'",
        (&table.database, &table.name),
    )?;
    if transactional.is_none() {
        let view: Option<u8> = if import {
            None
        } else {
            tx.exec_first(
                "SELECT 1 FROM information_schema.VIEWS WHERE BINARY TABLE_SCHEMA = BINARY ? AND BINARY TABLE_NAME = BINARY ?",
                (&table.database, &table.name),
            )?
        };
        ensure!(view.is_some(), "目标须为数据表或可导出的视图");
    }
    ensure!(
        !import || transactional.as_deref() == Some("YES"),
        "导入需要支持事务的表引擎"
    );
    let columns: Vec<(String, String)> = tx.exec(
        "SELECT COLUMN_NAME, DATA_TYPE FROM information_schema.COLUMNS
         WHERE BINARY TABLE_SCHEMA = BINARY ? AND BINARY TABLE_NAME = BINARY ?
           AND COALESCE(GENERATION_EXPRESSION, '') = ''
         ORDER BY ORDINAL_POSITION",
        (&table.database, &table.name),
    )?;
    ensure!(!columns.is_empty(), "目标没有可传输的字段");
    Ok(columns
        .into_iter()
        .map(|(name, kind)| Column {
            name,
            binary: matches!(
                kind.as_str(),
                "binary"
                    | "varbinary"
                    | "tinyblob"
                    | "blob"
                    | "mediumblob"
                    | "longblob"
                    | "bit"
                    | "geometry"
            ),
            kind,
        })
        .collect())
}

fn insert_columns<'a>(header: &[String], columns: &'a [Column]) -> Result<Vec<&'a Column>> {
    let mut used = std::collections::HashSet::new();
    ensure!(!header.is_empty(), "文件首行须为列名");
    header
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let column = columns
                .iter()
                .find(|c| &c.name == name)
                .with_context(|| format!("表头第 {} 列不存在或为生成列", index + 1))?;
            ensure!(used.insert(&column.name), "表头列名重复");
            Ok(column)
        })
        .collect()
}

struct Insert<'a> {
    statement: mysql::Statement,
    columns: Vec<&'a Column>,
    count: u64,
}
impl<'a> Insert<'a> {
    fn new(
        tx: &mut Transaction<'_>,
        table: &TableRef,
        header: &[String],
        available: &'a [Column],
    ) -> Result<Self> {
        let columns = insert_columns(header, available)?;
        let names = columns
            .iter()
            .map(|c| quote_identifier(DriverKind::Mysql, &c.name))
            .collect::<Vec<_>>()
            .join(", ");
        let placeholders = vec!["?"; columns.len()].join(",");
        let qualified = table.qualified_name(DriverKind::Mysql)?;
        let statement = tx.prep(format!(
            "INSERT INTO {qualified} ({names}) VALUES ({placeholders})"
        ))?;
        Ok(Self {
            statement,
            columns,
            count: 0,
        })
    }
    fn row(&mut self, tx: &mut Transaction<'_>, values: Vec<Option<String>>) -> Result<()> {
        ensure!(values.len() == self.columns.len(), "数据列数与表头不符");
        let params = values
            .into_iter()
            .zip(&self.columns)
            .map(|(v, c)| {
                Ok(match v {
                    None => SqlValue::NULL,
                    Some(s) if c.binary => SqlValue::Bytes(
                        hex::decode(s.strip_prefix("0x").context("二进制值须以 0x 开头")?)
                            .context("无效的十六进制数据")?,
                    ),
                    Some(s) => SqlValue::Bytes(s.into_bytes()),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        tx.exec_drop(&self.statement, mysql::Params::Positional(params))
            .map_err(|e| {
                let detail = match &e {
                    mysql::Error::MySqlError(err) => match err.code {
                        1062 => "主键或唯一键重复（MySQL 1062）".into(),
                        1048 => "非空列缺少值（MySQL 1048）".into(),
                        1264 | 1292 | 1366 | 1406 => {
                            format!("字段值不符合目标列类型或长度（MySQL {}）", err.code)
                        }
                        _ => format!("MySQL 错误 {}", err.code),
                    },
                    _ => "数据库连接或传输失败".into(),
                };
                anyhow::Error::new(e)
                    .context(format!("第 {} 条记录导入失败 · {detail}", self.count + 1))
            })?;
        self.count += 1;
        Ok(())
    }
}

fn write_table(
    out: &mut impl Write,
    tx: &mut Transaction<'_>,
    table: &TableRef,
    include_data: bool,
) -> Result<()> {
    let source = table.qualified_name(DriverKind::Mysql)?;
    let target = quote_identifier(DriverKind::Mysql, &table.name);
    tx.query_drop(format!("SELECT * FROM {source} LIMIT 0"))?;
    let (_, ddl): (String, String) = tx
        .query_first(format!("SHOW CREATE TABLE {source}"))?
        .context("未返回建表定义")?;
    writeln!(out, "{ddl};")?;
    if include_data {
        writeln!(out, "SET @devkit_dump_sql_mode = @@SESSION.sql_mode;")?;
        writeln!(
            out,
            "SET SESSION sql_mode = CONCAT_WS(',', NULLIF(@@SESSION.sql_mode, ''), 'NO_AUTO_VALUE_ON_ZERO');"
        )?;
        write_data(tx, table, |names, values| {
            writeln!(out, "INSERT INTO {target} ({names}) VALUES ({values});")?;
            Ok(())
        })?;
        writeln!(out, "SET SESSION sql_mode = @devkit_dump_sql_mode;")?;
    }
    Ok(())
}

fn write_data(
    tx: &mut Transaction<'_>,
    table: &TableRef,
    mut emit: impl FnMut(&str, &str) -> Result<()>,
) -> Result<()> {
    let source = table.qualified_name(DriverKind::Mysql)?;
    let names = columns(tx, table, false)?
        .into_iter()
        .map(|c| quote_identifier(DriverKind::Mysql, &c.name))
        .collect::<Vec<_>>()
        .join(", ");
    let rows = tx.query_iter(format!("SELECT {names} FROM {source}"))?;
    let meta = rows.columns().as_ref().to_vec();
    for row in rows {
        let values = row?
            .unwrap()
            .into_iter()
            .zip(&meta)
            .map(|(value, column)| match mysql_cell(value, column) {
                Cell::Null => "NULL".to_owned(),
                Cell::Binary(bytes) => format!("X'{}'", hex::encode(bytes)),
                Cell::Text(s) if s.chars().any(|c| c == '\\' || c.is_control()) => {
                    format!("CONVERT(X'{}' USING utf8mb4)", hex::encode(s.as_bytes()))
                }
                Cell::Text(s) => format!("'{}'", s.replace('\'', "''")),
            })
            .collect::<Vec<_>>()
            .join(", ");
        emit(&names, &values)?;
    }
    Ok(())
}

impl MysqlDriver {
    pub(super) fn stage_table(
        &mut self,
        sql: &mut crate::database::data_transfer::TableSql<'_>,
    ) -> Result<()> {
        let mut tx = self
            .0
            .start_transaction(TxOpts::default().set_with_consistent_snapshot(true))?;
        let kind = DriverKind::Mysql;
        let table = sql.source;
        let source = table.qualified_name(kind)?;
        let target = quote_identifier(kind, &sql.target.name);
        tx.query_drop("SET SESSION sql_quote_show_create=1")?;
        tx.query_drop(format!("SELECT * FROM {source} LIMIT 0"))?;
        let (_, ddl): (String, String) = tx
            .query_first(format!("SHOW CREATE TABLE {source}"))?
            .context("未返回建表定义")?;
        let head = format!("CREATE TABLE {} ", quote_identifier(kind, &table.name));
        let body = ddl.strip_prefix(&head).context("无法识别建表定义")?;
        // SHOW CREATE emits one line per key. Keep embedded newlines in quoted definitions intact.
        let mut lines = Vec::new();
        for line in body.lines() {
            let def = line.trim();
            if def.starts_with("CONSTRAINT ") && def.contains(" FOREIGN KEY ") {
                if sql.options.foreign_keys {
                    let mut clause = def.trim_end_matches(',').to_owned();
                    for m in sql.mappings {
                        let from = format!(" REFERENCES {} (", quote_identifier(kind, &m.source));
                        if let Some((before, after)) = clause.split_once(&from) {
                            clause = format!(
                                "{before} REFERENCES {} ({after}",
                                quote_identifier(kind, &m.target)
                            );
                            break;
                        }
                    }
                    sql.deferred
                        .push(format!("ALTER TABLE {target} ADD {clause}"));
                }
                continue;
            }
            if !sql.options.indexes
                && ["KEY ", "FULLTEXT KEY ", "SPATIAL KEY "]
                    .iter()
                    .any(|p| def.starts_with(p))
            {
                continue;
            }
            lines.push(line);
        }
        let mut body = lines.join("\n");
        if let Some(i) = body.rfind(",\n)") {
            body.remove(i);
        }
        sql.statement(&format!("CREATE TABLE {target} {body}"))?;
        if sql.options.transaction {
            sql.statement("START TRANSACTION")?
        }
        write_data(&mut tx, table, |names, values| {
            sql.row(&format!("INSERT INTO {target} ({names}) VALUES "), values)
        })?;
        if sql.options.transaction {
            sql.statement("COMMIT")?
        }
        if sql.options.triggers {
            let triggers:Vec<(String,String,String,String)>=tx.exec("SELECT TRIGGER_NAME,ACTION_TIMING,EVENT_MANIPULATION,ACTION_STATEMENT FROM information_schema.TRIGGERS WHERE BINARY TRIGGER_SCHEMA=BINARY ? AND BINARY EVENT_OBJECT_TABLE=BINARY ? ORDER BY ACTION_ORDER",(&table.database,&table.name))?;
            for (name, timing, event, body) in triggers {
                sql.statement(&format!(
                    "CREATE TRIGGER {} {timing} {event} ON {target} FOR EACH ROW {body}",
                    quote_identifier(kind, &name)
                ))?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn dump_mysql_tables(
        &mut self,
        database: &str,
        table_name: Option<&str>,
        path: &Path,
        include_data: bool,
    ) -> Result<BrowseReply> {
        let mut tx = self
            .0
            .start_transaction(TxOpts::default().set_with_consistent_snapshot(true))?;
        let tables = match table_name {
            Some(name) => vec![name.to_owned()],
            None => {
                let exists:Option<String>=tx.exec_first("SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE BINARY SCHEMA_NAME=BINARY ?",(database,))?;
                ensure!(exists.is_some(), "数据库不存在或不可访问");
                tx.exec("SELECT TABLE_NAME FROM information_schema.TABLES WHERE BINARY TABLE_SCHEMA=BINARY ? AND TABLE_TYPE='BASE TABLE' ORDER BY TABLE_NAME",(database,))?
            }
        };
        let mut file = export_file(path)?;
        {
            let mut out = std::io::BufWriter::new(file.as_file_mut());
            if table_name.is_none() {
                writeln!(
                    out,
                    "-- Base tables from the selected database. Restore into an empty target database."
                )?;
                writeln!(
                    out,
                    "SET @devkit_fk_checks=@@SESSION.foreign_key_checks, SESSION foreign_key_checks=0;"
                )?;
            }
            for name in tables {
                let table = TableRef {
                    database: database.into(),
                    schema: None,
                    name,
                };
                write_table(&mut out, &mut tx, &table, include_data)?;
            }
            if table_name.is_none() {
                writeln!(out, "SET SESSION foreign_key_checks=@devkit_fk_checks;")?;
            }
            out.flush()?;
        }
        tx.commit()?;
        file.persist(path).context("无法保存 SQL 文件")?;
        Ok(BrowseReply::MysqlExported)
    }
    pub(super) fn transfer_table(
        &mut self,
        table: &TableRef,
        transfer: &Transfer,
    ) -> Result<BrowseReply> {
        let importing = matches!(transfer, Transfer::Import { .. });
        if importing {
            self.0.query_drop("SET SESSION sql_mode = CONCAT_WS(',', NULLIF(@@SESSION.sql_mode,''), 'STRICT_ALL_TABLES','NO_AUTO_VALUE_ON_ZERO')")?;
        }
        let mut tx = self.0.start_transaction(TxOpts::default())?;
        let available = columns(&mut tx, table, importing)?;
        match transfer {
            Transfer::Import { path, format } => {
                let count = if *format == Format::Xlsx {
                    import_excel(&mut tx, table, &available, path)?
                } else {
                    let mut reader = csv::ReaderBuilder::new()
                        .delimiter(format.delimiter())
                        .from_path(path)
                        .context("无法打开导入文件")?;
                    let header = reader
                        .headers()?
                        .iter()
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    let mut insert = Insert::new(&mut tx, table, &header, &available)?;
                    for row in reader.records() {
                        let values = row
                            .context("文件须包含有效的 UTF-8 数据，且每行字段数须与表头一致")?
                            .iter()
                            .map(|s| {
                                if s == r"\N" {
                                    None
                                } else if s.starts_with(r"\\") {
                                    Some(s[1..].into())
                                } else {
                                    Some(s.into())
                                }
                            })
                            .collect();
                        insert.row(&mut tx, values)?;
                    }
                    insert.count
                };
                tx.commit().context("导入提交未确认，请刷新核对后再操作")?;
                Ok(BrowseReply::MysqlImported(count))
            }
            Transfer::Export { path, format } => {
                let mut file = export_file(path)?;
                let names = available
                    .iter()
                    .map(|c| quote_identifier(DriverKind::Mysql, &c.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                let query = tx.query_iter(format!(
                    "SELECT {names} FROM {}",
                    table.qualified_name(DriverKind::Mysql)?
                ))?;
                let metadata = query.columns().as_ref().to_vec();
                if *format == Format::Xlsx {
                    let mut workbook = rust_xlsxwriter::Workbook::new();
                    let sheet = workbook.add_worksheet_with_constant_memory()?;
                    sheet.set_freeze_panes(1, 0)?;
                    sheet.set_formula_result_default("");
                    let blank = rust_xlsxwriter::Format::new()
                        .set_align(rust_xlsxwriter::FormatAlign::Left);
                    for (i, c) in available.iter().enumerate() {
                        sheet.write_string(0, i as u16, &c.name)?;
                    }
                    for (i, row) in query.enumerate() {
                        let r = u32::try_from(i + 1)?;
                        ensure!(r < 1_048_576, "记录超出 Excel 行数限制，请导出 CSV");
                        for (j, (v, c)) in row?.unwrap().into_iter().zip(&metadata).enumerate() {
                            let j = j as u16;
                            match mysql_cell(v, c) {
                                Cell::Null if j == 0 => {
                                    sheet.write_blank(r, j, &blank)?;
                                }
                                Cell::Null => {}
                                Cell::Text(s) if s.is_empty() => {
                                    sheet.write_formula(r, j, "=\"\"")?;
                                }
                                cell => {
                                    sheet.write_string(r, j, cell.text())?;
                                }
                            }
                        }
                    }
                    workbook.save_to_writer(file.as_file_mut())?;
                } else {
                    let mut writer = csv::WriterBuilder::new()
                        .delimiter(format.delimiter())
                        .from_writer(file.as_file_mut());
                    writer.write_record(available.iter().map(|c| &c.name))?;
                    for row in query {
                        writer.write_record(row?.unwrap().into_iter().zip(&metadata).map(
                            |(v, c)| match mysql_cell(v, c) {
                                Cell::Null => r"\N".to_owned(),
                                Cell::Text(s) if s.starts_with('\\') => format!("\\{s}"),
                                cell => cell.text(),
                            },
                        ))?;
                    }
                    writer.flush()?;
                }
                tx.commit()?;
                file.flush()?;
                file.persist(path).context("无法保存导出文件")?;
                Ok(BrowseReply::MysqlExported)
            }
        }
    }
}

fn import_excel(
    tx: &mut Transaction<'_>,
    table: &TableRef,
    available: &[Column],
    path: &Path,
) -> Result<u64> {
    let mut workbook: Xlsx<_> = calamine::open_workbook(path).context("无法打开 Excel 工作簿")?;
    let name = workbook
        .sheet_names()
        .into_iter()
        .next()
        .context("工作簿没有工作表")?;
    let mut cells = workbook.worksheet_cells_reader(&name)?;
    let mut cell = xlsx::read_cell(&mut cells)?;
    let (start, header) = xlsx::read_header(&mut cells, &mut cell)?;
    let mut insert = Insert::new(tx, table, &header, available)?;
    let mut previous = None;
    let mut values = vec![None; header.len()];
    while let Some(current) = cell {
        let (row, col) = current.pos;
        if let Some(index) = col
            .checked_sub(start)
            .map(|i| i as usize)
            .filter(|i| *i < header.len())
        {
            if previous.is_some_and(|(r, _)| r != row) {
                insert.row(tx, std::mem::replace(&mut values, vec![None; header.len()]))?;
            }
            ensure!(
                previous.is_none_or(|p| p < current.pos),
                "工作表单元格顺序有误"
            );
            previous = Some(current.pos);
            let kind = &insert.columns[index].kind;
            values[index] = match current.value {
                DataRef::Bool(v) => Some(u8::from(v).to_string()),
                DataRef::DateTime(v) if v.is_duration() => {
                    let micros = (v.as_f64() * 86_400_000_000.).round() as i64;
                    let n = micros.unsigned_abs();
                    Some(format!(
                        "{}{:02}:{:02}:{:02}.{:06}",
                        if micros < 0 { "-" } else { "" },
                        n / 3_600_000_000,
                        (n / 60_000_000) % 60,
                        (n / 1_000_000) % 60,
                        n % 1_000_000
                    ))
                }
                _ => xlsx::cell_text(current, kind == "date", kind == "time")?,
            };
        } else {
            ensure!(
                matches!(current.value, DataRef::Empty) && current.formula.is_none(),
                "数据列没有对应表头"
            );
        }
        cell = xlsx::read_cell(&mut cells)?;
    }
    if previous.is_some() {
        insert.row(tx, values)?;
    }
    Ok(insert.count)
}
