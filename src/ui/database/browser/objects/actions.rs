use crate::ui::database::browser::*;
use devkit::database::catalog::{RoutineAction, quote_identifier};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::database::browser) enum CatalogClass {
    View,
    MaterializedView,
    Function,
    Procedure,
}

impl CatalogClass {
    pub(in crate::ui::database::browser) fn label(self) -> &'static str {
        match self {
            Self::View => "视图",
            Self::MaterializedView => "物化视图",
            Self::Function => "函数",
            Self::Procedure => "存储过程",
        }
    }

    pub(in crate::ui::database::browser) fn section(self) -> Section {
        match self {
            Self::View => Section::Views,
            Self::MaterializedView => Section::MaterializedViews,
            Self::Function | Self::Procedure => Section::Functions,
        }
    }

    pub(in crate::ui::database::browser) fn from_section(section: &Section) -> Option<Self> {
        match section {
            Section::Views => Some(Self::View),
            Section::MaterializedViews => Some(Self::MaterializedView),
            Section::Functions => Some(Self::Function),
            _ => None,
        }
    }

    fn create_label(self) -> &'static str {
        match self {
            Self::View => "新建视图…",
            Self::MaterializedView => "新建物化视图…",
            Self::Function => "新建函数…",
            Self::Procedure => "新建存储过程…",
        }
    }
}

impl DatabaseConnection {
    pub(in crate::ui::database::browser) fn can_create_catalog_object(&self) -> bool {
        self.main.connected
    }

    pub(in crate::ui::database::browser) fn catalog_create_item(
        &self,
        view: &WeakEntity<Workbench>,
        database: &str,
        schema: Option<&str>,
        class: CatalogClass,
    ) -> PopupMenuItem {
        let (id, db, schema) = (
            self.profile.id.clone(),
            database.to_owned(),
            schema.map(str::to_owned),
        );
        tree_menu_item(
            view,
            class.create_label(),
            assets::IconName::CirclePlus,
            move |wb, w, cx| {
                wb.database_actions().open_catalog_create(
                    &id,
                    &db,
                    schema.as_deref(),
                    class,
                    w,
                    cx,
                );
            },
        )
        .disabled(!self.can_create_catalog_object())
    }
}

