use super::{CatalogEditor, DatabaseConnection, NewTableDesign, TablePage, TableRef, mongodb};
use gpui_kit::{App, Pixels};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::ui::database) enum DatabasePage {
    #[default]
    Objects,
    Query(Option<usize>),
    Table(usize),
    NewTable(usize),
    NewCollection(usize),
    CatalogEditor(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CloseState {
    Ready,
    Unsaved,
    Blocked,
}

impl DatabaseConnection {
    pub(super) fn tab_close_state(&self, page: DatabasePage, cx: &App) -> CloseState {
        let tabs = &self.browse.tabs;
        let (blocked, unsaved) = match page {
            DatabasePage::Query(None) => (self.main.working(), false),
            DatabasePage::Query(Some(key)) => {
                let Some(pane) = self.query_tabs.get(&key) else {
                    return CloseState::Blocked;
                };
                (pane.working(), self.query_is_dirty(key, cx))
            }
            DatabasePage::Table(index) => {
                let Some(table) = tabs.tables.get(index) else {
                    return CloseState::Blocked;
                };
                (table.close_blocked(), table.design_dirty())
            }
            DatabasePage::NewTable(key) => {
                let Some(draft) = tabs.designs.get(&key) else {
                    return CloseState::Blocked;
                };
                (draft.saving, draft.edited(cx))
            }
            DatabasePage::NewCollection(key) => {
                let Some(draft) = tabs.new_collections.get(&key) else {
                    return CloseState::Blocked;
                };
                (draft.saving, draft.edited(cx))
            }
            DatabasePage::CatalogEditor(key) => {
                let Some(editor) = tabs.catalog_editors.get(&key) else {
                    return CloseState::Blocked;
                };
                (editor.busy, editor.dirty(cx))
            }
            DatabasePage::Objects => unreachable!(),
        };
        if blocked {
            CloseState::Blocked
        } else if unsaved {
            CloseState::Unsaved
        } else {
            CloseState::Ready
        }
    }
}

#[derive(Default)]
pub(in crate::ui::database) struct BrowserTabs {
    pub(in crate::ui::database) page: DatabasePage,
    pub(super) tables: Vec<TablePage>,
    pub(super) designs: BTreeMap<usize, NewTableDesign>,
    pub(super) design_column_widths: BTreeMap<(usize, usize), f32>,
    pub(super) design_column_resize_origin: Option<Pixels>,
    pub(super) new_collections: BTreeMap<usize, mongodb::NewCollectionDraft>,
    next_design: usize,
    pub(super) catalog_editors: BTreeMap<usize, CatalogEditor>,
    next_catalog_editor: usize,
}

impl BrowserTabs {
    pub(super) fn pages(&self) -> impl Iterator<Item = (u64, DatabasePage)> + '_ {
        self.tables
            .iter()
            .enumerate()
            .map(|(index, table)| (table.tab_order, DatabasePage::Table(index)))
            .chain(
                self.designs
                    .iter()
                    .map(|(&key, draft)| (draft.tab_order, DatabasePage::NewTable(key))),
            )
            .chain(
                self.new_collections
                    .iter()
                    .map(|(&key, draft)| (draft.tab_order, DatabasePage::NewCollection(key))),
            )
            .chain(
                self.catalog_editors
                    .iter()
                    .map(|(&key, editor)| (editor.tab_order, DatabasePage::CatalogEditor(key))),
            )
    }

    pub(super) fn pending(&self, cx: &App) -> bool {
        self.tables.iter().any(TablePage::pending)
            || self.designs.values().any(|d| d.edited(cx))
            || self.new_collections.values().any(|d| d.edited(cx))
            || self.catalog_editors.values().any(|editor| editor.dirty(cx))
    }

    pub(super) fn submitting(&self) -> bool {
        self.catalog_editors.values().any(|editor| editor.busy)
            || self.tables.iter().any(|table| table.edits.submitting())
    }

    pub(super) fn working(&self) -> bool {
        self.submitting() || self.tables.iter().any(|table| table.busy())
    }

    pub(super) fn open_table(&mut self, table: TablePage) {
        self.page = DatabasePage::Table(self.tables.len());
        self.tables.push(table);
    }

    pub(super) fn open_design(&mut self, draft: NewTableDesign) {
        let key = self.next_design;
        self.next_design += 1;
        self.designs.insert(key, draft);
        self.page = DatabasePage::NewTable(key);
    }

    pub(super) fn open_collection(&mut self, key: usize, draft: mongodb::NewCollectionDraft) {
        self.new_collections.insert(key, draft);
        self.page = DatabasePage::NewCollection(key);
    }

    pub(super) fn insert_editor(&mut self, editor: CatalogEditor) -> usize {
        let key = self.next_catalog_editor;
        self.next_catalog_editor += 1;
        self.catalog_editors.insert(key, editor);
        key
    }

    pub(in crate::ui::database) fn deactivate(&mut self, page: DatabasePage) -> bool {
        if self.page != page {
            return false;
        }
        self.page = DatabasePage::Objects;
        true
    }

    pub(super) fn remove_editor(&mut self, key: usize) -> bool {
        if self
            .catalog_editors
            .get(&key)
            .is_none_or(|editor| editor.busy)
        {
            return false;
        }
        self.catalog_editors.remove(&key);
        self.deactivate(DatabasePage::CatalogEditor(key));
        true
    }

    pub(super) fn remove_table_tab(&mut self, index: usize) {
        self.tables.remove(index);
        self.page = match self.page {
            DatabasePage::Table(active) if active == index => DatabasePage::Objects,
            DatabasePage::Table(active) if active > index => DatabasePage::Table(active - 1),
            other => other,
        };
    }

    pub(super) fn remove_database_tables(&mut self, database: &str) {
        for i in (0..self.tables.len()).rev() {
            if self.tables[i].object.database == database {
                self.remove_table_tab(i);
            }
        }
    }

    pub(super) fn remove_design(&mut self, key: usize) {
        self.designs.remove(&key);
        self.deactivate(DatabasePage::NewTable(key));
    }

    pub(super) fn remove_new_collection(&mut self, key: usize) {
        self.new_collections.remove(&key);
        self.deactivate(DatabasePage::NewCollection(key));
    }

    pub(super) fn table_index(&self, object: &TableRef) -> Option<usize> {
        self.tables.iter().position(|table| table.object == *object)
    }

    pub(super) fn table_by_token_mut(&mut self, token: u64) -> Option<&mut TablePage> {
        self.tables.iter_mut().find(|table| table.token == token)
    }

    pub(super) fn active_table(&self) -> Option<&TablePage> {
        self.tables.get(self.active_table_index()?)
    }

    pub(super) fn active_table_mut(&mut self) -> Option<&mut TablePage> {
        let index = self.active_table_index()?;
        self.tables.get_mut(index)
    }

    pub(super) fn active_table_index(&self) -> Option<usize> {
        if let DatabasePage::Table(index) = self.page {
            Some(index)
        } else {
            None
        }
    }
}
