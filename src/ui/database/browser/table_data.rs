use super::*;

impl Workbench {
    pub(super) fn open_database_table(
        &mut self,
        id: String,
        object: TableRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_database_table_mode(id, object, TableMode::Data, window, cx);
    }
    pub(super) fn open_database_table_mode(
        &mut self,
        id: String,
        object: TableRef,
        mode: TableMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_database_table_at(id, object, mode, None, window, cx);
    }
    pub(super) fn open_database_table_at(
        &mut self,
        id: String,
        object: TableRef,
        mode: TableMode,
        tab_order: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = self
            .database
            .connections
            .iter_mut()
            .find(|connection| connection.profile.id == id)
        else {
            return;
        };
        if connection.browse.changing_object(&object) {
            return;
        }
        if mode == TableMode::Data && self.database.active.as_deref() == Some(id.as_str()) {
            // Opening data can replace the focused object list before the grid is ready.
            self.focus.focus(window, cx);
        }
        if let Some(index) = connection
            .browse
            .tables
            .iter()
            .position(|table| table.object == object)
        {
            connection.browse.page = DatabasePage::Table(index);
            if tab_order.is_none() {
                self.database
                    .tab_to_reveal
                    .set(Some(connection.browse.tables[index].tab_order));
            }
            self.set_database_table_mode(mode, window, cx);
            cx.notify();
            return;
        }
        let token = rand::random();
        let kind = connection.profile.config.kind();
        let sql_view = match kind {
            DriverKind::SqlServer
            | DriverKind::Oracle
            | DriverKind::Dameng
            | DriverKind::Postgres => connection.is_pg_relation(&object),
            DriverKind::Mysql | DriverKind::Sqlite => Node::find(
                &connection.browse.nodes,
                &Object::CatalogItem {
                    database: object.database.clone(),
                    name: object.name.clone(),
                    section: Section::Views,
                    procedure: false,
                },
            )
            .is_some(),
            _ => false,
        };
        let redis = kind == DriverKind::Redis;
        let saved_widths = connection
            .table_widths
            .iter()
            .find(|grid| grid.table == object)
            .map(|grid| grid.widths.clone())
            .unwrap_or_default();
        let view = cx.entity().downgrade();
        let grid = cx.new(|cx| {
            let grid = ResultGrid {
                data_menu: Some((view, token, kind)),
                widths: saved_widths,
                ..Default::default()
            };
            TableState::new(grid, window, cx).cell_selectable(true)
        });
        let connection_id = id.clone();
        let selection = cx.subscribe_in(
            &grid,
            window,
            move |this, grid, event: &TableEvent, window, cx| {
                if let TableEvent::ColumnWidthsChanged(widths) = event {
                    this.remember_table_widths(&connection_id, token, &grid, widths, cx);
                    return;
                }
                match event {
                    TableEvent::SelectCell(row, column) => {
                        let cell = (*row, grid.read(cx).delegate().source_column(*column));
                        this.finish_inline_cell_on_selection(token, Some(cell), window, cx);
                    }
                    TableEvent::SelectRow(_)
                    | TableEvent::SelectColumn(_)
                    | TableEvent::ClearSelection => {
                        this.finish_inline_cell_on_selection(token, None, window, cx);
                    }
                    _ => {}
                }
                if let TableEvent::DoubleClickedCell(row, column) = event {
                    let column = grid.read(cx).delegate().source_column(*column);
                    if kind.language() == "sql" {
                        this.open_inline_database_cell(token, *row, column, window, cx);
                    } else {
                        this.open_database_record(token, Some(*row), Some(column), window, cx);
                    }
                }
                cx.notify();
            },
        );
        connection.browse.tables.push(TablePage {
            tab_order: tab_order.unwrap_or_else(|| self.database.tab_orders.allocate()),
            object: object.clone(),
            mysql_find: MysqlFind::default(),
            sql_find_panel: Default::default(),
            mongo_find_inputs: (kind == DriverKind::Mongodb)
                .then(|| find_panel::FindEditors::new("json", window, cx)),
            sql_view,
            mongo_find: None,
            mongo_options: None,
            mongo_designer: None,
            redis_filter: redis.then(|| RedisFilterControls::new(window, cx)),
            es_find: (kind == DriverKind::Elasticsearch)
                .then(|| ElasticsearchFindControls::new(window, cx)),
            mongo_fields: connection.profile.config.kind() == DriverKind::Mongodb,
            mongo_view: connection.mongo_is_view(&object),
            show_find: redis,
            show_columns: false,
            row_size: ComponentSize::Small,
            transaction: None,
            hidden_columns: Default::default(),
            token,
            mode,
            data: None,
            page_cursors: None,
            structure: None,
            sqlite_design_writable: false,
            sqlite_design_object: None,
            structure_index: 0,
            designer: None,
            grid,
            busy: false,
            error: None,
            draft: None,
            editor: None,
            submitting: false,
            uncertain: false,
            notice: None,
            _selection: selection,
        });
        connection.browse.page = DatabasePage::Table(connection.browse.tables.len() - 1);
        self.load_database_table(id, object, mode, 0, window, cx);
    }
    pub(super) fn load_database_table(
        &mut self,
        id: String,
        object: TableRef,
        mode: TableMode,
        page: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load_database_table_with_find(id, object, mode, page, TableLoad::Current, window, cx);
    }

