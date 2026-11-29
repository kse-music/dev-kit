use super::catalog as mongo;
use crate::database::catalog::TableRef;
use anyhow::{Context, Result, ensure};
use futures::TryStreamExt;
use mongodb::{
    Client, Cursor,
    bson::{Bson, Document, doc},
    error::{Error, ErrorKind},
};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashSet},
    fs::File,
    io::{BufReader, BufWriter, Seek, Write},
    path::{Path, PathBuf},
};

pub(super) async fn import(
    client: &Client,
    table: &TableRef,
    path: PathBuf,
    format: mongo::Format,
) -> Result<u64> {
    let documents = tokio::task::spawn_blocking(move || {
        let file = File::open(path).context("无法打开待导入文件")?;
        let documents = match format {
            mongo::Format::Json => read_json(BufReader::new(file))?,
            mongo::Format::Csv => read_csv(file)?,
        };
        ensure!(!documents.is_empty(), "导入文件没有文档");
        Ok::<_, anyhow::Error>(documents)
    })
    .await
    .context("读取导入文件的任务意外结束")??;
    let result = client
        .database(&table.database)
        .collection::<Document>(&table.name)
        .insert_many(documents)
        .ordered(true)
        .await
        .map_err(import_write_error)?;
    Ok(result.inserted_ids.len() as u64)
}

fn import_write_error(error: Error) -> anyhow::Error {
    let detail = match error.kind.as_ref() {
        ErrorKind::InsertMany(error) => error
            .write_errors
            .as_ref()
            .and_then(|errors| errors.first())
            .map(|error| match error.code {
                11000 => format!(
                    "第 {} 个文档的唯一键重复（MongoDB 11000）。",
                    error.index + 1
                ),
                code => format!("第 {} 个文档写入失败（MongoDB {code}）。", error.index + 1),
            })
            .unwrap_or_default(),
        ErrorKind::Command(error) => format!("MongoDB 错误 {}。", error.code),
        _ => String::new(),
    };
    anyhow::Error::new(error).context(format!(
        "{detail}导入未全部确认，可能已有文档写入，请刷新集合核对"
    ))
}

fn read_json(file: BufReader<File>) -> Result<Vec<Document>> {
    let mut values = serde_json::Deserializer::from_reader(file).into_iter::<Value>();
    let first = values
        .next()
        .context("导入文件为空")?
        .context("导入文件 JSON 格式错误")?;
    if let Value::Array(documents) = first {
        ensure!(values.next().is_none(), "JSON 数组后存在额外内容");
        documents
            .into_iter()
            .enumerate()
            .map(|(i, value)| {
                mongo::from_json(value).with_context(|| format!("第 {} 个文档格式错误", i + 1))
            })
            .collect()
    } else {
        std::iter::once(Ok(first))
            .chain(values)
            .enumerate()
            .map(|(i, value)| {
                value
                    .map_err(anyhow::Error::from)
                    .and_then(mongo::from_json)
                    .with_context(|| format!("第 {} 个文档格式错误", i + 1))
            })
            .collect()
    }
}

fn read_csv(file: File) -> Result<Vec<Document>> {
    let mut reader = csv::Reader::from_reader(file);
    let header = reader.headers().context("无法读取 CSV 表头")?;
    ensure!(!header.is_empty(), "CSV 文件首行须为字段名");
    let mut seen = HashSet::new();
    let fields: Vec<_> = header
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let field = serde_json::from_str::<String>(text).unwrap_or_else(|_| text.to_owned());
            ensure!(
                !text.trim().is_empty() && !field.contains('\0'),
                "CSV 表头第 {} 列的字段名无效",
                index + 1
            );
            ensure!(
                seen.insert(field.clone()),
                "CSV 表头第 {} 列的字段名重复",
                index + 1
            );
            Ok(field)
        })
        .collect::<Result<_>>()?;
    reader
        .records()
        .enumerate()
        .map(|(index, record)| {
            let row = index + 1;
            let record = record.with_context(|| {
                format!("CSV 第 {row} 条记录无效，须使用 UTF-8 且字段数与表头一致")
            })?;
            let mut document = Document::new();
            for (column, (field, cell)) in fields.iter().zip(record.iter()).enumerate() {
                if cell.is_empty() {
                    continue;
                }
                let value = match serde_json::from_str::<Value>(cell) {
                    Ok(value) => Bson::try_from(value).with_context(|| {
                        format!(
                            "CSV 第 {row} 条记录第 {} 列的 Extended JSON 无效",
                            column + 1
                        )
                    })?,
                    Err(_) => Bson::String(cell.to_owned()),
                };
                document.insert(field, value);
            }
            Ok(document)
        })
        .collect()
}

