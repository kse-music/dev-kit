use super::*;

#[derive(Clone, Default)]
pub(super) struct RedisFilter {
    pattern: String,
    kind: Option<String>,
}

impl RedisFilter {
    pub(super) fn request(&self, table: &TableRef, page: u64) -> BrowseRequest {
        if self.pattern.is_empty() && self.kind.is_none() {
            BrowseRequest::Data {
                table: table.clone(),
                page,
            }
        } else {
            BrowseRequest::RedisScan {
                table: table.clone(),
                page,
                pattern: self.pattern.clone(),
                kind: self.kind.clone(),
            }
        }
    }
}

pub(super) struct RedisFilterControls {
    pattern: Entity<InputState>,
    kind: Entity<ChoiceState>,
    pub(super) applied: RedisFilter,
}

impl RedisFilterControls {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let pattern =
            cx.new(|cx| InputState::new(window, cx).placeholder("键名通配符，例如 session:*"));
        let kind = cx.new(|cx| {
            let names = [
                "全部类型",
                "string",
                "list",
                "hash",
                "set",
                "zset",
                "stream",
            ];
            SelectState::new(
                names.map(SharedString::from).to_vec(),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        Self {
            pattern,
            kind,
            applied: RedisFilter::default(),
        }
    }

    fn read(&self, cx: &App) -> RedisFilter {
        RedisFilter {
            pattern: self.pattern.read(cx).value().to_string(),
            kind: self
                .kind
                .read(cx)
                .selected_value()
                .filter(|kind| kind.as_ref() != "全部类型")
                .map(ToString::to_string),
        }
    }
}

impl DatabaseConnection {
    pub(super) fn redis_sections(&self, database: &str, keys: Vec<Node>) -> Vec<Node> {
        [
            (Section::Keys, keys),
            (Section::Queries, self.query_nodes(database)),
        ]
        .into_iter()
        .map(|(section, children)| {
            let mut node = Node::new(Object::Folder {
                database: database.into(),
                section,
            });
            node.loaded = true;
            node.children = children;
            node
        })
        .collect()
    }

    pub(super) fn redis_database_menu(
        &self,
        view: &WeakEntity<Workbench>,
        database: &str,
        menu: PopupMenu,
        open: bool,
        loading: bool,
    ) -> PopupMenu {
        let target = TableTarget::new(
            self,
            &TableRef {
                database: database.into(),
                schema: None,
                name: "keys".into(),
            },
        );
        let open_keys = target.clone();
        let refresh = target.clone();
        menu.separator()
            .item(
                tree_menu_item(
                    view,
                    "打开键列表",
                    assets::IconName::KeyRound,
                    move |this, window, cx| {
                        this.open_redis_keys(&open_keys, window, cx);
                    },
                )
                .disabled(loading),
            )
            .item(self.new_query_item(view, database))
            .item(
                tree_menu_item(
                    view,
                    "刷新",
                    assets::IconName::RefreshCw,
                    move |this, window, cx| {
                        if refresh.connection(this).is_some() {
                            this.load_database_catalog(
                                refresh.connection.clone(),
                                Some(Object::Database(refresh.table.database.clone())),
                                window,
                                cx,
                            );
                        }
                    },
                )
                .disabled(open || loading),
            )
    }
}

impl Workbench {
    pub(super) fn redis_keys_folder_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        object: &Object,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Object::Folder { database, .. } = object else {
            return row.into_any_element();
        };
        let target = TableTarget::new(
            connection,
            &TableRef {
                database: database.clone(),
                schema: None,
                name: "keys".into(),
            },
        );
        let view = cx.entity().downgrade();
        row.context_menu(move |menu, _, _| {
            let target = target.clone();
            menu.item(tree_menu_item(
                &view,
                "打开键列表",
                assets::IconName::KeyRound,
                move |this, window, cx| {
                    this.open_redis_keys(&target, window, cx);
                },
            ))
        })
        .into_any_element()
    }

    fn open_redis_keys(
        &mut self,
        target: &TableTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target.connection(self).is_none() {
            return;
        }
        self.database.select_connection(&target.connection);
        self.open_database_table(target.connection.clone(), target.table.clone(), window, cx);
    }

    pub(super) fn redis_filter_bar(
        &self,
        table: &TablePage,
        controls: &RedisFilterControls,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let token = table.token;
        let disabled = table.busy || table.data_pending();
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .child(
                div()
                    .w(px(128.))
                    .child(Select::new(&controls.kind).small().disabled(disabled)),
            )
            .child(
                div()
                    .w(px(260.))
                    .child(Input::new(&controls.pattern).small().disabled(disabled)),
            )
            .child(
                Button::new("redis-apply-filter")
                    .small()
                    .label("筛选键")
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some((connection, table)) = this.redis_active_table(token) else {
                            return;
                        };
                        let filter = table.redis_filter.as_ref().unwrap().read(cx);
                        this.load_database_table_with_find(
                            connection.profile.id.clone(),
                            table.object.clone(),
                            TableMode::Data,
                            0,
                            Some(TableFind::Redis(filter)),
                            window,
                            cx,
                        );
                    })),
            )
            .into_any_element()
    }

    fn redis_active_table(&self, token: u64) -> Option<(&DatabaseConnection, &TablePage)> {
        let connection = self.database.connections.get(self.database.index()?)?;
        let table = connection
            .browse
            .tables
            .get(connection.browse.active_table()?)?;
        (connection.main.connected
            && table.token == token
            && table.mode == TableMode::Data
            && table.redis_filter.is_some()
            && !table.busy)
            .then_some((connection, table))
    }

    pub(in crate::ui::database) fn redis_grid_menu(
        view: &WeakEntity<Workbench>,
        token: u64,
        row: usize,
        menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let Some(entity) = view.upgrade() else {
            return menu;
        };
        let Some((connection, table)) = entity.read(cx).redis_active_table(token) else {
            return menu;
        };
        let Some(draft) = &table.draft else {
            return menu;
        };
        let id = connection.profile.id.clone();
        let object = table.object.clone();
        let locked = table.uncertain || table.editor.is_some();
        let read_only = draft.metadata.read_only_reason.is_some();
        let mut menu = menu.item(
            tree_menu_item(
                view,
                "新增键",
                assets::IconName::Plus,
                move |this, window, cx| {
                    if this.redis_active_table(token).is_some() {
                        this.add_database_row(window, cx);
                    }
                },
            )
            .disabled(locked || read_only),
        );
        for (column, label) in [(2, "编辑键值"), (3, "设置 TTL")] {
            let id = id.clone();
            let object = object.clone();
            menu = menu.item(
                tree_menu_item(
                    view,
                    label,
                    assets::IconName::SquarePen,
                    move |this, window, cx| {
                        if this.redis_active_table(token).is_some() {
                            this.open_database_cell(&id, &object, row, column, window, cx);
                        }
                    },
                )
                .disabled(locked || !draft.editable(row, column)),
            );
        }
        let marks = draft.marks();
        menu.item(
            tree_menu_item(
                view,
                if marks.get(row) == Some(&3) {
                    "撤销删除"
                } else {
                    "删除键"
                },
                assets::IconName::Trash,
                move |this, _, cx| {
                    if this.redis_active_table(token).is_some() {
                        this.toggle_database_row_delete(row, cx);
                    }
                },
            )
            .disabled(locked || read_only || row >= marks.len()),
        )
        .separator()
        .item(
            tree_menu_item(
                view,
                "刷新键列表",
                assets::IconName::RefreshCw,
                move |this, window, cx| {
                    if this.redis_active_table(token).is_some() {
                        this.refresh_database_table(0, window, cx);
                    }
                },
            )
            .disabled(table.data_pending()),
        )
    }
}

#[cfg(test)]
#[path = "database_redis_tests.rs"]
mod tests;
