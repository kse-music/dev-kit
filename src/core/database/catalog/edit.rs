use crate::database::{Cell, ResultSet};
use anyhow::{Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EditValue {
    Default,
    Value(Cell),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowChange {
    Insert {
        values: Vec<EditValue>,
    },
    Update {
        original: Vec<Cell>,
        values: Vec<EditValue>,
    },
    Delete {
        original: Vec<Cell>,
    },
}
#[derive(Clone, Debug)]
pub struct EditColumn {
    pub name: String,
    pub generated: bool,
    pub binary: bool,
    pub json_type: Option<&'static str>,
}
#[derive(Clone, Debug, Default)]
pub struct EditMetadata {
    pub columns: Vec<EditColumn>,
    pub primary_key: Vec<usize>,
    pub integer_key_column: Option<usize>,
    pub read_only_reason: Option<String>,
    pub hidden_columns: usize,
    pub immutable_columns: Vec<usize>,
}
#[derive(Clone, Debug)]
pub enum CommitOutcome {
    Committed { rows: usize },
    Rejected { message: String },
    Partial { rows: usize, message: String },
    Unknown { message: String },
}
impl EditMetadata {
    pub fn has_row_key(&self, original: &[Cell]) -> bool {
        !self.primary_key.is_empty()
            && self.primary_key.iter().all(|&index| {
                original
                    .get(index)
                    .is_some_and(|value| !matches!(value, Cell::Null))
            })
    }

    pub(crate) fn validate(&self, columns: &[String], changes: &[RowChange]) -> Result<()> {
        ensure!(
            self.read_only_reason.is_none(),
            "{}",
            self.read_only_reason.as_deref().unwrap_or("表只读")
        );
        ensure!(
            columns
                .iter()
                .eq(self.columns.iter().map(|column| &column.name)),
            "表结构已改变，请撤销暂存并刷新后重试"
        );
        ensure!(!changes.is_empty(), "没有需要提交的改动");
        for change in changes {
            let (original, values) = match change {
                RowChange::Insert { values } => (None, Some(values)),
                RowChange::Update { original, values } => (Some(original), Some(values)),
                RowChange::Delete { original } => (Some(original), None),
            };
            if let Some(original) = original {
                ensure!(!self.primary_key.is_empty(), "无主键表不能安全修改或删除行");
                ensure!(original.len() == columns.len(), "原始行与表结构不匹配");
                ensure!(self.has_row_key(original), "主键值缺失");
            }
            if let Some(values) = values {
                ensure!(values.len() == columns.len(), "编辑行与表结构不匹配");
                if let Some(original) = original {
                    ensure!(
                        self.immutable_columns.iter().all(
                            |&index| values[index] == EditValue::Value(original[index].clone())
                        ),
                        "已有记录的标识不能修改"
                    );
                }
                for (index, column) in self.columns.iter().enumerate() {
                    if column.generated {
                        ensure!(
                            match original {
                                Some(original) =>
                                    values[index] == EditValue::Value(original[index].clone()),
                                None => values[index] == EditValue::Default,
                            },
                            "生成字段 {} 不能编辑",
                            column.name
                        );
                    }
                }
            }
        }
        Ok(())
    }
    pub(in crate::database) fn changed(&self, change: &RowChange) -> Vec<(usize, EditValue)> {
        match change {
            RowChange::Delete { .. } => Vec::new(),
            RowChange::Insert { values } => values
                .iter()
                .enumerate()
                .filter(|(index, value)| {
                    !self.columns[*index].generated && **value != EditValue::Default
                })
                .map(|(index, value)| (index, value.clone()))
                .collect(),
            RowChange::Update { original, values } => values
                .iter()
                .enumerate()
                .filter(|(index, value)| {
                    !self.columns[*index].generated
                        && **value != EditValue::Value(original[*index].clone())
                })
                .map(|(index, value)| (index, value.clone()))
                .collect(),
        }
    }
}
pub(in crate::database) fn metadata(
    columns: ResultSet,
    keys: Vec<String>,
    reason: Option<String>,
) -> EditMetadata {
    let integer_key_column = if keys.len() == 1 {
        columns.rows.iter().position(|row| {
            row[0].text() == keys[0] && row.get(4).is_some_and(|value| value.text() == "YES")
        })
    } else {
        None
    };
    let columns: Vec<_> = columns
        .rows
        .into_iter()
        .map(|row| EditColumn {
            name: row[0].text(),
            generated: row[1].text() == "YES",
            binary: row[2].text() == "YES",
            json_type: match row.get(3).map(Cell::text).as_deref() {
                Some("json") => Some("json"),
                Some("jsonb") => Some("jsonb"),
                _ => None,
            },
        })
        .collect();
    let primary_key = keys
        .iter()
        .filter_map(|name| columns.iter().position(|column| &column.name == name))
        .collect();
    EditMetadata {
        columns,
        primary_key,
        integer_key_column,
        read_only_reason: reason,
        ..Default::default()
    }
}

pub(in crate::database) fn rejected(error: anyhow::Error) -> CommitOutcome {
    CommitOutcome::Rejected {
        message: format!("{error:#}"),
    }
}