pub(super) async fn export(
    client: &Client,
    table: &TableRef,
    path: &Path,
    format: mongo::Format,
) -> Result<u64> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(directory).context("无法创建导出文件")?;
    let collection = client
        .database(&table.database)
        .collection::<Document>(&table.name);
    let cursor = collection.find(doc! {}).sort(doc! { "_id": 1 }).await?;
    let count = match format {
        mongo::Format::Json => export_json(cursor, file.as_file_mut()).await?,
        mongo::Format::Csv => export_csv(cursor, file.as_file_mut(), directory).await?,
    };
    file.persist(path).context("无法保存导出文件")?;
    Ok(count)
}

async fn export_json(mut cursor: Cursor<Document>, file: &mut File) -> Result<u64> {
    let mut writer = BufWriter::new(file);
    let mut count = 0;
    writer.write_all(b"[")?;
    while let Some(document) = cursor.try_next().await? {
        writer.write_all(if count == 0 { b"\n" } else { b",\n" })?;
        serde_json::to_writer(
            &mut writer,
            &Bson::Document(document).into_canonical_extjson(),
        )?;
        count += 1;
    }
    writer.write_all(b"\n]\n")?;
    writer.flush()?;
    Ok(count)
}

async fn export_csv(
    mut cursor: Cursor<Document>,
    file: &mut File,
    directory: &Path,
) -> Result<u64> {
    // Discover all fields from the same cursor used for the output without retaining the collection in memory.
    let mut spool = tempfile::tempfile_in(directory).context("无法创建 CSV 临时文件")?;
    let mut fields = BTreeSet::new();
    let mut count = 0;
    {
        let mut spool = BufWriter::new(&mut spool);
        while let Some(document) = cursor.try_next().await? {
            fields.extend(document.keys().cloned());
            document.to_writer(&mut spool)?;
            count += 1;
        }
        spool.flush()?;
    }
    spool.rewind()?;
    let mut spool = BufReader::new(spool);
    // Keep _id first and emit a useful header for an empty collection.
    fields.remove("_id");
    let fields: Vec<_> = std::iter::once("_id")
        .chain(fields.iter().map(String::as_str))
        .collect();
    let mut writer = csv::Writer::from_writer(file);
    writer.write_record(
        fields
            .iter()
            .map(|field| {
                csv_string(
                    field,
                    field.trim().is_empty() || field.trim_start().starts_with('"'),
                )
            })
            .collect::<Result<Vec<_>>>()?,
    )?;
    for row in 0..count {
        let document = Document::from_reader(&mut spool)?;
        writer.write_record(
            fields
                .iter()
                .map(|field| match document.get(field) {
                    None => Ok(String::new()),
                    Some(Bson::String(value)) => csv_string(
                        value,
                        value.is_empty() || serde_json::from_str::<Value>(value).is_ok(),
                    ),
                    Some(Bson::Int32(value)) if *value >= 0 => Ok(value.to_string()),
                    Some(value) => Ok(serde_json::to_string(
                        &value.clone().into_canonical_extjson(),
                    )?),
                })
                .collect::<Result<Vec<_>>>()?,
        )?;
        if row % 256 == 255 {
            tokio::task::yield_now().await;
        }
    }
    writer.flush()?;
    Ok(count)
}

fn csv_string(value: &str, as_json: bool) -> Result<String> {
    // Store ambiguous or formula-like text as a JSON string inside the CSV cell.
    if as_json
        || value.starts_with(['\t', '\r', '\n'])
        || value
            .trim_start()
            .starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
    {
        Ok(serde_json::to_string(value)?)
    } else {
        Ok(value.to_owned())
    }
}
