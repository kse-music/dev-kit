use super::*;
use calamine::{DataRef, Reader, Xlsx, XlsxCellFormulaMetadataRecord, XlsxCellReader};
use chrono::{Datelike, NaiveDate};
use rust_xlsxwriter::{Format as CellFormat, FormatAlign, Workbook, Worksheet};
use tokio_postgres::types::Type;

const ROW_LIMIT: u32 = 1_048_576;
const COLUMN_LIMIT: u32 = 16_384;

pub(super) async fn import(
    client: &mut tokio_postgres::Client,
    table: &TableRef,
    path: &Path,
) -> Result<u64> {
    let mut workbook: Xlsx<_> =
        calamine::open_workbook(path).context("无法打开所选 Excel 工作簿")?;
    let sheet = workbook
        .sheet_names()
        .into_iter()
        .next()
        .context("工作簿中没有工作表")?;
    let mut cells = workbook
        .worksheet_cells_reader(&sheet)
        .context("无法读取第一张工作表")?;
    let mut next = read_cell(&mut cells)?;
    let (start, header) = read_header(&mut cells, &mut next)?;
    let name = table.qualified_name(DriverKind::Postgres)?;
    let tx = table_transaction(client, &name, "ROW EXCLUSIVE").await?;
    let available = columns(&tx, table).await?;
    let columns = import_columns(&header, &available)?;
    let sink = copy_input(&tx, &name, &columns, Format::Csv).await?;
    futures::pin_mut!(sink);

    let mut record = vec![None; columns.len()];
    let mut current_row = None;
    let mut last_position = None;
    let mut chunk = Vec::with_capacity(CHUNK_SIZE);
    while let Some(cell) = next {
        let (row, column) = cell.pos;
        let index = column.checked_sub(start).map(|column| column as usize);
        if let Some(index) = index.filter(|&index| index < columns.len()) {
            ensure!(
                last_position.is_none_or(|position| position < cell.pos),
                "工作表的单元格位置重复或顺序错误"
            );
            last_position = Some(cell.pos);
            if current_row != Some(row) {
                if current_row.is_some() {
                    append_record(&record, &mut chunk);
                    record.fill(None);
                    if chunk.len() >= CHUNK_SIZE {
                        let output = std::mem::replace(&mut chunk, Vec::with_capacity(CHUNK_SIZE));
                        server(sink.send(Cursor::new(output))).await?;
                    }
                }
                current_row = Some(row);
            }
            record[index] = cell_value(cell, columns[index].type_oid).map_err(|error| {
                let message = format!(
                    "第一张工作表第 {} 行第 {} 列无法导入 · {error}",
                    row + 1,
                    column + 1
                );
                error.context(message)
            })?;
        } else {
            ensure!(
                matches!(cell.value, DataRef::Empty) && cell.formula.is_none(),
                "第一张工作表第 {} 行第 {} 列没有对应的表头",
                row + 1,
                column + 1
            );
        }
        next = read_cell(&mut cells)?;
    }
    if current_row.is_some() {
        append_record(&record, &mut chunk);
        server(sink.send(Cursor::new(chunk))).await?;
    }
    let count = server(sink.as_mut().finish()).await?;
    commit_import(tx).await?;
    Ok(count)
}

pub(in crate::database::catalog) fn read_cell<'a, R: Read + Seek>(
    cells: &mut XlsxCellReader<'a, R>,
) -> Result<Option<XlsxCellFormulaMetadataRecord<'a>>> {
    let cell = cells
        .next_cell_with_formula_metadata()
        .context("读取工作表单元格失败")?;
    if let Some(cell) = &cell {
        ensure!(
            cell.pos.0 < ROW_LIMIT && cell.pos.1 < COLUMN_LIMIT,
            "工作表单元格超出 Excel 的行列限制"
        );
    }
    Ok(cell)
}

pub(in crate::database::catalog) fn read_header<'a, R: Read + Seek>(
    cells: &mut XlsxCellReader<'a, R>,
    next: &mut Option<XlsxCellFormulaMetadataRecord<'a>>,
) -> Result<(u32, Vec<String>)> {
    let mut start = None;
    let mut header = Vec::new();
    while next.as_ref().is_some_and(|cell| cell.pos.0 == 0) {
        let cell = next.take().unwrap();
        let column = cell.pos.1;
        ensure!(
            cell.formula.is_none(),
            "Excel 首行第 {} 列须填写列名文本",
            column + 1
        );
        let name = match cell.value {
            DataRef::Empty => None,
            DataRef::String(name) if name.is_empty() => None,
            DataRef::SharedString("") => None,
            DataRef::String(name) => Some(name),
            DataRef::SharedString(name) => Some(name.to_owned()),
            _ => anyhow::bail!("Excel 首行第 {} 列须填写列名文本", column + 1),
        };
        if let Some(name) = name {
            let start = *start.get_or_insert(column);
            ensure!(
                column == start + header.len() as u32,
                "Excel 首行的列名须连续排列"
            );
            header.push(name);
        }
        *next = read_cell(cells)?;
    }
    Ok((start.context("第一张工作表的首行须包含列名")?, header))
}