impl DatabaseActions<'_> {
    pub(in crate::ui::database::browser) fn open_catalog_draft(
        &mut self,
        id: &str,
        db: &str,
        schema: Option<&str>,
        class: CatalogClass,
        sql: String,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(query) = self.open_query_text(id, db, schema, sql, w, cx) else {
            return;
        };
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &mut self.database.connections[index];
        let folder = if c.profile.config.kind() == DriverKind::Mongodb {
            Object::Database(db.into())
        } else if let Some(schema) =
            schema.filter(|_| c.profile.config.kind() != DriverKind::Dameng)
        {
            Object::PgFolder {
                database: db.into(),
                schema: schema.into(),
                section: class.section(),
            }
        } else {
            Object::Folder {
                database: db.into(),
                section: class.section(),
            }
        };
        c.query_tabs
            .get_mut(&query)
            .unwrap()
            .refresh_catalog_after_run = Some(folder);
    }

    pub(in crate::ui::database::browser) fn run_pg_routine(
        &mut self,
        id: &str,
        object: Object,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Object::PgFunction {
            database,
            schema,
            signature,
        } = object
        else {
            return;
        };
        let target = id.to_owned();
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let kind = self.database.connections[index].profile.config.kind();
        self.load_object_sql(
            id,
            routine_request(kind, &database, &schema, &signature, RoutineAction::Call),
            w,
            cx,
            move |wb, sql, w, cx| {
                wb.database_actions().new_database_query_with_text(
                    &target,
                    &database,
                    Some(&schema),
                    sql,
                    w,
                    cx,
                )
            },
        );
    }

    pub(in crate::ui::database::browser) fn confirm_drop_catalog_object(
        &mut self,
        id: &str,
        object: Object,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &self.database.connections[index];
        let (table, folder, label, request) = match &object {
            Object::PgRelation { table, section } => {
                let materialized = *section == Section::MaterializedViews;
                (
                    table.clone(),
                    Object::sql_folder(&table.database, table.schema.as_deref(), section.clone()),
                    if materialized {
                        "删除物化视图"
                    } else {
                        "删除视图"
                    },
                    BrowseRequest::DropView {
                        table: table.clone(),
                        materialized,
                    },
                )
            }
            Object::PgFunction {
                database,
                schema,
                signature,
            } => (
                TableRef {
                    database: database.clone(),
                    schema: Some(schema.clone()),
                    name: signature.clone(),
                },
                Object::sql_folder(
                    database,
                    (c.profile.config.kind() != DriverKind::Dameng).then_some(schema.as_str()),
                    Section::Functions,
                ),
                "删除函数",
                routine_request(
                    c.profile.config.kind(),
                    database,
                    schema,
                    signature,
                    RoutineAction::Drop,
                ),
            ),
            Object::CatalogItem {
                database,
                section: Section::Views,
                name,
                ..
            } if c.profile.config.kind() == DriverKind::Sqlite => {
                let table = TableRef {
                    database: database.clone(),
                    schema: None,
                    name: name.clone(),
                };
                (
                    table.clone(),
                    Object::Folder {
                        database: database.clone(),
                        section: Section::Views,
                    },
                    "删除视图",
                    BrowseRequest::DropView {
                        table,
                        materialized: false,
                    },
                )
            }
            Object::Table(table) if c.mongo_is_view(table) => (
                table.clone(),
                Object::Database(table.database.clone()),
                "删除视图",
                BrowseRequest::DropView {
                    table: table.clone(),
                    materialized: false,
                },
            ),
            Object::CatalogItem {
                database,
                section: Section::Functions,
                name,
                ..
            } if c.profile.config.kind() == DriverKind::Mongodb => {
                let table = TableRef {
                    database: database.clone(),
                    schema: None,
                    name: name.clone(),
                };
                (
                    table.clone(),
                    Object::Folder {
                        database: database.clone(),
                        section: Section::Functions,
                    },
                    "删除函数",
                    BrowseRequest::Mongo(
                        devkit::database::catalog::mongo::Operation::DropFunction(table),
                    ),
                )
            }
            _ => return,
        };
        let target = TableTarget::new(c, &table);
        if self.database.table_change_prompt || !target.can_change(c) {
            return;
        }
        self.database.table_change_prompt = true;
        let answer = dialogs::confirm(
            label,
            format!("确定要删除「{}」吗？", table.name),
            Some("取消"),
            label,
            w,
            cx,
        );
        cx.spawn_in(w, async move |view, cx| {
            let confirmed = answer.await == Ok(true);
            let started = view.update(cx, |wb, cx| {
                wb.database.table_change_prompt = false;
                cx.notify();
                if !confirmed {
                    return Ok(None);
                }
                let c = target
                    .connection(&wb.database)
                    .filter(|c| {
                        target.can_change(c)
                            && c.browse.catalog.find(&object).is_some()
                            && !c.browse.tabs.catalog_editors.values().any(|editor| {
                                editor.table == table && (editor.busy || editor.dirty(cx))
                            })
                    })
                    .context("对象或连接状态已改变，请刷新后重新选择")?;
                let response = c
                    .browse
                    .session
                    .as_ref()
                    .context("浏览会话已关闭")?
                    .load(request)?;
                let index = wb.database.connection_index(&target.connection).unwrap();
                wb.database.connections[index]
                    .browse
                    .operations
                    .changing_table = Some(table.clone());
                Ok::<_, anyhow::Error>(Some(response))
            });
            let Ok(started) = started else { return };
            let acquired = matches!(&started, Ok(Some(_)));
            let result = async {
                let Some(response) = started? else {
                    return Ok(false);
                };
                let reply = response.await.context("未确认删除结果，请刷新目录核对")??;
                anyhow::ensure!(
                    matches!(reply, BrowseReply::TableChanged),
                    "返回了不匹配的结果，请刷新目录核对"
                );
                Ok::<_, anyhow::Error>(true)
            }
            .await;
            let _ = view.update_in(cx, |wb, w, cx| {
                if target.connection(&wb.database).is_none() {
                    return;
                }
                let index = wb.database.connection_index(&target.connection).unwrap();
                let browse = &mut wb.database.connections[index].browse;
                if acquired {
                    browse.operations.changing_table = None;
                }
                match result {
                    Ok(true) => {
                        if let Some(i) = browse.tabs.table_index(&table) {
                            browse.tabs.remove_table_tab(i);
                        }
                        browse
                            .tabs
                            .catalog_editors
                            .retain(|_, editor| editor.table != table);
                        if let DatabasePage::CatalogEditor(key) = browse.tabs.page
                            && !browse.tabs.catalog_editors.contains_key(&key)
                        {
                            browse.tabs.page = DatabasePage::Objects;
                        }
                        if browse.catalog.list_selection.as_ref() == Some(&object) {
                            browse.catalog.list_selection = None;
                        }
                        wb.status.message = format!("{label}成功");
                        wb.status.error = false;
                        wb.database_actions().load_database_catalog(
                            target.connection,
                            Some(folder),
                            w,
                            cx,
                        );
                    }
                    Err(error) => {
                        wb.status.message = format!("{label}失败 · {error:#}");
                        wb.status.error = true;
                    }
                    Ok(false) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_catalog_create(
        &mut self,
        id: &str,
        database: &str,
        schema: Option<&str>,
        class: CatalogClass,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &self.database.connections[index];
        let kind = c.profile.config.kind();
        if !c.can_create_catalog_object() || !c.catalog_scope_ready(Some(database)) {
            return;
        }
        if matches!(class, CatalogClass::View | CatalogClass::MaterializedView)
            || (kind == DriverKind::Mongodb && class == CatalogClass::Function)
        {
            self.open_catalog_editor(
                id,
                TableRef {
                    database: database.into(),
                    schema: schema.map(str::to_owned),
                    name: String::new(),
                },
                class,
                None,
                None,
                w,
                cx,
            );
            return;
        }
        let generation = c.generation;
        let (id, db, schema) = (
            id.to_owned(),
            database.to_owned(),
            schema.map(str::to_owned),
        );
        let mut fields = vec![("new-catalog-name", "名称", String::new())];
        if matches!(class, CatalogClass::Function | CatalogClass::Procedure) {
            fields.push((
                "new-catalog-parameters",
                "参数（可选，填写 SQL 参数声明）",
                String::new(),
            ));
        }
        if class == CatalogClass::Function {
            fields.push(("new-catalog-return", "返回类型", "INTEGER".into()));
        }
        object_form(
            class.create_label(),
            None,
            fields,
            false,
            move |wb, values, _, w, cx| {
                let c = &wb.database.connections
                    [wb.database.connection_index(&id).context("连接已关闭")?];
                anyhow::ensure!(
                    c.generation == generation && c.can_create_catalog_object(),
                    "连接状态已改变，请重新打开表单"
                );
                let name = values[0].trim();
                anyhow::ensure!(
                    !name.is_empty() && !name.chars().any(char::is_control),
                    "请输入有效的名称"
                );
                if matches!(kind, DriverKind::Mysql | DriverKind::Postgres) {
                    let max = if kind == DriverKind::Mysql { 64 } else { 63 };
                    let size = if kind == DriverKind::Mysql {
                        name.chars().count()
                    } else {
                        name.len()
                    };
                    anyhow::ensure!(size <= max, "名称超过数据库允许的长度");
                }
                let name = quote_identifier(kind, name);
                let namespace = if kind == DriverKind::Dameng {
                    Some(&db)
                } else {
                    schema.as_ref()
                };
                let qualified = namespace.map_or(name.clone(), |schema| {
                    format!("{}.{name}", quote_identifier(kind, schema))
                });
                let sql = match class {
                    CatalogClass::View | CatalogClass::MaterializedView => unreachable!(),
                    CatalogClass::Function => {
                        let params = values[1].trim();
                        let returns = values[2].trim();
                        anyhow::ensure!(!returns.is_empty(), "请填写返回类型");
                        if kind == DriverKind::Oracle {
                            let parameters = if params.is_empty() {
                                String::new()
                            } else {
                                format!("({params})")
                            };
                            format!(
                                "CREATE OR REPLACE FUNCTION {qualified}{parameters} RETURN {returns} AS\nBEGIN\n    RETURN 1;\nEND;\n/"
                            )
                        } else if kind == DriverKind::Dameng {
                            format!(
                                "CREATE OR REPLACE FUNCTION {qualified}({params}) RETURN {returns} AS\nBEGIN\n    RETURN 1;\nEND;"
                            )
                        } else if kind == DriverKind::Postgres {
                            format!(
                                "CREATE FUNCTION {qualified}({params}) RETURNS {returns}\nLANGUAGE SQL AS $$\n    SELECT 1;\n$$;"
                            )
                        } else {
                            format!(
                                "CREATE FUNCTION {qualified}({params}) RETURNS {returns}\nDETERMINISTIC RETURN 1;"
                            )
                        }
                    }
                    CatalogClass::Procedure => format!(
                        "CREATE PROCEDURE {qualified}({})\nSELECT 1;",
                        values[1].trim()
                    ),
                };
                wb.database_actions().open_catalog_draft(
                    &id,
                    &db,
                    schema.as_deref(),
                    class,
                    sql,
                    w,
                    cx,
                );
                Ok(())
            },
            w,
            cx,
        );
    }

    pub(in crate::ui::database::browser) fn catalog_definition(
        &mut self,
        id: &str,
        object: Object,
        design: bool,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let title = object.name().to_owned();
        let class = match &object {
            Object::PgFunction { .. } => CatalogClass::Function,
            Object::PgRelation {
                section: Section::MaterializedViews,
                ..
            } => CatalogClass::MaterializedView,
            _ => CatalogClass::View,
        };
        let (db, schema, request, prefix) = match object {
            Object::PgRelation { table, section } => {
                let materialized = section == Section::MaterializedViews;
                let prefix = if materialized && design {
                    let kind = self.database.connections
                        [self.database.connection_index(id).unwrap()]
                    .profile
                    .config
                    .kind();
                    match table.qualified_name(kind) {
                        Ok(name) => format!(
                            "-- 修改物化视图定义时需要重建。核对依赖后按需取消删除语句的注释。\n-- DROP MATERIALIZED VIEW {name};\n"
                        ),
                        Err(_) => return,
                    }
                } else {
                    String::new()
                };
                (
                    table.database.clone(),
                    table.schema.clone(),
                    BrowseRequest::PgViewDefinition {
                        table,
                        materialized,
                    },
                    prefix,
                )
            }
            Object::PgFunction {
                database,
                schema,
                signature,
            } => {
                let kind = self.database.connections[self.database.connection_index(id).unwrap()]
                    .profile
                    .config
                    .kind();
                let request = routine_request(
                    kind,
                    &database,
                    &schema,
                    &signature,
                    RoutineAction::Definition,
                );
                (database, Some(schema), request, String::new())
            }
            Object::CatalogItem {
                database,
                section: Section::Views,
                name,
                ..
            } => {
                let quoted = quote_identifier(DriverKind::Sqlite, &name);
                (
                    database,
                    None,
                    BrowseRequest::SqliteDefinition {
                        kind: SqliteObjectKind::View,
                        name,
                    },
                    format!(
                        "-- SQLite 修改视图定义时需要重建。核对依赖后按需取消删除语句的注释。\n-- DROP VIEW {quoted};\n"
                    ),
                )
            }
            _ => return,
        };
        if design {
            let connection = id.to_owned();
            self.load_object_sql(id, request, w, cx, move |wb, sql, w, cx| {
                wb.database_actions().open_catalog_draft(
                    &connection,
                    &db,
                    schema.as_deref(),
                    class,
                    prefix + &sql,
                    w,
                    cx,
                );
            });
        } else {
            self.show_object_definition(id, &title, request, w, cx);
        }
    }
}

impl DatabaseView<'_> {
    pub(in crate::ui::database::browser) fn catalog_list_toolbar(
        &self,
        connection: &DatabaseConnection,
        selected: &Object,
        cx: &mut Context<Workbench>,
    ) -> Option<AnyElement> {
        let (db, schema, section) = match selected {
            Object::Folder { database, section }
            | Object::CatalogItem {
                database, section, ..
            } => (database, None, section.clone()),
            Object::PgFolder {
                database,
                schema,
                section,
            } => (database, Some(schema.clone()), section.clone()),
            Object::PgRelation { table, section } => {
                (&table.database, table.schema.clone(), section.clone())
            }
            Object::PgFunction {
                database, schema, ..
            } => (database, Some(schema.clone()), Section::Functions),
            Object::Table(table) if connection.mongo_is_view(table) => {
                (&table.database, None, Section::Views)
            }
            _ => return None,
        };
        let class = CatalogClass::from_section(&section)?;
        let kind = connection.profile.config.kind();
        let selected = connection.object_list_selection(cx).cloned();
        let id = connection.profile.id.clone();
        let db = db.clone();
        let mut row = div().flex().items_center().flex_wrap().gap_1();
        if class.section() != Section::Functions {
            let id = id.clone();
            row = row.child(
                object_button(
                    "object-open-view",
                    assets::IconName::FolderOpen,
                    "打开视图",
                    selected.is_some(),
                )
                .on_click(cx.listener(move |wb, _, w, cx| {
                    wb.database_actions()
                        .open_catalog_selection(&id, TableMode::Data, w, cx);
                })),
            );
        }
        if kind == DriverKind::SqlServer && section == Section::Functions {
            let enabled = matches!(selected, Some(Object::PgFunction { .. }));
            return Some(
                row.child(
                    object_button(
                        "object-function-definition",
                        assets::IconName::FileCode,
                        "查看函数定义",
                        enabled,
                    )
                    .on_click(cx.listener(move |wb, _, w, cx| {
                        wb.database_actions()
                            .open_catalog_selection(&id, TableMode::Data, w, cx)
                    })),
                )
                .into_any_element(),
            );
        }
        if kind == DriverKind::SqlServer {
            return Some(row.into_any_element());
        }
        let writable = connection.can_create_catalog_object();
        {
            let id = id.clone();
            let item = selected.clone();
            row = row.child(
                object_button(
                    "object-design-catalog",
                    assets::IconName::SquarePen,
                    &format!("设计{}", class.label()),
                    item.is_some() && writable,
                )
                .on_click(cx.listener(move |wb, _, w, cx| {
                    let Some(object) = item.clone() else { return };
                    if kind == DriverKind::Mysql {
                        wb.database_actions()
                            .mysql_catalog_item_action(&id, object, "design", w, cx);
                    } else if kind == DriverKind::Mongodb {
                        wb.database_actions()
                            .design_mongo_catalog(&id, object, w, cx);
                    } else {
                        wb.database_actions()
                            .catalog_definition(&id, object, true, w, cx);
                    }
                })),
            );
        }
        let create_id = id.clone();
        row = row.child(
            object_button(
                "object-new-catalog",
                assets::IconName::CirclePlus,
                class.create_label(),
                writable,
            )
            .on_click(cx.listener(move |wb, _, w, cx| {
                wb.database_actions().open_catalog_create(
                    &create_id,
                    &db,
                    schema.as_deref(),
                    class,
                    w,
                    cx,
                );
            })),
        );
        if kind == DriverKind::Mysql {
            for (action, id_suffix, icon, label) in [
                (
                    "delete",
                    "object-drop-catalog",
                    assets::IconName::Trash,
                    format!("删除{}", class.label()),
                ),
                if class == CatalogClass::View {
                    (
                        "export",
                        "object-export-view",
                        assets::IconName::Download,
                        "导出数据…".into(),
                    )
                } else {
                    (
                        "run",
                        "object-run-routine",
                        assets::IconName::Play,
                        "运行函数".into(),
                    )
                },
            ] {
                let (connection_id, item) = (id.clone(), selected.clone());
                row = row.child(
                    object_button(id_suffix, icon, &label, item.is_some()).on_click(cx.listener(
                        move |wb, _, w, cx| {
                            if let Some(object) = item.clone() {
                                wb.database_actions().mysql_catalog_item_action(
                                    &connection_id,
                                    object,
                                    action,
                                    w,
                                    cx,
                                );
                            }
                        },
                    )),
                );
            }
        } else if matches!(
            kind,
            DriverKind::Postgres
                | DriverKind::Dameng
                | DriverKind::Oracle
                | DriverKind::Sqlite
                | DriverKind::Mongodb
        ) {
            let (drop_id, item) = (id.clone(), selected.clone());
            row = row.child(
                object_button(
                    "object-drop-catalog",
                    assets::IconName::Trash,
                    &format!("删除{}", class.label()),
                    item.is_some() && writable,
                )
                .on_click(cx.listener(move |wb, _, w, cx| {
                    if let Some(object) = item.clone() {
                        wb.database_actions()
                            .confirm_drop_catalog_object(&drop_id, object, w, cx);
                    }
                })),
            );
            if class == CatalogClass::Function
                && matches!(
                    kind,
                    DriverKind::Postgres | DriverKind::Dameng | DriverKind::Oracle
                )
            {
                row = row.child(
                    object_button(
                        "object-run-routine",
                        assets::IconName::Play,
                        "运行函数",
                        selected.is_some(),
                    )
                    .on_click(cx.listener(move |wb, _, w, cx| {
                        if let Some(object) = selected.clone() {
                            wb.database_actions().run_pg_routine(&id, object, w, cx);
                        }
                    })),
                );
            }
        }
        Some(row.into_any_element())
    }
}

impl DatabaseActions<'_> {
    fn mysql_catalog_item_action(
        &mut self,
        id: &str,
        object: Object,
        action: &str,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let Object::CatalogItem {
            database,
            section,
            procedure,
            name,
        } = object
        else {
            return;
        };
        let kind = if section == Section::Views {
            DefinitionKind::View
        } else if procedure {
            DefinitionKind::Procedure
        } else {
            DefinitionKind::Function
        };
        let target = TableTarget::new(
            &self.database.connections[index],
            &TableRef {
                database,
                schema: None,
                name,
            },
        );
        match action {
            "design" | "run" => self.mysql_object_query(target, kind, action == "run", w, cx),
            "delete" => self.confirm_drop_mysql_object(target, kind, w, cx),
            "export" => self.export_sql_view(target, w, cx),
            _ => unreachable!(),
        }
    }

    fn open_catalog_selection(
        &mut self,
        id: &str,
        mode: TableMode,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if self.database.active.as_deref() == Some(id) {
            self.open_list_selection(mode, w, cx);
        }
    }
}

pub(super) fn object_button(
    id: &'static str,
    icon: assets::IconName,
    label: &str,
    enabled: bool,
) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .icon(action_icon(icon, enabled).size(px(14.)))
        .label(tr(label).to_owned())
        .disabled(!enabled)
}
fn routine_request(
    kind: DriverKind,
    database: &str,
    schema: &str,
    name: &str,
    action: RoutineAction,
) -> BrowseRequest {
    if kind == DriverKind::Oracle {
        return BrowseRequest::OracleRoutine {
            table: TableRef {
                database: database.into(),
                schema: Some(schema.into()),
                name: name.into(),
            },
            action,
        };
    }
    let database = database.to_owned();
    let signature = if kind == DriverKind::SqlServer {
        format!(
            "{}.{}",
            quote_identifier(kind, schema),
            quote_identifier(kind, name)
        )
    } else {
        name.to_owned()
    };
    match action {
        RoutineAction::Definition => BrowseRequest::PgFunction {
            database,
            signature,
        },
        RoutineAction::Call => BrowseRequest::PgRoutineCall {
            database,
            signature,
        },
        RoutineAction::Drop => BrowseRequest::PgDropFunction {
            database,
            signature,
        },
    }
}
