use super::{edit::quote, *};
use crate::database::catalog::{
    TableRef,
    edit::EditMetadata,
    transfer::{Format, Transfer, export_file, xlsx},
};
use anyhow::ensure;
use calamine::{DataRef, Reader, Xlsx};
use rust_xlsxwriter::{Format as ExcelFormat, Workbook};
use std::{collections::HashSet, io::Write, path::Path};

struct Import<'a> {
    driver: &'a mut DamengDriver,
    sql: String,
    binary: Vec<bool>,
    count: u64,
}

impl<'a> Import<'a> {
    fn new(
        driver: &'a mut DamengDriver,
        source: &str,
        meta: &EditMetadata,
        identity: Option<&str>,
        header: &[String],
    ) -> Result<Self> {
        ensure!(!header.is_empty(), "文件首行须为列名");
        let mut seen = HashSet::new();
        let mut binary = Vec::new();
        for name in header {
            ensure!(seen.insert(name), "表头列名重复");
            let column = meta
                .columns
                .iter()
                .find(|c| c.name == *name && (!c.generated || Some(name.as_str()) == identity))
                .context("表头列不存在或为生成列")?;
            binary.push(column.binary);
        }
        if identity.is_some_and(|id| header.iter().any(|c| c == id)) {
            driver.ddl(&format!("SET IDENTITY_INSERT {source} ON"))?;
        }
        let names = header
            .iter()
            .map(|s| quote(s))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "INSERT INTO {source} ({names}) VALUES ({})",
            vec!["?"; header.len()].join(", ")
        );
        Ok(Self {
            driver,
            sql,
            binary,
            count: 0,
        })
    }

    fn row(&mut self, values: &[Option<String>]) -> Result<()> {
        ensure!(values.len() == self.binary.len(), "数据列数与表头不符");
        let params = values
            .iter()
            .zip(&self.binary)
            .map(|(value, binary)| {
                Ok(match value {
                    None => Value::Null,
                    Some(v) if *binary => Value::Bytes(
                        hex::decode(v.strip_prefix("0x").context("二进制值须以 0x 开头")?)
                            .context("二进制字段格式无效")?
                            .into(),
                    ),
                    Some(v) => Value::String(v.clone()),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let changed = self
            .driver
            .dml(&self.sql, &params)
            .map_err(|e| match e.downcast_ref::<dm_rust::Error>() {
                Some(dm_rust::Error::Server { code, .. }) => {
                    anyhow::anyhow!("达梦返回错误码 {code}")
                }
                _ => e.context("达梦导入失败"),
            })
            .with_context(|| format!("文件第 {} 行导入失败", self.count + 2))?;
        ensure!(changed == 1, "导入行数不符合预期");
        self.count += 1;
        Ok(())
    }
}

impl DamengDriver {
    pub(super) fn transfer(
        &mut self,
        table: &TableRef,
        transfer: &Transfer,
    ) -> Result<BrowseReply> {
        let source = table.qualified_name(DriverKind::Dameng)?;
        let meta = self.editing(table)?;
        match transfer {
            Transfer::Import { path, format } => {
                ensure!(table.database!="SYS" && !self.names("SELECT TABLE_NAME FROM SYS.ALL_TABLES t WHERE t.OWNER=? AND t.TABLE_NAME=? AND NOT EXISTS
                 (SELECT 1 FROM SYS.ALL_OBJECTS o WHERE o.OWNER=t.OWNER AND o.OBJECT_NAME=t.TABLE_NAME AND
                 o.OBJECT_TYPE='MATERIALIZED VIEW')", &[Value::String(table.database.clone()),Value::String(table.name.clone())])?.is_empty(),"导入目标须为普通数据表");
                let identity=self.names("SELECT c.NAME FROM SYS.SYSCOLUMNS c JOIN SYS.SYSOBJECTS t ON t.ID=c.ID JOIN SYS.SYSOBJECTS s ON
                 s.ID=t.SCHID WHERE t.NAME=? AND s.NAME=? AND BITAND(c.INFO2,1)=1", &[Value::String(table.name.clone()),Value::String(table.database.clone())])?.pop();
                self.connection.set_auto_commit(false);
                let result = self.import_file(&source, &meta, identity.as_deref(), path, *format);
                match result {
                    Ok(n) => {
                        self.finish_transaction(true)
                            .context("导入提交未确认，请刷新核对")?;
                        Ok(BrowseReply::PgImported(n))
                    }
                    Err(e) => {
                        self.finish_transaction(false)
                            .with_context(|| format!("导入失败且回滚未确认：{e:#}"))?;
                        Err(e)
                    }
                }
            }
            Transfer::Export { path, format } => {
                let sql = format!("SELECT * FROM {source}");
                let mut file = export_file(path)?;
                if *format == Format::Xlsx {
                    let mut book = Workbook::new();
                    let sheet = book.add_worksheet_with_constant_memory()?;
                    sheet.set_formula_result_default("");
                    let blank = ExcelFormat::new();
                    let mut n = 0u32;
                    self.runtime.block_on(self.connection.visit_query(
                        &sql,
                        |columns, rows| -> Result<()> {
                            if n == 0 {
                                for (col, c) in columns.iter().enumerate() {
                                    sheet.write_string(0, col.try_into()?, &c.name)?;
                                }
                            }
                            for row in rows {
                                n += 1;
                                ensure!(n < xlsx::ROW_LIMIT, "超过 Excel 的最大行数");
                                for (j, c) in row.values.into_iter().map(cell).enumerate() {
                                    let col = j.try_into()?;
                                    match c {
                                        Cell::Null if j == 0 => {
                                            sheet.write_blank(n, col, &blank)?;
                                        }
                                        Cell::Null => {}
                                        Cell::Text(s) if s.is_empty() => {
                                            sheet.write_formula(n, col, "=\"\"")?;
                                        }
                                        _ => {
                                            sheet.write_string(n, col, c.text())?;
                                        }
                                    }
                                }
                            }
                            Ok(())
                        },
                    ))?;
                    book.save_to_writer(file.as_file_mut())?;
                } else {
                    let mut writer = csv::WriterBuilder::new()
                        .delimiter(format.delimiter())
                        .from_writer(file.as_file_mut());
                    let mut header = true;
                    self.runtime.block_on(self.connection.visit_query(
                        &sql,
                        |columns, rows| -> Result<()> {
                            if header {
                                writer.write_record(columns.iter().map(|c| &c.name))?;
                                header = false;
                            }
                            for row in rows {
                                writer.write_record(row.values.into_iter().map(cell).map(|c| {
                                    match c {
                                        Cell::Null => r"\N".into(),
                                        Cell::Text(s) if s.starts_with('\\') => format!("\\{s}"),
                                        _ => c.text(),
                                    }
                                }))?;
                            }
                            Ok(())
                        },
                    ))?;
                    writer.flush()?;
                }
                file.persist(path).context("无法保存导出文件")?;
                Ok(BrowseReply::PgExported)
            }
        }
    }

    fn import_file(
        &mut self,
        source: &str,
        meta: &EditMetadata,
        identity: Option<&str>,
        path: &Path,
        format: Format,
    ) -> Result<u64> {
        if format != Format::Xlsx {
            let mut reader = csv::ReaderBuilder::new()
                .delimiter(format.delimiter())
                .from_path(path)?;
            let header = reader
                .headers()?
                .iter()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let mut insert = Import::new(self, source, meta, identity, &header)?;
            for row in reader.records() {
                let values = row?
                    .iter()
                    .map(|s| {
                        if s == r"\N" {
                            None
                        } else {
                            Some(if s.starts_with(r"\\") { &s[1..] } else { s }.into())
                        }
                    })
                    .collect::<Vec<_>>();
                insert.row(&values)?;
            }
            return Ok(insert.count);
        }
        let mut book: Xlsx<_> = calamine::open_workbook(path)?;
        let sheet = book
            .sheet_names()
            .into_iter()
            .next()
            .context("工作簿没有工作表")?;
        let mut cells = book.worksheet_cells_reader(&sheet)?;
        let mut next = xlsx::read_cell(&mut cells)?;
        let (start, header) = xlsx::read_header(&mut cells, &mut next)?;
        let mut insert = Import::new(self, source, meta, identity, &header)?;
        let mut values = vec![None; header.len()];
        let mut previous = None;
        while let Some(cell) = next {
            let (r, c) = cell.pos;
            if let Some(idx) = c
                .checked_sub(start)
                .map(|n| n as usize)
                .filter(|&n| n < header.len())
            {
                if previous.is_some_and(|(last, _)| last != r) {
                    insert.row(&values)?;
                    values.fill(None);
                }
                ensure!(
                    previous.is_none_or(|pos| pos < cell.pos),
                    "工作表单元格顺序无效"
                );
                previous = Some(cell.pos);
                values[idx] = xlsx::cell_text(cell, false, false)?;
            } else {
                ensure!(
                    cell.formula.is_none() && matches!(cell.value, DataRef::Empty),
                    "数据列没有对应表头"
                );
            }
            next = xlsx::read_cell(&mut cells)?;
        }
        if previous.is_some() {
            insert.row(&values)?;
        }
        Ok(insert.count)
    }

    pub(super) fn dump(
        &mut self,
        table: &TableRef,
        path: &Path,
        data: bool,
    ) -> Result<BrowseReply> {
        ensure!(!table.name.is_empty(), "请选择要转储的表");
        let mut file = export_file(path)?;
        self.connection.set_auto_commit(false);
        self.runtime.block_on(
            self.connection
                .set_isolation(dm_rust::IsolationLevel::Serializable),
        )?;
        let ddl = self.object_ddl("TABLE", &table.database, &table.name)?;
        writeln!(file, "{};", ddl.trim().trim_end_matches(';'))?;
        if data {
            let (cols, identity) = self.stored_columns(table)?;
            let qualified = table.qualified_name(DriverKind::Dameng)?;
            if identity {
                writeln!(file, "SET IDENTITY_INSERT {qualified} ON;")?;
            }
            self.runtime.block_on(self.connection.visit_query(
                &format!("SELECT {cols} FROM {qualified}"),
                |_, rows| -> Result<()> {
                    for row in rows {
                        let values = row
                            .values
                            .into_iter()
                            .map(cell)
                            .map(|c| match c {
                                Cell::Null => "NULL".into(),
                                Cell::Binary(bytes) => {
                                    format!("HEXTORAW('{}')", hex::encode(bytes))
                                }
                                Cell::Text(s) => format!("'{}'", s.replace('\'', "''")),
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        writeln!(file, "INSERT INTO {qualified} ({cols}) VALUES ({values});")?;
                    }
                    Ok(())
                },
            ))?;
            if identity {
                writeln!(file, "SET IDENTITY_INSERT {qualified} OFF;")?;
            }
        }
        for sql in self.table_extras(table, None)? {
            writeln!(file, "{};", sql.trim().trim_end_matches(';'))?;
        }
        self.finish_transaction(false)?;
        file.persist(path).context("无法保存 SQL 文件")?;
        Ok(BrowseReply::PgExported)
    }
}
