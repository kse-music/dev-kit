use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub(in crate::database) mod xlsx;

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

    pub(in crate::database) fn delimiter(self) -> u8 {
        match self {
            Self::Csv | Self::Xlsx => b',',
            Self::Tsv => b'\t',
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transfer {
    Import { path: PathBuf, format: Format },
    Export { path: PathBuf, format: Format },
}

pub(in crate::database) fn export_file(path: &Path) -> Result<tempfile::NamedTempFile> {
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    tempfile::NamedTempFile::new_in(directory).context("无法在保存目录创建临时文件")
}

pub(in crate::database) fn read_import<F>(
    path: &Path,
    format: Format,
    prepare: impl FnOnce(&[String]) -> Result<F>,
) -> Result<u64>
where
    F: FnMut(&[Option<String>]) -> Result<()>,
{
    use anyhow::ensure;
    use calamine::{DataRef, Reader, Xlsx};
    let mut count = 0;
    if format != Format::Xlsx {
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(format.delimiter())
            .from_path(path)?;
        let header = reader
            .headers()?
            .iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut insert = prepare(&header)?;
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
            insert(&values)?;
            count += 1;
        }
        return Ok(count);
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
    let mut insert = prepare(&header)?;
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
                insert(&values)?;
                count += 1;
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
        insert(&values)?;
        count += 1;
    }
    Ok(count)
}
