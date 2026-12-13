use super::*;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct RowClipboard {
    devkit_row_version: u8,
    columns: Vec<String>,
    values: Vec<EditValue>,
}

impl RowClipboard {
    pub(super) fn new(columns: Vec<String>, values: Vec<EditValue>) -> Self {
        Self {
            devkit_row_version: 1,
            columns,
            values,
        }
    }
}

pub(super) fn copy_item(label: &str, text: String, row: Option<RowClipboard>) -> PopupMenuItem {
    PopupMenuItem::new(label.to_owned()).on_click(move |_, _, cx| {
        cx.write_to_clipboard(if let Some(row) = &row {
            ClipboardItem::new_string_with_json_metadata(text.clone(), row)
        } else {
            ClipboardItem::new_string(text.clone())
        });
    })
}

impl DatabaseActions<'_> {
    pub(super) fn paste_table_rows(
        &mut self,
        token: u64,
        start: Option<usize>,
        cx: &mut Context<Workbench>,
    ) {
        let Some((_, table)) = self.database.active_data_page(token) else {
            return;
        };
        if table.busy || table.uncertain || table.editor.is_some() {
            return;
        }
        let Some(clipboard) = cx.read_from_clipboard() else {
            return;
        };
        let grid = table.grid.read(cx).delegate();
        let visible = (0..grid.columns_count(cx))
            .map(|i| grid.source_column(i))
            .collect::<Vec<_>>();
        let table = self.database.active_database_table_mut().unwrap();
        let Some(draft) = &mut table.draft else {
            return;
        };
        let parsed = clipboard_rows(&clipboard, &visible, draft, start.unwrap_or(0));
        match parsed.and_then(|(columns, rows)| draft.paste_sql_rows(start, &columns, rows)) {
            Ok(count) => {
                table.error = None;
                table.notice = Some(format!("已暂存粘贴的 {count} 行记录"));
                table.refresh_grid(cx);
            }
            Err(error) => table.error = Some(format!("无法粘贴记录：{error:#}")),
        }
        cx.notify();
    }
}

fn clipboard_rows(
    clipboard: &ClipboardItem,
    visible: &[usize],
    draft: &TableDraft,
    start: usize,
) -> Result<(Vec<usize>, Vec<Vec<EditValue>>)> {
    if let Some(row) = clipboard
        .metadata()
        .and_then(|metadata| serde_json::from_str::<RowClipboard>(metadata).ok())
        .filter(|row| row.devkit_row_version == 1)
    {
        ensure!(
            !row.columns.is_empty() && row.columns.len() == row.values.len(),
            "剪贴板记录格式无效"
        );
        let columns = row
            .columns
            .iter()
            .map(|name| {
                draft
                    .metadata
                    .columns
                    .iter()
                    .position(|column| &column.name == name)
                    .with_context(|| format!("目标表缺少列 {name}"))
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            columns
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                == columns.len(),
            "剪贴板列名重复"
        );
        return Ok((columns, vec![row.values]));
    }
    let text = clipboard.text().context("剪贴板没有文本记录")?;
    ensure!(!visible.is_empty(), "表没有可见列");
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b'\t')
        .has_headers(false)
        .flexible(true)
        .from_reader(text.trim_start_matches('\u{feff}').as_bytes());
    let mut rows = Vec::new();
    for record in reader.records() {
        ensure!(
            rows.len() < devkit::database::ROW_LIMIT,
            "一次最多粘贴 {} 行",
            devkit::database::ROW_LIMIT
        );
        let record = record.context("制表符记录格式无效")?;
        ensure!(
            record.len() == visible.len(),
            "第 {} 行有 {} 列，当前表有 {} 个可见列",
            rows.len() + 1,
            record.len(),
            visible.len()
        );
        let old = draft
            .copy_values(start + rows.len())
            .map(|(values, _)| values);
        let values = visible
            .iter()
            .zip(record.iter())
            .map(|(&index, value)| {
                let binary = draft.metadata.columns[index].binary
                    || old.is_some_and(|values| {
                        matches!(values[index], EditValue::Value(Cell::Binary(_)))
                    });
                let cell = if value == "\\N" {
                    Cell::Null
                } else if binary {
                    Cell::Binary(
                        hex::decode(
                            value
                                .strip_prefix("0x")
                                .or_else(|| value.strip_prefix("\\x"))
                                .context("二进制列的值须以 0x 或 \\x 开头")?,
                        )
                        .context("二进制列需要完整的十六进制字节")?,
                    )
                } else {
                    Cell::Text(value.to_owned())
                };
                Ok(EditValue::Value(cell))
            })
            .collect::<Result<Vec<_>>>()?;
        rows.push(values);
    }
    ensure!(!rows.is_empty(), "剪贴板没有记录");
    Ok((visible.to_vec(), rows))
}