    pub(super) fn load_database_table_with_find(
        &mut self,
        id: String,
        object: TableRef,
        mode: TableMode,
        page: u64,
        load: TableLoad,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preserve_pending = matches!(load, TableLoad::AfterRecordWrite);
        let applied = if let TableLoad::Filter(find) = load {
            Some(find)
        } else {
            None
        };
        let Some(connection) = self
            .database
            .connections
            .iter_mut()
            .find(|connection| connection.profile.id == id)
        else {
            return;
        };
        if !connection.main.connected || connection.browse.changing_object(&object) {
            return;
        }
        let designer_available = connection.table_designer_available(&object);
        let Some(table) = connection
            .browse
            .tables
            .iter_mut()
            .find(|table| table.object == object)
        else {
            return;
        };
        if table.busy
            || table.design_dirty()
            || (mode == TableMode::Data && table.data_pending() && !preserve_pending)
        {
            return;
        }
        let Some(session) = &connection.browse.session else {
            return;
        };
        let filter_request = |find: &MysqlFind| match connection.profile.config.kind() {
            DriverKind::Sqlite => BrowseRequest::SqliteFind {
                table: object.clone(),
                page,
                find: find.clone(),
            },
            DriverKind::Postgres | DriverKind::Dameng | DriverKind::Oracle => {
                BrowseRequest::PgFind {
                    table: object.clone(),
                    page,
                    find: find.clone(),
                    view: table.sql_view,
                }
            }
            _ => BrowseRequest::Mysql(MysqlRequest::Find {
                table: object.clone(),
                page,
                find: find.clone(),
            }),
        };
        let restart = applied.is_some()
            || table
                .data
                .as_ref()
                .is_none_or(|(_, current, _)| *current == page);
        let es_request = |find: &ElasticsearchFind| BrowseRequest::ElasticsearchIndex {
            table: object.clone(),
            request: if *find == ElasticsearchFind::default() {
                ElasticsearchIndexRequest::BrowsePage { page, restart }
            } else {
                ElasticsearchIndexRequest::Find {
                    page,
                    find: find.clone(),
                }
            },
        };
        let seek = if mode == TableMode::Data
            && applied.is_none()
            && !table.sql_view
            && !table.mongo_view
            && page > 0
            && let Some((_, current, _)) = &table.data
            && let Some(cursors) = &table.page_cursors
        {
            if current.checked_add(1) == Some(page) {
                Some((&cursors.last, false))
            } else if page.checked_add(1) == Some(*current) {
                Some((&cursors.first, true))
            } else {
                None
            }
        } else {
            None
        };
        let request = if let Some((boundary, backwards)) = seek {
            if connection.profile.config.kind() == DriverKind::Mongodb {
                BrowseRequest::MongoSeek {
                    table: object.clone(),
                    page,
                    find: table.mongo_find.clone().unwrap_or_default(),
                    boundary: boundary.clone(),
                    backwards,
                }
            } else {
                BrowseRequest::SqlSeek {
                    table: object.clone(),
                    page,
                    find: table.mysql_find.clone(),
                    boundary: boundary.clone(),
                    backwards,
                }
            }
        } else {
            match mode {
                TableMode::Data => match &applied {
                    Some(TableFind::Mysql(find)) => filter_request(find),
                    Some(TableFind::Mongo(find)) => BrowseRequest::MongoFind {
                        table: object.clone(),
                        page,
                        find: find.clone(),
                    },
                    Some(TableFind::Redis(filter)) => filter.request(&object, page, restart),
                    Some(TableFind::Elasticsearch(find)) => es_request(find),
                    None => {
                        if table.mysql_find != MysqlFind::default() {
                            filter_request(&table.mysql_find)
                        } else if matches!(
                            connection.profile.config.kind(),
                            DriverKind::Postgres | DriverKind::Dameng | DriverKind::Oracle
                        ) && table.sql_view
                        {
                            BrowseRequest::PgRelation {
                                table: object.clone(),
                                page,
                            }
                        } else if let Some(filter) = &table.redis_filter {
                            filter.applied.request(&object, page, restart)
                        } else if let Some(controls) = &table.es_find {
                            es_request(&controls.applied)
                        } else if let Some(find) = &table.mongo_find {
                            BrowseRequest::MongoFind {
                                table: object.clone(),
                                page,
                                find: find.clone(),
                            }
                        } else {
                            BrowseRequest::Data {
                                table: object.clone(),
                                page,
                            }
                        }
                    }
                },
                TableMode::Structure if designer_available => BrowseRequest::Design {
                    table: object.clone(),
                },
                TableMode::Structure
                    if connection.profile.config.kind() == DriverKind::Mongodb
                        && !table.mongo_view =>
                {
                    BrowseRequest::Mongo(
                        devkit::database::catalog::mongo::Operation::DesignCollection(
                            object.clone(),
                        ),
                    )
                }
                TableMode::Structure => BrowseRequest::Structure {
                    table: object.clone(),
                },
            }
        };
        let response = match (&table.transaction, mode) {
            (Some(transaction), TableMode::Data) => transaction.load(request),
            _ => session.load(request),
        };
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                table.error = Some(format!("{error:#}"));
                cx.notify();
                return;
            }
        };
        table.busy = true;
        table.error = None;
        let token = table.token;
        let mongo_view = table.mongo_view;
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let reply = response
                .await
                .context("表浏览线程意外退出")
                .and_then(|reply| reply);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(connection) = this.database.current_connection_mut(&id, generation) else {
                    return;
                };
                let Some(table) = connection
                    .browse
                    .tables
                    .iter_mut()
                    .find(|table| table.object == object && table.token == token)
                else {
                    return;
                };
                table.busy = false;
                match reply {
                    Ok(BrowseReply::Data {
                        result,
                        page,
                        has_more,
                        mut editing,
                        page_cursors,
                    }) => {
                        if table
                            .data
                            .as_ref()
                            .is_some_and(|(_, previous, _)| *previous != page)
                        {
                            table.grid.update(cx, |grid, cx| grid.scroll_to_row(0, cx));
                        }
                        if mongo_view {
                            editing.read_only_reason = Some("MongoDB 视图为只读".into());
                        }
                        if connection.profile.config.kind() == DriverKind::Mysql && table.sql_view {
                            editing.read_only_reason = Some("MySQL 视图为只读".into());
                        }
                        match applied {
                            Some(TableFind::Mysql(find)) => {
                                table.sql_find_panel.sync(&find, window, cx);
                                table.mysql_find = find;
                            }
                            Some(TableFind::Mongo(find)) => {
                                if let Some(inputs) = &table.mongo_find_inputs {
                                    inputs.sync(&find, window, cx);
                                }
                                table.mongo_find = Some(find);
                            }
                            Some(TableFind::Redis(filter)) => {
                                if let Some(controls) = &mut table.redis_filter {
                                    controls.applied = filter;
                                }
                            }
                            Some(TableFind::Elasticsearch(find)) => {
                                if let Some(controls) = &mut table.es_find {
                                    controls.sync(find, window, cx);
                                }
                            }
                            None => {}
                        }
                        let mut draft = TableDraft::new(&result, editing)
                            .with_kind(connection.profile.config.kind());
                        if preserve_pending
                            && let Some(previous) = &table.draft
                            && let Err(error) = draft.restore_pending(previous)
                        {
                            table.error = Some(error.to_string());
                            cx.notify();
                            return;
                        }
                        table.draft = Some(draft);
                        table.data = Some((result, page, has_more));
                        table.page_cursors = page_cursors;
                    }
                    Ok(BrowseReply::Design(catalog)) => {
                        let mut sheet =
                            TableDesigner::new(Some(*catalog), connection.profile.config.kind());
                        sheet.part = table
                            .designer
                            .as_ref()
                            .map_or(table.structure_index, |old| old.part);
                        table.designer = Some(sheet);
                    }
                    Ok(BrowseReply::Structure { columns, indexes }) => {
                        table.structure = Some((columns, indexes))
                    }
                    Ok(BrowseReply::SqliteDesign {
                        catalog,
                        columns,
                        indexes,
                        writable,
                    }) => {
                        let mut sheet = TableDesigner::new(Some(*catalog), DriverKind::Sqlite);
                        sheet.part = table.structure_index;
                        table.designer = Some(sheet);
                        table.structure = Some((columns, indexes));
                        table.sqlite_design_writable = writable;
                        table.apply_sqlite_design_object();
                    }
                    Ok(BrowseReply::MongoCollectionDesign {
                        options,
                        structure,
                        preimages_supported,
                    }) => {
                        table.mongo_designer = options.as_ref().ok().map(|options| {
                            mongodb::CollectionDesigner::new(
                                options,
                                preimages_supported,
                                table.token,
                                window,
                                cx,
                            )
                        });
                        table.mongo_options = Some(options);
                        match structure {
                            Ok(structure) => table.structure = Some(structure),
                            Err(error) => {
                                table.structure = None;
                                table.error = Some(format!("读取索引或样本字段失败：{error}"));
                            }
                        }
                    }
                    Ok(_) => table.error = Some("表浏览返回了不匹配的结果".into()),
                    Err(error) => {
                        table.sqlite_design_object = None;
                        table.error = Some(format!("{error:#}"));
                    }
                }
                table.refresh_grid(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn set_database_table_mode(
        &mut self,
        mode: TableMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        let Some(table) = connection
            .browse
            .active_table()
            .and_then(|index| connection.browse.tables.get_mut(index))
        else {
            return;
        };
        if table.busy {
            return;
        }
        if mode == TableMode::Structure && table.transaction.is_some() {
            table.error = Some("请先提交或回滚表事务，再打开表结构".into());
            cx.notify();
            return;
        }
        if mode == TableMode::Data && table.design_dirty() {
            table
                .error
                .get_or_insert_with(|| "请先保存设计，或关闭页签时选择“不保存”".into());
            cx.notify();
            return;
        }
        if mode != table.mode && !table.finish_inline_cell(cx) {
            return;
        }
        table.mode = mode;
        table.error = None;
        table.refresh_grid(cx);
        let missing = match mode {
            TableMode::Data => table.data.is_none(),
            TableMode::Structure => table.structure.is_none() && table.designer.is_none(),
        };
        let object = table.object.clone();
        let id = connection.profile.id.clone();
        if missing {
            self.load_database_table(id, object, mode, 0, window, cx);
        }
        cx.notify();
    }
    pub(super) fn refresh_database_table(
        &mut self,
        delta: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browse_database_table_page(Some(delta), window, cx);
    }

    pub(super) fn browse_database_table_page(
        &mut self,
        offset: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &self.database.connections[index];
        let Some(table) = connection
            .browse
            .active_table()
            .and_then(|index| connection.browse.tables.get(index))
        else {
            return;
        };
        let current = table.data.as_ref().map(|(_, page, _)| *page).unwrap_or(0);
        let page = offset.map_or(0, |offset| current.saturating_add_signed(offset));
        self.load_database_table(
            connection.profile.id.clone(),
            table.object.clone(),
            table.mode,
            page,
            window,
            cx,
        );
    }
    pub(super) fn close_database_table_or_design(
        &mut self,
        id: &str,
        page: DatabasePage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[owner];
        let browse = &mut connection.browse;
        let (dirty, collection, token) = match page {
            DatabasePage::Table(index) => {
                let Some(table) = browse.tables.get_mut(index) else {
                    return;
                };
                if table.busy || table.data_pending() || table.transaction.is_some() {
                    table.error = Some("请先提交或撤销暂存改动，再关闭表标签".into());
                    cx.notify();
                    return;
                }
                (
                    table.design_dirty(),
                    table.mongo_designer.is_some(),
                    Some(table.token),
                )
            }
            DatabasePage::NewTable(key) => {
                let Some(draft) = browse.designs.get(&key).filter(|draft| !draft.saving) else {
                    return;
                };
                (draft.edited(cx), false, None)
            }
            DatabasePage::NewCollection(key) => {
                let Some(draft) = browse
                    .new_collections
                    .get(&key)
                    .filter(|draft| !draft.saving)
                else {
                    return;
                };
                (draft.edited(cx), true, None)
            }
            _ => unreachable!(),
        };
        if !dirty {
            if let DatabasePage::Table(index) = page
                && browse.tables[index].es_find.is_some()
                && let Some(session) = &browse.session
            {
                let table = browse.tables[index].object.clone();
                if let Ok(response) = session.load(BrowseRequest::ElasticsearchIndex {
                    table,
                    request: ElasticsearchIndexRequest::ReleasePaging,
                }) {
                    cx.spawn(async move |_, _| {
                        let _ = response.await;
                    })
                    .detach();
                }
            }
            browse.remove_table_or_design_tab(page);
            cx.notify();
            return;
        }
        let id = id.to_owned();
        let generation = connection.generation;
        let message = if collection {
            "是否保存对集合的更改？"
        } else {
            "是否保存对表的更改？"
        };
        let answer = dialogs::save_changes(message, window, cx);
        cx.spawn_in(window, async move |view, cx| {
            let choice = answer.await.unwrap_or(dialogs::SaveChanges::Cancel);
            if matches!(choice, dialogs::SaveChanges::Cancel) {
                return;
            }
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(owner) = this.database.connection_index(&id) else {
                    return;
                };
                let connection = &this.database.connections[owner];
                if connection.generation != generation {
                    return;
                }
                let browse = &connection.browse;
                let page = if let Some(token) = token {
                    let Some(index) = browse.tables.iter().position(|table| {
                        table.token == token
                            && !table.busy
                            && !table.data_pending()
                            && table.transaction.is_none()
                    }) else {
                        return;
                    };
                    DatabasePage::Table(index)
                } else {
                    match page {
                        DatabasePage::NewTable(key)
                            if browse.designs.get(&key).is_some_and(|draft| !draft.saving) => {}
                        DatabasePage::NewCollection(key)
                            if browse
                                .new_collections
                                .get(&key)
                                .is_some_and(|draft| !draft.saving) => {}
                        _ => return,
                    }
                    page
                };
                if matches!(choice, dialogs::SaveChanges::Discard) {
                    let active =
                        this.database.active.as_deref() == Some(&id) && browse.page == page;
                    this.database.connections[owner]
                        .browse
                        .remove_table_or_design_tab(page);
                    if active {
                        this.database.focus(window, cx);
                    }
                    cx.notify();
                    return;
                }
                this.activate_database_page(&id, page, window, cx);
                let connection = &this.database.connections[owner];
                match page {
                    DatabasePage::Table(index) if collection => {
                        let table = &connection.browse.tables[index];
                        let target = TableTarget::new(connection, &table.object);
                        this.save_collection_design(target, table.token, true, window, cx);
                    }
                    DatabasePage::NewCollection(key) => {
                        let draft = &connection.browse.new_collections[&key];
                        let target = TableTarget::new(
                            connection,
                            &mongodb::mongo_target(&draft.database, ""),
                        );
                        this.prompt_new_collection_name(&target, key, true, window, cx);
                    }
                    DatabasePage::Table(_) | DatabasePage::NewTable(_) => {
                        this.save_design_page(true, window, cx);
                    }
                    _ => unreachable!(),
                }
            });
        })
        .detach();
    }
}
