use super::*;

#[derive(Clone, Default)]
pub(super) struct RedisFilter {
    pattern: String,
    kind: Option<String>,
}

impl RedisFilter {
    pub(super) fn request(&self, table: &TableRef, page: u64, restart: bool) -> BrowseRequest {
        BrowseRequest::RedisScan {
            table: table.clone(),
            page,
            pattern: self.pattern.clone(),
            kind: self.kind.clone(),
            restart,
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
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("键名通配符，例如 session:*")));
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
        menu.separator()
            .item(
                tree_menu_item(
                    view,
                    "打开键列表",
                    assets::IconName::KeyRound,
                    move |this, window, cx| {
                        this.database_actions()
                            .open_redis_keys(&open_keys, window, cx);
                    },
                )
                .disabled(loading),
            )
            .item(self.new_query_item(view, database))
            .item(self.catalog_refresh_item(view, Some(database)))
    }
}

impl DatabaseActions<'_> {
    pub(super) fn refresh_redis_database_key_count(
        &mut self,
        id: &str,
        database: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &self.database.connections[index];
        let object = Object::Database(database.to_owned());
        let Some(session) = &connection.browse.session else {
            return;
        };
        let response = session.load(BrowseRequest::RedisDatabases {
            only: Some(database.to_owned()),
        });
        let generation = connection.generation;
        let id = id.to_owned();
        cx.spawn_in(window, async move |view, cx| {
            let count = async {
                let reply = response?.await.context("Redis 浏览线程意外退出")??;
                if let BrowseReply::RedisDatabases(databases) = reply
                    && let [(name, count)] = databases.as_slice()
                    && name == object.name()
                {
                    return Ok(*count);
                }
                anyhow::bail!("Redis 键数返回了不匹配的结果")
            }
            .await;
            let _ = view.update_in(cx, |this, _, cx| {
                let Some(connection) = this.database.current_connection_mut(&id, generation) else {
                    return;
                };
                let Some(node) = Node::find_mut(&mut connection.browse.nodes, &object) else {
                    return;
                };
                node.redis_key_count = match count {
                    Ok(count) => count,
                    Err(error) => {
                        log::warn!("无法刷新 Redis 键数：{error:#}");
                        None
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }
}

impl DatabaseView<'_> {
    pub(super) fn redis_keys_folder_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        object: &Object,
        cx: &mut Context<Workbench>,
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
        let scope = object.clone();
        row.context_menu(move |menu, _, cx| {
            let Some(workbench) = view.upgrade() else {
                return menu;
            };
            let Some(connection) = target.connection(&workbench.read(cx).database) else {
                return menu;
            };
            let open = target.clone();
            menu.item(tree_menu_item(
                &view,
                "打开键列表",
                assets::IconName::KeyRound,
                move |this, window, cx| {
                    this.database_actions().open_redis_keys(&open, window, cx);
                },
            ))
            .item(connection.catalog_list_refresh_item(&view, Some(scope.clone())))
        })
        .into_any_element()
    }
}

impl DatabaseActions<'_> {
    fn open_redis_keys(
        &mut self,
        target: &TableTarget,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if target.connection(self.database).is_none() {
            return;
        }
        self.database.select_connection(&target.connection);
        self.open_database_table(target.connection.clone(), target.table.clone(), window, cx);
    }
}

impl DatabaseView<'_> {
    pub(super) fn redis_filter_bar(
        &self,
        table: &TablePage,
        controls: &RedisFilterControls,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let token = table.token;
        let disabled = table.busy || table.data_pending();
        let palette = Palette::new(self.dark);
        find_panel::find_surface(&palette)
            .child(
                find_panel::find_section("键筛选", &palette).child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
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
                                .primary()
                                .label(tr("应用筛选"))
                                .disabled(disabled)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let Some((connection, table)) =
                                        this.database.redis_active_table(token)
                                    else {
                                        return;
                                    };
                                    let filter = table.redis_filter.as_ref().unwrap().read(cx);
                                    let id = connection.profile.id.clone();
                                    let object = table.object.clone();
                                    this.database_actions().load_database_table_with_find(
                                        id,
                                        object,
                                        TableMode::Data,
                                        0,
                                        TableLoad::Filter(TableFind::Redis(filter)),
                                        window,
                                        cx,
                                    );
                                })),
                        ),
                ),
            )
            .into_any_element()
    }
}

impl DatabaseState {
    fn redis_active_table(&self, token: u64) -> Option<(&DatabaseConnection, &TablePage)> {
        let connection = self.connections.get(self.index()?)?;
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
}

#[cfg(test)]
mod tests;
