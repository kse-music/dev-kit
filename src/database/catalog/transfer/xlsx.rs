use anyhow::{Context, Result, ensure};
use calamine::{DataRef, XlsxCellFormulaMetadataRecord, XlsxCellReader};
use chrono::NaiveDate;
use std::io::{Read, Seek};

pub(in crate::database) const ROW_LIMIT: u32 = 1_048_576;
const COLUMN_LIMIT: u32 = 16_384;

pub(in crate::database) fn read_cell<'a, R: Read + Seek>(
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

pub(in crate::database) fn read_header<'a, R: Read + Seek>(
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

pub(in crate::database) fn cell_text(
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
