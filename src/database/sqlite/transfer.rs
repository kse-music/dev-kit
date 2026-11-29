use super::*;
use crate::database::catalog::transfer::{Format, Transfer, export_file};
use std::{collections::HashSet, path::Path};

impl Sqlite {
    pub(super) fn transfer_data(
        &mut self,
        table: &TableRef,
        transfer: &Transfer,
    ) -> Result<BrowseReply> {
        match transfer {
            Transfer::Import { path, format } => {
                ensure!(!self.read_only, "连接以只读方式打开");
                let count = self.import_delimited(table, path, *format)?;
                Ok(BrowseReply::SqliteImported(count))
            }
            Transfer::Export { path, format } => {
                self.export_delimited(table, path, *format)?;
                Ok(BrowseReply::SqliteExported)
            }
        }
    }

    fn import_delimited(&mut self, table: &TableRef, path: &Path, format: Format) -> Result<u64> {
        ensure!(format != Format::Xlsx, "SQLite 文件导入仅支持 CSV 和 TSV");
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(format.delimiter())
            .from_path(path)
            .context("无法打开导入文件")?;
        let header = reader.headers().context("无法读取列名")?.clone();
        ensure!(!header.is_empty(), "文件首行须为列名");
        let name = table.qualified_name(DriverKind::Sqlite)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let info = metadata(&tx, table, false)?;
        ensure!(info.read_only_reason.is_none(), "只能导入普通表");
        let blobs: HashSet<String> = tx
            .prepare(
                "SELECT name FROM pragma_table_xinfo(?1,'main') WHERE upper(trim(type)) = 'BLOB'",
            )?
            .query_map([&table.name], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut visited = HashSet::new();
        for field in &header {
            ensure!(visited.insert(field), "文件含重复列 {field}");
            ensure!(
                info.columns
                    .iter()
                    .any(|column| column.name == field && !column.generated),
                "目标表没有可导入的列 {field}"
            );
        }
        let fields = header.iter().map(quote).collect::<Vec<_>>().join(", ");
        let placeholders = vec!["?"; header.len()].join(", ");
        let count = {
            let mut insert = tx.prepare(&format!(
                "INSERT INTO {name} ({fields}) VALUES ({placeholders})"
            ))?;
            let mut count = 0;
            for (index, record) in reader.records().enumerate() {
                let row = index + 2;
                let record = record.with_context(|| format!("第 {row} 行格式错误"))?;
                let values = header
                    .iter()
                    .zip(record.iter())
                    .map(|(field, text)| {
                        if text == r"\N" {
                            Ok(Value::Null)
                        } else if blobs.contains(field) {
                            let bytes = text.strip_prefix("0x").context("二进制值须以 0x 开头")?;
                            Ok(Value::Blob(
                                hex::decode(bytes).context("二进制值不是有效的十六进制")?,
                            ))
                        } else {
                            Ok(Value::Text(
                                text.strip_prefix(r"\\")
                                    .map_or_else(|| text.to_owned(), |v| format!("\\{v}")),
                            ))
                        }
                    })
                    .collect::<Result<Vec<_>>>()
                    .with_context(|| format!("第 {row} 行的字段值无效"))?;
                count += insert
                    .execute(params_from_iter(values))
                    .with_context(|| format!("无法导入第 {row} 行，已回滚"))?
                    as u64;
            }
            count
        };
        tx.commit().context("SQLite 导入提交未成功")?;
        Ok(count)
    }

    fn export_delimited(&self, table: &TableRef, path: &Path, format: Format) -> Result<()> {
        ensure!(format != Format::Xlsx, "SQLite 文件导出仅支持 CSV 和 TSV");
        let info = metadata(&self.db, table, self.read_only)?;
        let names = info
            .columns
            .iter()
            .filter(|column| !column.generated)
            .map(|column| column.name.as_str())
            .collect::<Vec<_>>();
        ensure!(!names.is_empty(), "表没有可导出的列");
        let qualified = table.qualified_name(DriverKind::Sqlite)?;
        let fields = names
            .iter()
            .map(|name| quote(name))
            .collect::<Vec<_>>()
            .join(", ");
        let mut query = self
            .db
            .prepare(&format!("SELECT {fields} FROM {qualified}"))?;
        let mut cursor = query.query([])?;
        let mut output = export_file(path)?;
        {
            let mut writer = csv::WriterBuilder::new()
                .delimiter(format.delimiter())
                .terminator(csv::Terminator::CRLF)
                .from_writer(output.as_file_mut());
            writer.write_record(&names)?;
            while let Some(row) = cursor.next()? {
                let fields = (0..names.len())
                    .map(|index| -> Result<String> {
                        Ok(match row.get_ref(index)? {
                            ValueRef::Null => r"\N".into(),
                            ValueRef::Integer(value) => value.to_string(),
                            ValueRef::Real(value) => value.to_string(),
                            ValueRef::Text(bytes) => {
                                let text = std::str::from_utf8(bytes)
                                    .context("字段含无效的 UTF-8 文本")?;
                                if text.starts_with('\\') {
                                    format!("\\{text}")
                                } else {
                                    text.into()
                                }
                            }
                            ValueRef::Blob(bytes) => format!("0x{}", hex::encode(bytes)),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                writer.write_record(fields)?;
            }
            writer.flush()?;
        }
        output.persist(path).context("无法保存导出文件")?;
        Ok(())
    }
}