fn cell_value(cell: XlsxCellFormulaMetadataRecord<'_>, type_oid: u32) -> Result<Option<String>> {
    cell_text(
        cell,
        type_oid == Type::DATE.oid(),
        type_oid == Type::TIME.oid() || type_oid == Type::TIMETZ.oid(),
    )
}

pub(in crate::database::catalog) fn cell_text(
    cell: XlsxCellFormulaMetadataRecord<'_>,
    date_only: bool,
    time_only: bool,
) -> Result<Option<String>> {
    let value = match cell.value {
        DataRef::Empty => {
            ensure!(cell.formula.is_none(), "公式缺少已保存的计算结果");
            return Ok(None);
        }
        DataRef::Error(_) => anyhow::bail!("单元格含 Excel 错误值"),
        DataRef::String(value) | DataRef::DateTimeIso(value) | DataRef::DurationIso(value) => value,
        DataRef::SharedString(value) => value.to_owned(),
        DataRef::Int(value) => value.to_string(),
        DataRef::Float(value) => {
            ensure!(value.is_finite(), "单元格含无效数值");
            value.to_string()
        }
        DataRef::Bool(value) => value.to_string(),
        DataRef::DateTime(value) if value.is_duration() => {
            let millis = (value.as_f64() * 86_400_000.0).round();
            ensure!(millis.abs() < i64::MAX as f64, "Excel 时长超出可用范围");
            format!("{} milliseconds", millis as i64)
        }
        DataRef::DateTime(value) => {
            ensure!(
                (0.0..2_958_466.0).contains(&value.as_f64()),
                "Excel 日期或时间超出可用范围"
            );
            let (year, month, day, hour, minute, second, millis) = value.to_ymd_hms_milli();
            let value = NaiveDate::from_ymd_opt(year.into(), month.into(), day.into())
                .and_then(|date| {
                    date.and_hms_milli_opt(hour.into(), minute.into(), second.into(), millis.into())
                })
                .context("Excel 日期或时间无效")?;
            if date_only {
                value.date().to_string()
            } else if time_only {
                value.time().to_string()
            } else {
                value.to_string()
            }
        }
    };
    Ok(Some(value))
}

fn append_record(record: &[Option<String>], chunk: &mut Vec<u8>) {
    for (index, value) in record.iter().enumerate() {
        if index > 0 {
            chunk.push(b',');
        }
        // Quoting every present value preserves empty strings, newlines and COPY markers.
        if let Some(value) = value {
            chunk.push(b'"');
            for segment in value.split_inclusive('"') {
                chunk.extend_from_slice(segment.as_bytes());
                if segment.ends_with('"') {
                    chunk.push(b'"');
                }
            }
            chunk.push(b'"');
        }
    }
    chunk.push(b'\n');
}

pub(super) async fn export(
    client: &mut tokio_postgres::Client,
    table: &TableRef,
    path: &Path,
) -> Result<()> {
    let mut file = export_file(path)?;
    let name = table.qualified_name(DriverKind::Postgres)?;
    let tx = table_transaction(client, &name, "ACCESS SHARE").await?;
    let columns = export_columns(&tx, table).await?;
    let projection = columns
        .iter()
        .map(|column| format!("{}::pg_catalog.text", column.quoted_name()))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("SELECT {projection} FROM {name}");
    let params = std::iter::empty::<&dyn tokio_postgres::types::ToSql>();
    let rows = server(tx.query_raw(&sql, params)).await?;
    futures::pin_mut!(rows);

    let mut workbook = Workbook::new();
    let sheet = workbook
        .add_worksheet_with_constant_memory()
        .context("无法创建 Excel 工作表")?;
    sheet.set_name("数据")?;
    sheet.set_freeze_panes(1, 0)?;
    sheet.set_formula_result_default("");
    let header = CellFormat::new().set_bold();
    let blank = CellFormat::new().set_align(FormatAlign::Left);
    let date = CellFormat::new().set_num_format("yyyy-mm-dd");
    for (index, column) in columns.iter().enumerate() {
        sheet.write_string_with_format(0, index as u16, &column.name, &header)?;
        sheet.set_column_width(
            index as u16,
            (column.name.chars().count() + 2).clamp(20, 32) as f64,
        )?;
    }
    let mut row_index = 1;
    while let Some(row) = server(async { rows.next().await.transpose() }).await? {
        ensure!(
            row_index < ROW_LIMIT,
            "Excel 工作表最多容纳 1,048,575 行数据及一行表头，可改用 CSV 或 TSV"
        );
        for (index, column) in columns.iter().enumerate() {
            let value: Option<&str> = row.try_get(index).map_err(server_error)?;
            write_cell(
                sheet,
                row_index,
                index as u16,
                column.type_oid,
                value,
                &blank,
                &date,
            )
            .map_err(|error| {
                let message = format!(
                    "无法写入 Excel 第 {} 行第 {} 列 · {error}",
                    row_index + 1,
                    index + 1
                );
                error.context(message)
            })?;
        }
        row_index += 1;
    }
    server(tx.commit()).await?;
    workbook
        .save_to_writer(file.as_file_mut())
        .context("无法写入 Excel 工作簿")?;
    file.persist(path).context("无法保存导出的 Excel 工作簿")?;
    Ok(())
}

