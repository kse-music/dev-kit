use super::*;
use crate::database::catalog::transfer::xlsx::{ROW_LIMIT, cell_text, read_cell, read_header};
use calamine::{DataRef, Reader, Xlsx};
use rust_xlsxwriter::{Format as CellFormat, FormatAlign, Workbook};

impl Sqlite {
    pub(super) fn import_excel(&mut self, table: &TableRef, path: &Path) -> Result<u64> {
        let mut workbook: Xlsx<_> =
            calamine::open_workbook(path).context("无法打开 Excel 工作簿")?;
        let sheet = workbook
            .sheet_names()
            .into_iter()
            .next()
            .context("工作簿没有工作表")?;
        let mut cells = workbook.worksheet_cells_reader(&sheet)?;
        let mut cell = read_cell(&mut cells)?;
        let (start, header) = read_header(&mut cells, &mut cell)?;
        let header = header.iter().map(String::as_str).collect::<Vec<_>>();

        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let count = {
            let mut insert = Import::new(&tx, table, &header)?;
            let mut previous = None;
            let mut values = vec![None; header.len()];
            while let Some(current) = cell {
                let (row, column) = current.pos;
                if let Some(index) = column
                    .checked_sub(start)
                    .map(|i| i as usize)
                    .filter(|i| *i < header.len())
                {
                    if let Some((last_row, _)) = previous.filter(|(last_row, _)| *last_row != row) {
                        insert.row(last_row as usize + 1, values.iter().map(Option::as_deref))?;
                        values.fill(None);
                    }
                    ensure!(
                        previous.is_none_or(|pos| pos < current.pos),
                        "工作表单元格顺序有误"
                    );
                    previous = Some(current.pos);
                    values[index] = match current.value {
                        DataRef::Bool(value) => Some(u8::from(value).to_string()),
                        _ => cell_text(current, false, false).with_context(|| {
                            format!("第 {} 行第 {} 列的值无效", row + 1, column + 1)
                        })?,
                    };
                } else {
                    ensure!(
                        matches!(current.value, DataRef::Empty) && current.formula.is_none(),
                        "第 {} 行第 {} 列没有对应表头",
                        row + 1,
                        column + 1
                    );
                }
                cell = read_cell(&mut cells)?;
            }
            if let Some((row, _)) = previous {
                insert.row(row as usize + 1, values.iter().map(Option::as_deref))?;
            }
            insert.count
        };
        tx.commit().context("SQLite 导入提交未成功")?;
        Ok(count)
    }

    pub(super) fn export_excel(&self, table: &TableRef, path: &Path) -> Result<()> {
        let (names, mut query) = self.export_query(table)?;
        let mut cursor = query.query([])?;
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet_with_constant_memory()?;
        sheet.set_name("数据")?;
        sheet.set_freeze_panes(1, 0)?;
        sheet.set_formula_result_default("");
        let header = CellFormat::new().set_bold();
        let blank = CellFormat::new().set_align(FormatAlign::Left);
        for (column, name) in names.iter().enumerate() {
            sheet.write_string_with_format(0, column as u16, name, &header)?;
        }
        let mut row_index = 1;
        while let Some(row) = cursor.next()? {
            ensure!(
                row_index < ROW_LIMIT,
                "Excel 工作表最多容纳 1,048,575 行数据及一行表头，可改用 CSV 或 TSV"
            );
            for column in 0..names.len() {
                let index = column as u16;
                let cell = match export_value(row.get_ref(column)?)? {
                    // A fixed formula preserves an empty string distinctly from a blank cell.
                    Some(text) if text.is_empty() => sheet.write_formula(row_index, index, "=\"\""),
                    Some(text) => sheet.write_string(row_index, index, text),
                    // Keep the row even if all its fields are NULL.
                    None if column == 0 => sheet.write_blank(row_index, index, &blank),
                    None => continue,
                };
                cell.with_context(|| {
                    format!("无法写入 Excel 第 {} 行第 {} 列", row_index + 1, column + 1)
                })?;
            }
            row_index += 1;
        }
        let mut output = export_file(path)?;
        workbook
            .save_to_writer(output.as_file_mut())
            .context("无法写入 Excel 工作簿")?;
        output
            .persist(path)
            .context("无法保存导出的 Excel 工作簿")?;
        Ok(())
    }
}
