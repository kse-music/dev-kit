use crate::ui::database::browser::*;
pub(in crate::ui::database::browser) struct NewTableDesign {
    pub(in crate::ui::database::browser) tab_order: u64,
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
        let kind = self.profile.config.kind();
        if !self.main.connected || !kind.has_table_designer() {
            return None;
        }
        if matches!(kind, DriverKind::Postgres | DriverKind::Oracle)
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
        Node::find(&self.browse.nodes, &folder)
            .filter(|n| kind != DriverKind::Oracle || !n.system)
            .map(|_| folder)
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
                this.database_actions()
                    .open_new_table(&id, generation, &folder, window, cx);
            },
        )
    }
}

impl DatabaseView<'_> {
    pub(in crate::ui::database::browser) fn new_table_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        folder: Object,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        row.context_menu(move |menu, _, cx| {
            let menu = menu.item(DatabaseConnection::new_table_item(
                &view,
                id.clone(),
                generation,
                folder.clone(),
            ));
            let Some(workbench) = view.upgrade() else {
                return menu;
            };
            let database = &workbench.read(cx).database;
            let Some(index) = database.connection_index(&id) else {
                return menu;
            };
            menu.item(
                database.connections[index].catalog_list_refresh_item(&view, Some(folder.clone())),
            )
        })
        .into_any_element()
    }
}

impl DatabaseActions<'_> {
    pub(in crate::ui::database::browser) fn open_new_table(
        &mut self,
        id: &str,
        generation: u64,
        folder: &Object,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if connection.generation != generation || connection.table_design_folder(folder).is_none() {
            return;
        }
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
        let kind = connection.profile.config.kind();
        let schema = (matches!(kind, DriverKind::Postgres | DriverKind::Oracle)).then(|| {
            let schemas: Vec<SharedString> = Node::find(
                &connection.browse.nodes,
                &Object::Database(database.clone()),
            )
            .into_iter()
            .flat_map(|n| &n.children)
            .filter(|n| connection.visible_node(n))
            .filter(|n| kind != DriverKind::Oracle || !n.system)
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
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr("表名")));
        let key = connection.browse.next_design;
        connection.browse.next_design += 1;
        connection.browse.designs.insert(
            key,
            NewTableDesign {
                tab_order: self.database.tabs.allocate(),
                database: database.clone(),
                initial_schema: schema
                    .as_ref()
                    .and_then(|s| s.read(cx).selected_value())
                    .map(ToString::to_string),
                schema,
                name,
                sheet: TableDesigner::new(None, kind),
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
}

impl DatabaseView<'_> {
    pub(in crate::ui) fn new_table_center(
        &self,
        key: usize,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        self.table_designer_center(DatabasePage::NewTable(key), cx)
    }
}

impl ConnectionBrowser {
    pub(in crate::ui::database::browser) fn remove_design(&mut self, key: usize) {
        self.designs.remove(&key);
        if self.page == DatabasePage::NewTable(key) {
            self.page = DatabasePage::Objects;
        }
    }
}
