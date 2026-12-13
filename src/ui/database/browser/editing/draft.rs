use anyhow::Context as _;
use devkit::database::{
    Cell, DriverKind, ResultSet,
    catalog::edit::{EditMetadata, EditValue, RowChange},
};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct DraftRow {
    pub(super) original: Option<Vec<Cell>>,
    pub(super) values: Vec<EditValue>,
    pub(super) deleted: bool,
}
impl DraftRow {
    pub(super) fn modified(&self) -> bool {
        self.deleted
            || self.original.as_ref().is_none_or(|original| {
                self.values.iter().zip(original).any(
                    |(value, original)| !matches!(value,EditValue::Value(cell) if cell == original),
                )
            })
    }

    pub(super) fn change(&self) -> Option<RowChange> {
        match &self.original {
            Some(original) if self.deleted => Some(RowChange::Delete {
                original: original.clone(),
            }),
            Some(original) if self.modified() => Some(RowChange::Update {
                original: original.clone(),
                values: self.values.clone(),
            }),
            None => Some(RowChange::Insert {
                values: self.values.clone(),
            }),
            _ => None,
        }
    }
}
pub struct TableDraft {
    pub metadata: EditMetadata,
    pub(super) rows: Vec<DraftRow>,
    pub kind: DriverKind,
}
impl TableDraft {
    pub fn new(kind: DriverKind, data: &ResultSet, metadata: EditMetadata) -> Self {
        Self {
            metadata,
            kind,
            rows: data
                .rows
                .iter()
                .map(|row| DraftRow {
                    original: Some(row.clone()),
                    values: row.iter().cloned().map(EditValue::Value).collect(),
                    deleted: false,
                })
                .collect(),
        }
    }
    pub(super) fn columns(&self) -> Vec<String> {
        self.metadata
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect()
    }

    pub(super) fn stage_sql_cell(&mut self, row: usize, column: usize, value: Cell) -> bool {
        if !self.kind.is_sql()
            || !self.editable(row, column)
            || (self.metadata.columns[column].binary && !matches!(value, Cell::Null))
        {
            return false;
        }
        self.rows[row].values[column] = EditValue::Value(value);
        true
    }

    pub(super) fn stage_record(&mut self, row: Option<usize>, values: Vec<EditValue>) -> usize {
        if let Some(row) = row {
            self.rows[row].values = values;
            row
        } else {
            let row = self.rows.len();
            self.rows.push(DraftRow {
                original: None,
                values,
                deleted: false,
            });
            row
        }
    }

    pub(super) fn toggle_delete(&mut self, row: usize) -> bool {
        if !self.can_delete(row) {
            return false;
        }
        if self.rows[row].original.is_none() {
            self.rows.remove(row);
        } else {
            self.rows[row].deleted = !self.rows[row].deleted;
        }
        true
    }

    pub fn changes(&self) -> Vec<RowChange> {
        self.rows.iter().filter_map(DraftRow::change).collect()
    }

