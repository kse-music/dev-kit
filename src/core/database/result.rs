use futures::channel::oneshot;
use std::{mem::size_of, time::Duration};

pub const ROW_LIMIT: usize = 1000;
const PREVIEW_ROWS: usize = 64;
const PREVIEW_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Cell {
    Null,
    Text(String),
    Binary(Vec<u8>),
}
impl Cell {
    pub fn text(&self) -> String {
        match self {
            Self::Null => "NULL".into(),
            Self::Text(value) => value.clone(),
            Self::Binary(value) => format!("0x{}", hex::encode(value)),
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct ResultSet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    pub row_count: u64,
    pub affected_rows: Option<u64>,
    pub last_insert_id: Option<u64>,
}
impl ResultSet {
    pub(super) fn push(&mut self, row: Vec<Cell>) {
        self.row_count += 1;
        if self.rows.len() < ROW_LIMIT {
            self.rows.push(row);
        }
    }
    pub fn truncated(&self) -> bool {
        self.row_count > self.rows.len() as u64
    }
    pub fn tsv(&self) -> String {
        self.to_tsv(true, true)
    }
    pub fn to_tsv(&self, headings: bool, values: bool) -> String {
        let quote = |value: &str| {
            if value.contains(['\t', '\r', '\n', '"']) {
                format!("\"{}\"", value.replace('"', "\"\""))
            } else {
                value.to_string()
            }
        };
        let mut lines = Vec::new();
        if headings {
            lines.push(
                self.columns
                    .iter()
                    .map(|s| quote(s))
                    .collect::<Vec<_>>()
                    .join("\t"),
            );
        }
        if values {
            for row in &self.rows {
                lines.push(
                    row.iter()
                        .map(|cell| quote(&cell.text()))
                        .collect::<Vec<_>>()
                        .join("\t"),
                );
            }
        }
        lines.join("\r\n")
    }
}

#[derive(Default)]
pub(super) struct QueryPreview(pub(super) Option<oneshot::Sender<ResultSet>>);

impl QueryPreview {
    pub(super) fn observe(&mut self, result: &ResultSet) {
        if result.rows.len() != PREVIEW_ROWS || result.columns.is_empty() {
            return;
        }
        let Some(sender) = self.0.take() else { return };
        let mut bytes = result
            .columns
            .iter()
            .map(|name| size_of::<String>() + name.len())
            .sum::<usize>();
        let mut rows = 0;
        for row in &result.rows {
            bytes = bytes.saturating_add(size_of::<Vec<Cell>>());
            for cell in row {
                let payload = match cell {
                    Cell::Text(text) => text.len(),
                    Cell::Binary(data) => data.len(),
                    Cell::Null => 0,
                };
                bytes = bytes
                    .saturating_add(size_of::<Cell>())
                    .saturating_add(payload);
                if bytes > PREVIEW_BYTES {
                    break;
                }
            }
            if bytes > PREVIEW_BYTES {
                break;
            }
            rows += 1;
        }
        if rows != 0 {
            let _ = sender.send(ResultSet {
                columns: result.columns.clone(),
                rows: result.rows[..rows].to_vec(),
                row_count: rows as u64,
                ..Default::default()
            });
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Execution {
    pub results: Vec<ResultSet>,
    pub plan_json: Option<Result<String, String>>,
    pub error: Option<String>,
    pub elapsed: Duration,
    pub cancelled: bool,
    pub disconnected: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn result_copy_preserves_null_empty_binary_and_delimiters() {
        let result = ResultSet {
            columns: vec!["a".into(), "b".into(), "c".into(), "d".into()],
            rows: vec![vec![
                Cell::Null,
                Cell::Text("".into()),
                Cell::Binary(vec![0, 255]),
                Cell::Text("中文\t\"值\"\n".into()),
            ]],
            row_count: 1,
            ..Default::default()
        };
        assert_eq!(
            result.tsv(),
            "a\tb\tc\td\r\nNULL\t\t0x00ff\t\"中文\t\"\"值\"\"\n\""
        );
    }
    #[test]
    fn result_row_limit_keeps_true_count() {
        let mut result = ResultSet::default();
        for _ in 0..ROW_LIMIT + 5 {
            result.push(vec![Cell::Text("value".into())]);
        }
        assert_eq!(result.rows.len(), ROW_LIMIT);
        assert_eq!(result.row_count, (ROW_LIMIT + 5) as u64);
        assert!(result.truncated());
    }

    #[test]
    fn query_preview_can_bound_large_cells_without_changing_full_result() {
        let (sender, mut receiver) = oneshot::channel();
        let mut preview = QueryPreview(Some(sender));
        let mut result = ResultSet {
            columns: vec!["binary".into()],
            ..Default::default()
        };
        for _ in 0..PREVIEW_ROWS {
            result.push(vec![Cell::Binary(vec![42; 32 * 1024])]);
        }
        preview.observe(&result);
        let displayed = receiver.try_recv().unwrap().unwrap();
        assert!((1..PREVIEW_ROWS).contains(&displayed.rows.len()));
        assert_eq!(displayed.rows, result.rows[..displayed.rows.len()]);
        assert_eq!(result.row_count, PREVIEW_ROWS as u64);
        assert_eq!(result.rows.len(), PREVIEW_ROWS);
        assert!(preview.0.is_none());
    }
}
