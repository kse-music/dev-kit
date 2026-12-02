use std::time::Duration;

pub const ROW_LIMIT: usize = 1000;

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
}
