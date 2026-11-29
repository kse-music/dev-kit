use crate::ui::database::browser::*;
pub(in crate::ui::database::browser) struct NewTableDesign {
    pub(in crate::ui::database::browser) database: String,
    pub(in crate::ui::database::browser) schema: Option<Entity<ChoiceState>>,
    initial_schema: Option<String>,
    pub(in crate::ui::database::browser) name: Entity<InputState>,
    pub(in crate::ui::database::browser) sheet: TableDesigner,
    pub(in crate::ui::database::browser) saving: bool,
    pub(in crate::ui::database::browser) error: Option<String>,
}

impl NewTableDesign {
    pub(in crate::ui::database::browser) fn schema(&self, cx: &App) -> Option<String> {
        self.schema
            .as_ref()?
            .read(cx)
            .selected_value()
            .map(ToString::to_string)
    }
    pub(in crate::ui::database::browser) fn edited(&self, cx: &App) -> bool {
        (!self.sheet.saved_table()
            && (!self.name.read(cx).value().is_empty() || self.schema(cx) != self.initial_schema))
            || self.sheet.dirty()
    }
    pub(in crate::ui::database::browser) fn table(&self, cx: &App) -> TableRef {
        TableRef {
            database: self.database.clone(),
            schema: self.schema(cx),
            name: self.name.read(cx).value().to_string(),
        }
    }
}

impl DatabaseConnection {
    pub(in crate::ui::database::browser) fn table_design_folder(
        &self,
        object: &Object,
    ) -> Option<Object> {
        if !self.main.connected || !self.profile.config.kind().has_table_designer() {
            return None;
        }
        if self.profile.config.kind() == DriverKind::Postgres
            && let Object::Database(_) = object
        {
            let node = Node::find(&self.browse.nodes, object)?;
            return node
                .children
                .iter()
                .any(|child| matches!(child.object, Object::Schema { .. }))
                .then(|| object.clone());
        }
        let (database, schema) = match object {
            Object::Database(db)
            | Object::Folder {
                database: db,
                section: Section::Tables,
            } => (db, None),
            Object::Schema { database, name } => (database, Some(name)),
            Object::PgFolder {
                database,
                schema,
                section: Section::Tables,
            } => (database, Some(schema)),
            Object::Table(table) => (&table.database, table.schema.as_ref()),
            _ => return None,
        };
        let folder = match schema {
            Some(name) => Object::Schema {
                database: database.clone(),
                name: name.clone(),
            },
            None => Object::Folder {
                database: database.clone(),
                section: Section::Tables,
            },
        };
        Node::find(&self.browse.nodes, &folder).map(|_| folder)
    }

    pub(in crate::ui::database::browser) fn new_table_item(
        view: &WeakEntity<Workbench>,
        id: String,
        generation: u64,
        folder: Object,
    ) -> PopupMenuItem {
        tree_menu_item(
            view,
            "新建表",
            assets::IconName::FilePlus,
            move |this, window, cx| {
                let Some(index) = this.database.connection_index(&id) else {
                    return;
                };
                let connection = &this.database.connections[index];
                if connection.generation == generation
                    && connection.table_design_folder(&folder).is_some()
                {
                    this.open_new_table(index, &folder, window, cx);
                }
            },
        )
    }
}

impl Workbench {
    pub(in crate::ui::database::browser) fn new_table_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        folder: Object,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        let mysql = connection.profile.config.kind() == DriverKind::Mysql;
        row.context_menu(move |menu, _, _| {
            let menu = menu.item(DatabaseConnection::new_table_item(
                &view,
                id.clone(),
                generation,
                folder.clone(),
            ));
            if mysql {
                let id = id.clone();
                let folder = folder.clone();
                menu.item(tree_menu_item(
                    &view,
                    "刷新",
                    assets::IconName::RefreshCw,
                    move |this, window, cx| {
                        this.load_database_catalog(id.clone(), Some(folder.clone()), window, cx)
                    },
                ))
            } else {
                menu
            }
        })
        .into_any_element()
    }

    fn open_new_table(
        &mut self,
        index: usize,
        folder: &Object,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (database, selected) = match folder {
            Object::Database(database) => (database, None),
            Object::Folder {
                database,
                section: Section::Tables,
            } => (database, None),
            Object::Schema { database, name } => (database, Some(name)),
            Object::PgFolder {
                database,
                schema,
                section: Section::Tables,
            } => (database, Some(schema)),
            _ => return,
        };
        let connection = &mut self.database.connections[index];
        let schema = (connection.profile.config.kind() == DriverKind::Postgres).then(|| {
            let schemas: Vec<SharedString> = Node::find(
                &connection.browse.nodes,
                &Object::Database(database.clone()),
            )
            .into_iter()
            .flat_map(|n| &n.children)
            .filter_map(|n| match &n.object {
                Object::Schema { name, .. } => Some(name.clone().into()),
                _ => None,
            })
            .collect();
            let preferred = selected.map_or("public", String::as_str);
            let chosen = schemas
                .iter()
                .position(|s| s.as_ref() == preferred)
                .or_else(|| (!schemas.is_empty()).then_some(0))
                .map(IndexPath::new);
            cx.new(|cx| SelectState::new(schemas, chosen, window, cx))
        });
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("表名"));
        let key = connection.browse.next_design;
        connection.browse.next_design += 1;
        connection.browse.designs.insert(
            key,
            NewTableDesign {
                database: database.clone(),
                initial_schema: schema
                    .as_ref()
                    .and_then(|s| s.read(cx).selected_value())
                    .map(ToString::to_string),
                schema,
                name,
                sheet: TableDesigner::new(None),
                saving: false,
                error: None,
            },
        );
        connection.browse.page = DatabasePage::NewTable(key);
        self.database.active = Some(connection.profile.id.clone());
        self.database.selected_group = None;
        self.database.focus(window, cx);
        cx.notify();
    }

    pub(in crate::ui::database::browser) fn close_table_page(
        &mut self,
        page: DatabasePage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let DatabasePage::Table(i) = page {
            self.close_database_table(i, cx);
            return;
        }
        if let DatabasePage::CatalogEditor(key) = page {
            self.close_catalog_editor(key, window, cx);
            return;
        }
        let DatabasePage::NewTable(key) = page else {
            return;
        };
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        let Some(draft) = connection.browse.designs.get(&key).filter(|d| !d.saving) else {
            return;
        };
        if !draft.edited(cx) {
            connection.browse.remove_design(key);
            cx.notify();
            return;
        }
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        let answer = dialogs::confirm(
            "放弃未保存的表设计？",
            "",
            Some("继续设计"),
            "放弃",
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await.unwrap_or(false) {
                let _ = view.update(cx, |this, cx| {
                    if let Some(i) = this.database.connection_index(&id) {
                        let c = &mut this.database.connections[i];
                        if c.generation == generation
                            && c.browse.designs.get(&key).is_some_and(|d| !d.saving)
                        {
                            c.browse.remove_design(key);
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
    }

    pub(in crate::ui) fn new_table_center(&self, key: usize, cx: &mut Context<Self>) -> AnyElement {
        self.table_designer_center(DatabasePage::NewTable(key), cx)
    }
}

impl ConnectionBrowser {
    fn remove_design(&mut self, key: usize) {
        self.designs.remove(&key);
        if self.page == DatabasePage::NewTable(key) {
            self.page = DatabasePage::Objects;
        }
    }
}
