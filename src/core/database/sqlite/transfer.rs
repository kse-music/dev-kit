use super::*;
use crate::database::catalog::transfer::{Format, Transfer, export_file};
use std::{collections::HashSet, path::Path};

mod excel;

impl Sqlite {
    pub(super) fn transfer_data(
        &mut self,
        table: &TableRef,
        transfer: &Transfer,
    ) -> Result<BrowseReply> {
        match transfer {
            Transfer::Import { path, format } => {
                let count = if *format == Format::Xlsx {
                    self.import_excel(table, path)?
                } else {
                    self.import_delimited(table, path, *format)?
                };
                Ok(BrowseReply::SqliteImported(count))
            }
            Transfer::Export { path, format } => {
                if *format == Format::Xlsx {
                    self.export_excel(table, path)?;
                } else {
                    self.export_delimited(table, path, *format)?;
                }
                Ok(BrowseReply::SqliteExported)
            }
        }
    }

    fn import_delimited(&mut self, table: &TableRef, path: &Path, format: Format) -> Result<u64> {
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(format.delimiter())
            .from_path(path)
            .context("无法打开导入文件")?;
        let header = reader.headers().context("无法读取列名")?.clone();
        ensure!(!header.is_empty(), "文件首行须为列名");
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let count = {
            let mut insert = Import::new(&tx, table, &header.iter().collect::<Vec<_>>())?;
            for (index, record) in reader.records().enumerate() {
                let row = index + 2;
                let record = record.with_context(|| format!("第 {row} 行格式错误"))?;
                insert.row(
                    row,
                    record.iter().map(|text| {
                        if text == r"\N" {
                            None
                        } else {
                            Some(if text.starts_with(r"\\") {
                                &text[1..]
                            } else {
                                text
                            })
                        }
                    }),
                )?;
            }
            insert.count
        };
        tx.commit().context("SQLite 导入提交未成功")?;
        Ok(count)
    }

    fn export_delimited(&self, table: &TableRef, path: &Path, format: Format) -> Result<()> {
        let (names, mut query) = self.export_query(table)?;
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
                        Ok(match export_value(row.get_ref(index)?)? {
                            None => r"\N".into(),
                            Some(text) if text.starts_with('\\') => format!("\\{text}"),
                            Some(text) => text,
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

    fn export_query(&self, table: &TableRef) -> Result<(Vec<String>, rusqlite::Statement<'_>)> {
        let names = metadata(&self.db, table)?
            .columns
            .into_iter()
            .filter(|column| !column.generated)
            .map(|column| column.name)
            .collect::<Vec<_>>();
        ensure!(!names.is_empty(), "表没有可导出的列");
        let qualified = table.qualified_name(DriverKind::Sqlite)?;
        let fields = names
            .iter()
            .map(|name| quote(name))
            .collect::<Vec<_>>()
            .join(", ");
        let query = self
            .db
            .prepare(&format!("SELECT {fields} FROM {qualified}"))?;
        Ok((names, query))
    }
}

struct Import<'a> {
    statement: rusqlite::Statement<'a>,
    blobs: Vec<bool>,
    count: u64,
}

impl<'a> Import<'a> {
    fn new(db: &'a Connection, table: &TableRef, header: &[&str]) -> Result<Self> {
        let name = table.qualified_name(DriverKind::Sqlite)?;
        let info = metadata(db, table)?;
        ensure!(info.read_only_reason.is_none(), "只能导入普通表");
        let mut visited = HashSet::new();
        for &field in header {
            ensure!(visited.insert(field), "文件含重复列 {field}");
            ensure!(
                info.columns
                    .iter()
                    .any(|column| column.name == field && !column.generated),
                "目标表没有可导入的列 {field}"
            );
        }
        let blobs: HashSet<String> = db
            .prepare(
                "SELECT name FROM pragma_table_xinfo(?1,'main') WHERE upper(trim(type)) = 'BLOB'",
            )?
            .query_map([&table.name], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let fields = header
            .iter()
            .map(|field| quote(field))
            .collect::<Vec<_>>()
            .join(", ");
        let placeholders = vec!["?"; header.len()].join(", ");
        Ok(Self {
            statement: db.prepare(&format!(
                "INSERT INTO {name} ({fields}) VALUES ({placeholders})"
            ))?,
            blobs: header.iter().map(|field| blobs.contains(*field)).collect(),
            count: 0,
        })
    }

    fn row<'v>(&mut self, row: usize, values: impl Iterator<Item = Option<&'v str>>) -> Result<()> {
        let values = self
            .blobs
            .iter()
            .zip(values)
            .map(|(&blob, text)| match text {
                None => Ok(Value::Null),
                Some(text) if blob => {
                    let digits = text.strip_prefix("0x").context("二进制值须以 0x 开头")?;
                    Ok(Value::Blob(
                        hex::decode(digits).context("二进制值不是有效的十六进制")?,
                    ))
                }
                Some(text) => Ok(Value::Text(text.to_owned())),
            })
            .collect::<Result<Vec<_>>>()
            .with_context(|| format!("第 {row} 行的字段值无效"))?;
        self.count += self
            .statement
            .execute(params_from_iter(values))
            .with_context(|| format!("无法导入第 {row} 行，已回滚"))? as u64;
        Ok(())
    }
}

fn export_value(value: ValueRef<'_>) -> Result<Option<String>> {
    Ok(Some(match value {
        ValueRef::Null => return Ok(None),
        ValueRef::Integer(value) => value.to_string(),
        ValueRef::Real(value) => value.to_string(),
        ValueRef::Text(bytes) => std::str::from_utf8(bytes)
            .context("字段含无效的 UTF-8 文本")?
            .to_owned(),
        ValueRef::Blob(bytes) => format!("0x{}", hex::encode(bytes)),
    }))
}