fn write_cell(
    sheet: &mut Worksheet,
    row: u32,
    column: u16,
    type_oid: u32,
    value: Option<&str>,
    blank: &CellFormat,
    date: &CellFormat,
) -> Result<()> {
    let Some(value) = value else {
        // Excel keeps formatted blanks. In the first column this preserves all-NULL rows.
        if column == 0 {
            sheet.write_blank(row, column, blank)?;
        }
        return Ok(());
    };
    if value.is_empty() {
        // Excel writes literal empty strings as absent cells. A fixed formula with a cached
        // empty text result distinguishes them from NULL without treating user data as formulas.
        sheet.write_formula(row, column, "=\"\"")?;
    } else if type_oid == Type::BOOL.oid() {
        sheet.write_boolean(row, column, matches!(value, "true" | "t"))?;
    } else if type_oid == Type::DATE.oid()
        && let Ok(value) = NaiveDate::parse_from_str(value, "%Y-%m-%d")
        && (1900..=9999).contains(&value.year())
    {
        sheet.write_date_with_format(row, column, value, date)?;
    } else if let Some(number) = excel_number(type_oid, value) {
        sheet.write_number(row, column, number)?;
    } else {
        sheet.write_string(row, column, value).map_err(|error| {
            let error_message =
                if matches!(error, rust_xlsxwriter::XlsxError::MaxStringLengthExceeded) {
                    "文本超出 Excel 单元格长度限制，可改用 CSV 或 TSV"
                } else {
                    "无法写入 Excel 文本单元格"
                };
            anyhow::Error::new(error).context(error_message)
        })?;
    }
    Ok(())
}

fn excel_number(type_oid: u32, value: &str) -> Option<f64> {
    let numeric = [
        Type::INT2,
        Type::INT4,
        Type::INT8,
        Type::FLOAT4,
        Type::FLOAT8,
        Type::NUMERIC,
    ];
    if !numeric.iter().any(|ty| ty.oid() == type_oid) {
        return None;
    }
    let digits = value
        .bytes()
        .filter(u8::is_ascii_digit)
        .skip_while(|&digit| digit == b'0')
        .count();
    let number = value.parse::<f64>().ok()?;
    // Excel guarantees 15 significant digits. Keep exact large IDs, scale and special values as text.
    (digits <= 15 && number.is_finite() && value != "-0" && number.to_string() == value)
        .then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xlsx_round_trip_distinguishes_null_and_empty_and_keeps_formula_like_text() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cells.xlsx");
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet_with_constant_memory().unwrap();
        sheet.set_formula_result_default("");
        sheet.write_string(0, 0, "label").unwrap();
        let format = CellFormat::new().set_align(FormatAlign::Left);
        for (row, value) in [None, Some(""), Some("=1+2"), None].into_iter().enumerate() {
            write_cell(
                sheet,
                row as u32 + 1,
                0,
                Type::TEXT.oid(),
                value,
                &format,
                &format,
            )
            .unwrap();
        }
        workbook.save(&path).unwrap();
        let mut workbook: Xlsx<_> = calamine::open_workbook(path).unwrap();
        let mut cells = workbook.worksheet_cells_reader("Sheet1").unwrap();
        let mut cell = read_cell(&mut cells).unwrap();
        let (_, header) = read_header(&mut cells, &mut cell).unwrap();
        assert_eq!(header, ["label"]);
        let mut records = Vec::new();
        while let Some(current) = cell {
            if current.pos == (3, 0) {
                assert!(current.formula.is_none());
            }
            records.push(cell_value(current, Type::TEXT.oid()).unwrap());
            cell = read_cell(&mut cells).unwrap();
        }
        assert_eq!(
            records,
            [None, Some(String::new()), Some("=1+2".into()), None]
        );
        let mut wire = Vec::new();
        append_record(
            &[None, Some(String::new()), Some("带\"引号\n".into())],
            &mut wire,
        );
        assert_eq!(String::from_utf8(wire).unwrap(), ",\"\",\"带\"\"引号\n\"\n");
    }
}
