use super::*;
use gpui_kit::component::WindowExt;

enum CatalogRefresh {
    Connection,
    Branch(Object),
    SavedQueries(Object),
}

impl DatabaseConnection {
    pub(super) fn catalog_refresh_node(&self, scope: Option<&Object>) -> Option<&Node> {
        let kind = self.profile.config.kind();
        let find = |object| self.browse.catalog.find(object);
        match scope {
            None if kind == DriverKind::Elasticsearch => {
                // Elasticsearch has a single virtual directory for its index list.
                find(&Object::Database("indices".into()))
                    .filter(|node| node.loaded || node.expanded)
            }
            Some(Object::Folder {
                database,
                section: Section::Collections | Section::Views,
            }) if kind == DriverKind::Mongodb => find(&Object::Database(database.clone())),
            Some(Object::Folder {
                database,
                section: Section::Keys,
            }) if kind == DriverKind::Redis => find(&Object::Database(database.clone())),
            Some(object) => find(object),
            None => None,
        }
    }

    fn catalog_refresh_target(&self, scope: Option<&Object>) -> Option<CatalogRefresh> {
        if !self.main.connected || self.browse.catalog.rename.is_some() {
            return None;
        }
        if let Some(
            folder @ (Object::Folder {
                section: Section::Queries,
                ..
            }
            | Object::PgFolder {
                section: Section::Queries,
                ..
            }),
        ) = scope
        {
            self.browse.catalog.find(folder)?;
            return Some(CatalogRefresh::SavedQueries(folder.clone()));
        }
        if self.browse.session.is_none() || self.browse.working() {
            return None;
        }

        let node = self.catalog_refresh_node(scope);
        if scope.is_none() && node.is_none() {
            return Some(CatalogRefresh::Connection);
        }
        let node = node?;
        if matches!(node.object, Object::Database(_)) && !(node.loaded || node.expanded) {
            return None;
        }
        node.object.request(self.profile.config.kind())?;
        Some(CatalogRefresh::Branch(node.object.clone()))
    }

    pub(super) fn can_refresh_catalog(&self, scope: Option<&Object>) -> bool {
        self.catalog_refresh_target(scope).is_some()
    }

    pub(super) fn catalog_refresh_item(
        &self,
        view: &WeakEntity<Workbench>,
        database: Option<&str>,
    ) -> PopupMenuItem {
        self.catalog_list_refresh_item(view, database.map(|name| Object::Database(name.into())))
    }

    pub(super) fn catalog_list_refresh_item(
        &self,
        view: &WeakEntity<Workbench>,
        scope: Option<Object>,
    ) -> PopupMenuItem {
        let id = self.profile.id.clone();
        let generation = self.generation;
        let enabled = self.can_refresh_catalog(scope.as_ref());
        tree_menu_item(
            view,
            "刷新",
            assets::IconName::RefreshCw,
            move |this, window, cx| {
                if let Some(index) = this.database.connection_index(&id)
                    && this.database.connections[index].generation == generation
                {
                    this.database_actions()
                        .refresh_catalog(index, scope.as_ref(), window, cx);
                }
            },
        )
        .disabled(!enabled)
    }
}

impl DatabaseActions<'_> {
    pub(in crate::ui) fn refresh_database_list(
        &mut self,
        _: &RefreshDatabase,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if self.database.form_open() || window.has_active_dialog(cx) {
            cx.propagate();
            return;
        }
        let Some(index) = self.database.index() else {
            cx.propagate();
            return;
        };
        let browse = &self.database.connections[index].browse;
        if self.database.sidebar.tree_focus.is_focused(window)
            || self.database.sidebar.connection_focus.is_focused(window)
            || browse.tabs.page == DatabasePage::Objects
        {
            self.refresh_current_catalog(window, cx);
        } else if browse
            .tabs
            .active_table()
            .is_some_and(|table| table.mode == TableMode::Data)
        {
            self.refresh_database_table(0, window, cx);
        } else {
            cx.propagate();
        }
    }

    pub(super) fn refresh_current_catalog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if let Some(index) = self.database.index() {
            let scope = self.database.connections[index]
                .browse
                .catalog
                .selected
                .clone();
            self.refresh_catalog(index, scope.as_ref(), window, cx);
        }
    }

    pub(super) fn refresh_catalog(
        &mut self,
        index: usize,
        scope: Option<&Object>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let connection = &mut self.database.connections[index];
        let Some(target) = connection.catalog_refresh_target(scope) else {
            return;
        };
        let id = connection.profile.id.clone();
        match target {
            CatalogRefresh::Connection => self.load_database_catalog(id, None, window, cx),
            CatalogRefresh::Branch(branch) => {
                if connection.profile.config.kind() == DriverKind::Redis
                    && let Object::Database(database) = &branch
                {
                    self.refresh_redis_database_key_count(&id, database, window, cx);
                }
                self.load_database_catalog(id, Some(branch), window, cx);
            }
            CatalogRefresh::SavedQueries(folder) => {
                let children = connection.saved_query_nodes(&folder);
                if let Some(node) = connection.browse.catalog.find_mut(&folder) {
                    node.children = children;
                    connection.browse.catalog.retain_catalog_selection();
                    cx.notify();
                }
            }
        }
    }
}
