use super::{
    table::{bind, quote},
    *,
};
use crate::database::catalog::transfer::{self, Format, Transfer, export_file, xlsx};
use anyhow::ensure;
use rust_xlsxwriter::{Format as ExcelFormat, Workbook};
use std::{collections::HashSet, io::Write, path::Path};

impl Oracle {
    pub(super) fn transfer(&self, table: &TableRef, job: &Transfer) -> Result<BrowseReply> {
        let source = table.qualified_name(DriverKind::Oracle)?;
        match job {
            Transfer::Import { path, format } => {
                ensure!(
                    self.writable_table(table)?,
                    "导入目标须为自建模式中的普通表"
                );
                let meta = self.metadata(table)?;
                let result = transfer::read_import(path, *format, |header| {
                    let mut seen = HashSet::new();
                    let mut binary = Vec::new();
                    ensure!(!header.is_empty(), "文件首行须为列名");
                    for name in header {
                        ensure!(seen.insert(name), "表头列名重复");
                        let col = meta
                            .columns
                            .iter()
                            .find(|c| c.name == *name && !c.generated)
                            .context("表头列不存在或为生成列")?;
                        binary.push(col.binary);
                    }
                    let columns = header
                        .iter()
                        .map(|s| quote(s))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let markers = (1..=header.len())
                        .map(|n| format!(":{n}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let sql = format!("INSERT INTO {source} ({columns}) VALUES ({markers})");
                    let mut line = 1;
                    Ok(move |values: &[Option<String>]| {
                        line += 1;
                        ensure!(values.len() == binary.len(), "数据列数与表头不符");
                        let cells: Vec<_> = values
                            .iter()
                            .zip(&binary)
                            .map(|(value, raw)| -> Result<Cell> {
                                Ok(match value {
                                    None => Cell::Null,
                                    Some(s) if *raw => Cell::Binary(hex::decode(
                                        s.strip_prefix("0x").context("二进制值须以 0x 开头")?,
                                    )?),
                                    Some(s) => Cell::Text(s.clone()),
                                })
                            })
                            .collect::<Result<_>>()?;
                        let binds: Vec<_> = cells.iter().map(bind).collect();
                        self.connection
                            .execute(&sql, &binds)
                            .with_context(|| format!("文件第 {line} 行导入失败"))?;
                        Ok(())
                    })
                });
                match result {
                    Ok(n) => {
                        self.connection
                            .commit()
                            .context("导入提交未确认，请刷新核对")?;
                        Ok(BrowseReply::PgImported(n))
                    }
                    Err(error) => {
                        self.connection
                            .rollback()
                            .with_context(|| format!("导入失败且回滚未确认：{error:#}"))?;
                        Err(error)
                    }
                }
            }
            Transfer::Export { path, format } => {
                let mut file = export_file(path)?;
                let sql = format!("SELECT * FROM {source}");
                let rows = self.connection.query(&sql, &[])?;
                let header: Vec<_> = rows
                    .column_info()
                    .iter()
                    .map(|c| c.name().to_owned())
                    .collect();
                if *format == Format::Xlsx {
                    let mut book = Workbook::new();
                    let sheet = book.add_worksheet_with_constant_memory()?;
                    let blank = ExcelFormat::new();
                    for (i, name) in header.iter().enumerate() {
                        sheet.write_string(0, i.try_into()?, name)?;
                    }
                    for (i, row) in rows.enumerate() {
                        let n = u32::try_from(i + 1)?;
                        ensure!(n < xlsx::ROW_LIMIT, "超过 Excel 的最大行数");
                        for (j, value) in cells(&row?)?.iter().enumerate() {
                            let col = j.try_into()?;
                            if value == &Cell::Null {
                                if j == 0 {
                                    sheet.write_blank(n, col, &blank)?;
                                }
                            } else {
                                sheet.write_string(n, col, value.text())?;
                            }
                        }
                    }
                    book.save_to_writer(file.as_file_mut())?;
                } else {
                    let mut writer = csv::WriterBuilder::new()
                        .delimiter(format.delimiter())
                        .from_writer(file.as_file_mut());
                    writer.write_record(header)?;
                    for row in rows {
                        writer.write_record(cells(&row?)?.into_iter().map(
                            |value| match value {
                                Cell::Null => r"\N".into(),
                                Cell::Text(s) if s.starts_with('\\') => format!("\\{s}"),
                                _ => value.text(),
                            },
                        ))?;
                    }
                    writer.flush()?;
                }
                file.persist(path).context("无法保存导出文件")?;
                Ok(BrowseReply::PgExported)
            }
        }
    }

    pub(super) fn transfer_table(
        &self,
        sql: &mut crate::database::data_transfer::TableSql<'_>,
    ) -> Result<()> {
        let table = sql.source;
        let owner = table.schema.as_deref().context("缺少源模式")?;
        let to = sql.target.schema.as_deref().context("缺少目标模式")?;
        let name = table.qualified_name(DriverKind::Oracle)?;
        let target = sql.target.qualified_name(DriverKind::Oracle)?;
        let emit_ddl = |sql: &mut crate::database::data_transfer::TableSql<'_>,
                        ty: &str,
                        obj: &str|
         -> Result<()> {
            let mut stmt=self.connection.statement("DECLARE h NUMBER; m NUMBER; d NUMBER;
            BEGIN h:=SYS.DBMS_METADATA.OPEN(:ty);
              SYS.DBMS_METADATA.SET_FILTER(h,'SCHEMA',:owner);
              SYS.DBMS_METADATA.SET_FILTER(h,'NAME',:obj);
              m:=SYS.DBMS_METADATA.ADD_TRANSFORM(h,'MODIFY');
              IF :owner<>:dest THEN SYS.DBMS_METADATA.SET_REMAP_PARAM(m,'REMAP_SCHEMA',:owner,:dest); END IF;
              IF :src<>:dst THEN SYS.DBMS_METADATA.SET_REMAP_PARAM(m,'REMAP_NAME',:src,:dst); END IF;
              d:=SYS.DBMS_METADATA.ADD_TRANSFORM(h,'DDL');
              SYS.DBMS_METADATA.SET_TRANSFORM_PARAM(d,'SEGMENT_ATTRIBUTES',FALSE);
              SYS.DBMS_METADATA.SET_TRANSFORM_PARAM(d,'SQLTERMINATOR',TRUE);
              :ddl:=SYS.DBMS_METADATA.FETCH_CLOB(h); SYS.DBMS_METADATA.CLOSE(h);
            EXCEPTION WHEN OTHERS THEN IF h IS NOT NULL THEN SYS.DBMS_METADATA.CLOSE(h); END IF; RAISE;
            END;").build()?;
            stmt.execute_named(&[
                ("ty", &ty),
                ("owner", &owner),
                ("obj", &obj),
                ("dest", &to),
                ("src", &table.name),
                ("dst", &sql.target.name),
                ("ddl", &OracleType::CLOB),
            ])?;
            let ddl: String = stmt.bind_value("ddl")?;
            for part in super::script::statements(&ddl)? {
                sql.statement(part)?
            }
            Ok(())
        };
        emit_ddl(sql, "TABLE", &table.name)?;
        for ddl in self.comments(table, &target)? {
            sql.statement(&ddl)?;
        }
        let (before, after) = self.identity_copy_steps(table, &target)?;
        if let Some(stmt) = before {
            sql.statement(&stmt)?
        }
        let cols = self
            .stored_columns(table)?
            .iter()
            .map(|s| quote(s))
            .collect::<Vec<_>>()
            .join(", ");
        let prefix = format!("INSERT INTO {target} ({cols}) VALUES ");
        for row in self
            .connection
            .query(&format!("SELECT {cols} FROM {name}"), &[])?
        {
            let values = row?
                .sql_values()
                .iter()
                .map(oracle_literal)
                .collect::<Result<Vec<_>>>()?;
            sql.row(&prefix, &values.join(", "))?;
        }
        sql.statement("COMMIT")?;
        if let Some(stmt) = after {
            sql.statement(&stmt)?
        }
        for row in self.dependent_objects(table)?.rows {
            let ty = row[0].text();
            if (ty == "INDEX" && sql.options.indexes) || (ty == "TRIGGER" && sql.options.triggers) {
                emit_ddl(sql, &ty, &row[1].text())?;
            }
        }
        Ok(())
    }

    pub(super) fn dump(&self, table: &TableRef, path: &Path, data: bool) -> Result<BrowseReply> {
        let owner = table.schema.as_deref().context("请选择模式")?;
        let name = table.qualified_name(DriverKind::Oracle)?;
        let mut out = export_file(path)?;
        let ddl = self.ddl_script("TABLE", &table.name, owner)?;
        writeln!(out, "SET DEFINE OFF\n{}", ddl.trim_end())?;
        for ddl in self.comments(table, &name)? {
            writeln!(out, "{ddl};")?;
        }
        if data {
            let (before, after) = self.identity_copy_steps(table, &name)?;
            if let Some(sql) = before {
                writeln!(out, "{sql};")?;
            }
            let cols = self
                .stored_columns(table)?
                .iter()
                .map(|s| quote(s))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!("SELECT {cols} FROM {name}");
            let rows = self.connection.query(&sql, &[])?;
            for row in rows {
                let row = row?;
                let literals = row
                    .sql_values()
                    .iter()
                    .map(oracle_literal)
                    .collect::<Result<Vec<_>>>()?;
                writeln!(
                    out,
                    "INSERT INTO {name} ({cols}) VALUES ({});",
                    literals.join(", ")
                )?;
            }
            writeln!(out, "COMMIT;")?;
            if let Some(sql) = after {
                writeln!(out, "{sql};")?;
            }
        }
        let extras = self.dependent_objects(table)?;
        for row in extras.rows {
            let (ty, obj, schema) = (row[0].text(), row[1].text(), row[2].text());
            let ddl = self.ddl_script(&ty, &obj, &schema)?;
            writeln!(out, "{}", ddl.trim_end())?;
        }
        out.persist(path).context("无法保存 SQL 文件")?;
        Ok(BrowseReply::PgExported)
    }
}

fn oracle_literal(value: &::oracle::SqlValue<'_>) -> Result<String> {
    if value.is_null()? {
        return Ok("NULL".into());
    }
    let literal = |s: &str| format!("'{}'", s.replace('\'', "''"));
    Ok(match value.oracle_type()? {
        OracleType::Number(..) | OracleType::Float(_) => {
            let number: String = value.get()?;
            ensure!(
                !number.is_empty()
                    && number.bytes().all(
                        |b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'E' | b'e')
                    ),
                "无效的 Oracle 数值"
            );
            number
        }
        OracleType::Raw(_) | OracleType::LongRaw | OracleType::BLOB => {
            let b: Vec<u8> = value.get()?;
            ensure!(
                b.len() <= 2000,
                "二进制值超过 SQL 字面量上限，请使用数据导出"
            );
            if b.is_empty() {
                "EMPTY_BLOB()".into()
            } else {
                format!("HEXTORAW('{}')", hex::encode(b))
            }
        }
        OracleType::Date
        | OracleType::Timestamp(_)
        | OracleType::TimestampTZ(_)
        | OracleType::TimestampLTZ(_) => {
            let v: ::oracle::sql_type::Timestamp = value.get()?;
            let date = format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                v.year(),
                v.month(),
                v.day(),
                v.hour(),
                v.minute(),
                v.second()
            );
            match value.oracle_type()? {
                OracleType::Date => format!("TO_DATE('{date}','YYYY-MM-DD HH24:MI:SS')"),
                OracleType::Timestamp(_) => format!(
                    "TO_TIMESTAMP('{date}.{:09}','YYYY-MM-DD HH24:MI:SS.FF9')",
                    v.nanosecond()
                ),
                _ => {
                    let tz = v.tz_offset();
                    format!(
                        "TO_TIMESTAMP_TZ('{date}.{:09} {}{:02}:{:02}','YYYY-MM-DD HH24:MI:SS.FF9 TZH:TZM')",
                        v.nanosecond(),
                        if tz < 0 { '-' } else { '+' },
                        tz.abs() / 3600,
                        tz.abs() / 60 % 60
                    )
                }
            }
        }
        _ => {
            let s: String = value.get()?;
            ensure!(s.len() <= 4000, "文本值超过 SQL 字面量上限，请使用数据导出");
            literal(&s)
        }
    })
}