    pub fn restore_pending(&mut self, previous: &Self) -> anyhow::Result<()> {
        if !previous.pending() {
            return Ok(());
        }
        let keys = &self.metadata.primary_key;
        anyhow::ensure!(
            keys == &previous.metadata.primary_key
                && self
                    .metadata
                    .columns
                    .iter()
                    .map(|col| &col.name)
                    .eq(previous.metadata.columns.iter().map(|col| &col.name)),
            "数据结构已变化，暂存改动仍保留在当前页"
        );
        #[derive(serde::Deserialize)]
        struct MongoId {
            #[serde(rename = "_id")]
            id: Value,
        }
        let mongo_id = |row: &[Cell]| {
            let Cell::Text(document) = row.first()? else {
                return None;
            };
            Some(
                serde_json::from_str::<MongoId>(document)
                    .ok()?
                    .id
                    .to_string(),
            )
        };
        let mongo_indices: std::collections::HashMap<_, _> = if self.kind == DriverKind::Mongodb {
            self.rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| Some((mongo_id(row.original.as_deref()?)?, index)))
                .collect()
        } else {
            Default::default()
        };
        for draft in previous.rows.iter().filter(|row| row.modified()) {
            let existing = draft.original.as_ref().and_then(|original| {
                if self.kind == DriverKind::Mongodb {
                    mongo_indices.get(&mongo_id(original)?).copied()
                } else {
                    self.rows.iter().position(|row| {
                        row.original.as_ref().is_some_and(|loaded| {
                            keys.iter().all(|&key| loaded[key] == original[key])
                        })
                    })
                }
            });
            if let Some(index) = existing {
                self.rows[index] = draft.clone();
            } else {
                self.rows.push(draft.clone());
            }
        }
        Ok(())
    }
    pub fn pending(&self) -> bool {
        self.rows.iter().any(DraftRow::modified)
    }
    pub fn marks(&self) -> Vec<u8> {
        self.rows
            .iter()
            .map(|row| {
                if row.deleted {
                    3
                } else if row.original.is_none() {
                    1
                } else if row.modified() {
                    2
                } else {
                    0
                }
            })
            .collect()
    }
    pub fn display(&self) -> ResultSet {
        let visible = self
            .metadata
            .columns
            .len()
            .saturating_sub(self.metadata.hidden_columns);
        ResultSet {
            columns: self
                .metadata
                .columns
                .iter()
                .take(visible)
                .map(|column| column.name.clone())
                .collect(),
            rows: self
                .rows
                .iter()
                .map(|row| {
                    row.values
                        .iter()
                        .take(visible)
                        .map(|value| match value {
                            EditValue::Default => Cell::Text(
                                if self.kind.is_sql() {
                                    "DEFAULT"
                                } else {
                                    "自动"
                                }
                                .into(),
                            ),
                            EditValue::Value(value) => value.clone(),
                        })
                        .collect()
                })
                .collect(),
            row_count: self.rows.len() as u64,
            ..Default::default()
        }
    }
    pub fn default_cells(&self) -> BTreeSet<(usize, usize)> {
        self.rows
            .iter()
            .enumerate()
            .flat_map(|(row, draft)| {
                draft
                    .values
                    .iter()
                    .enumerate()
                    .filter_map(move |(column, value)| {
                        matches!(value, EditValue::Default).then_some((row, column))
                    })
            })
            .collect()
    }
    pub fn mongo_document(&self, row: usize) -> Option<&str> {
        if self.kind == DriverKind::Mongodb
            && let EditValue::Value(Cell::Text(document)) = self.rows.get(row)?.values.first()?
        {
            Some(document)
        } else {
            None
        }
    }
    pub fn is_deleted(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|row| row.deleted)
    }

    pub fn editable(&self, row: usize, column: usize) -> bool {
        self.can_delete(row)
            && !self.is_deleted(row)
            && (self.rows[row].original.is_none()
                || !self.metadata.immutable_columns.contains(&column))
            && self
                .metadata
                .columns
                .get(column)
                .is_some_and(|column| !column.generated)
    }

    pub fn can_delete(&self, row: usize) -> bool {
        self.metadata.read_only_reason.is_none()
            && self.rows.get(row).is_some_and(|row| {
                row.original
                    .as_deref()
                    .is_none_or(|original| self.metadata.has_row_key(original))
            })
    }

    pub fn copy_values(&self, row: usize) -> Option<(&[EditValue], Option<&[Cell]>)> {
        let row = self.rows.get(row)?;
        Some((&row.values, row.original.as_deref()))
    }

    pub fn paste_sql_rows(
        &mut self,
        start: Option<usize>,
        columns: &[usize],
        rows: Vec<Vec<EditValue>>,
    ) -> anyhow::Result<usize> {
        use anyhow::ensure;
        ensure!(
            self.kind.is_sql() && self.metadata.read_only_reason.is_none(),
            "表只读"
        );
        let count = rows.len();
        let mut staged = Vec::with_capacity(count);
        for (offset, row) in rows.into_iter().enumerate() {
            let target = if let Some(start) = start {
                let index = start + offset;
                let target = self
                    .rows
                    .get(index)
                    .context("剪贴板记录超出当前页，请翻页或选择粘贴为新记录")?;
                ensure!(
                    self.can_delete(index) && !target.deleted,
                    "第 {} 行不可修改",
                    index + 1
                );
                Some(target)
            } else {
                None
            };
            let mut values = target.map_or_else(
                || vec![EditValue::Default; self.metadata.columns.len()],
                |row| row.values.clone(),
            );
            let mut applied = false;
            for (&column, value) in columns.iter().zip(row) {
                if !self.metadata.columns[column].generated
                    && (target.is_none()
                        || (!self.metadata.primary_key.contains(&column)
                            && !self.metadata.immutable_columns.contains(&column)))
                {
                    values[column] = value;
                    applied = true;
                }
            }
            ensure!(applied, "剪贴板没有可粘贴的列");
            staged.push(values);
        }
        if let Some(start) = start {
            for (row, values) in self.rows[start..].iter_mut().zip(staged) {
                row.values = values;
            }
        } else {
            self.rows.extend(staged.into_iter().map(|values| DraftRow {
                original: None,
                values,
                deleted: false,
            }));
        }
        Ok(count)
    }
}
