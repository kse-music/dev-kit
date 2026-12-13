use anyhow::{Context, Result};
use devkit::database::SqlDraft;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct QueryDrafts {
    pub(super) current: BTreeMap<usize, SqlDraft>,
    pub(super) saved: BTreeMap<usize, SqlDraft>,
    next_id: usize,
}

impl QueryDrafts {
    pub(super) fn new(records: Vec<SqlDraft>) -> Self {
        let saved: BTreeMap<_, _> = records
            .into_iter()
            .map(|record| (record.id, record))
            .collect();
        Self {
            next_id: saved.last_key_value().map_or(0, |(&id, _)| id + 1),
            current: saved.clone(),
            saved,
        }
    }

    pub(super) fn insert(&mut self, mut draft: SqlDraft) -> usize {
        draft.id = self.next_id;
        while draft.name.is_none()
            && self.current.values().any(|other| {
                other.same_scope(&draft) && other.display_name() == draft.display_name()
            })
        {
            draft.id += 1;
        }
        let id = draft.id;
        self.next_id = id + 1;
        self.current.insert(id, draft);
        id
    }

    pub(super) fn is_dirty(&self, id: usize, text: &str) -> bool {
        self.saved.get(&id).map_or(!text.is_empty(), |saved| {
            saved.command != text || !saved.same_scope(&self.current[&id])
        })
    }

    pub(super) fn capture(&self, id: usize, name: String, command: String) -> Result<SqlDraft> {
        let draft = self.current.get(&id).context("查询已关闭")?;
        Ok(SqlDraft {
            id,
            name: Some(name),
            database: draft.database.clone(),
            schema: draft.schema.clone(),
            command,
            modified_at: Some(chrono::Utc::now()),
        })
    }

    pub(super) fn rename(&self, id: usize, name: String) -> Result<SqlDraft> {
        let saved = self.saved.get(&id).context("查询已删除")?;
        Ok(SqlDraft {
            name: Some(name),
            ..saved.clone()
        })
    }

    pub(super) fn apply(&mut self, record: SqlDraft) -> Option<SqlDraft> {
        // The editor may have changed text or scope since this save started.
        if let Some(draft) = self.current.get_mut(&record.id) {
            draft.name.clone_from(&record.name);
            draft.modified_at = record.modified_at;
        } else {
            self.current.insert(record.id, record.clone());
        }
        self.saved.insert(record.id, record)
    }

    pub(super) fn discard(&mut self, id: usize) {
        if let Some(saved) = self.saved.get(&id) {
            self.current.insert(id, saved.clone());
        } else {
            self.current.remove(&id);
        }
    }

    pub(super) fn discard_all(&mut self) {
        self.current.clone_from(&self.saved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_applies_the_click_snapshot_without_replacing_new_edits() {
        let mut queries = QueryDrafts::default();
        let id = queries.insert(SqlDraft {
            database: "main".into(),
            ..Default::default()
        });
        let captured = queries
            .capture(id, "report".into(), "SELECT 1".into())
            .unwrap();
        let draft = queries.current.get_mut(&id).unwrap();
        draft.command = "SELECT 2".into();
        draft.database = "other".into();
        queries.apply(captured);
        assert_eq!(queries.saved[&id].command, "SELECT 1");
        assert_eq!(queries.current[&id].command, "SELECT 2");
        assert_eq!(queries.current[&id].database, "other");
        assert!(queries.is_dirty(id, "SELECT 1"));
        queries.discard(id);
        assert!(!queries.is_dirty(id, "SELECT 1"));
        assert_eq!(queries.current[&id].database, "main");
    }

    #[test]
    fn rename_only_changes_the_saved_name() {
        let mut queries = QueryDrafts::new(vec![SqlDraft {
            id: 7,
            name: Some("before".into()),
            command: "SELECT 1".into(),
            ..Default::default()
        }]);
        queries.current.get_mut(&7).unwrap().command = "SELECT 2".into();
        let renamed = queries.rename(7, "after".into()).unwrap();
        assert_eq!(queries.saved[&7].display_name(), "before");
        queries.apply(renamed);
        assert_eq!(queries.saved[&7].display_name(), "after");
        assert_eq!(queries.saved[&7].command, "SELECT 1");
        assert!(queries.is_dirty(7, &queries.current[&7].command));
        assert!(queries.rename(8, "unknown".into()).is_err());
        assert_eq!(queries.insert(SqlDraft::default()), 8);
    }
}
