use super::super::{mongodb::mongo_target, transfer::Direction, *};
use super::actions::object_button;
use assets::IconName as I;
use devkit::database::catalog::TableChange;

impl DatabaseView<'_> {
    pub(super) fn table_list_toolbar(
        &self,
        connection: &DatabaseConnection,
        scope: Option<&Object>,
        cx: &mut Context<Workbench>,
    ) -> Option<AnyElement> {
        let kind = connection.profile.config.kind();
        let mongo = kind == DriverKind::Mongodb;
        let create = match (kind, scope) {
            (DriverKind::Mongodb, scope) => {
                let database = match scope {
                    Some(
                        Object::Database(database)
                        | Object::Folder {
                            database,
                            section: Section::Collections,
                        },
                    ) => Some(database.as_str()),
                    None => None,
                    _ => return None,
                };
                let target = database.map(|db| TableTarget::new(connection, &mongo_target(db, "")));
                object_button(
                    "mongo-new-collection",
                    I::CirclePlus,
                    "新建集合",
                    database.is_some_and(|db| connection.catalog_scope_ready(Some(db))),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(target) = &target {
                        this.database_actions()
                            .open_new_collection_design(target, window, cx);
                    }
                }))
            }
            (
                DriverKind::Mysql | DriverKind::Postgres | DriverKind::Sqlite,
                None | Some(Object::Database(_)),
            )
            | (
                DriverKind::Mysql | DriverKind::Sqlite,
                Some(Object::Folder {
                    section: Section::Tables,
                    ..
                }),
            )
            | (
                DriverKind::Postgres | DriverKind::Oracle,
                Some(
                    Object::Schema { .. }
                    | Object::PgFolder {
                        section: Section::Tables,
                        ..
                    },
                ),
            ) => {
                let folder = scope.and_then(|scope| connection.table_design_folder(scope));
                let id = connection.profile.id.clone();
                let generation = connection.generation;
                object_button(
                    "object-new-table",
                    I::CirclePlus,
                    "新建表",
                    folder.is_some(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(folder) = &folder {
                        this.database_actions()
                            .open_new_table(&id, generation, folder, window, cx);
                    }
                }))
            }
            _ => return None,
        };
        let selected = scope
            .and_then(|_| connection.object_list_selection(cx))
            .and_then(|object| {
                let Object::Table(table) = object else {
                    return None;
                };
                connection
                    .browse
                    .catalog
                    .listed_nodes()
                    .iter()
                    .any(|node| &node.object == object)
                    .then(|| TableTarget::new(connection, table))
            });
        let can_design = selected
            .as_ref()
            .is_some_and(|target| !mongo || connection.mongo_collection_can_change(&target.table));
        let can_transfer = selected
            .as_ref()
            .is_some_and(|target| target.can_change(connection));
        let can_change = can_design && can_transfer;
        let open = selected.clone();
        let design = selected.clone();
        let drop = selected.clone();
        let (open_label, design_label, drop_label) = if mongo {
            ("打开集合", "设计集合", "删除集合")
        } else {
            ("打开表", "设计表", "删除表")
        };

        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    object_button(
                        "object-open-table",
                        I::FolderOpen,
                        open_label,
                        open.is_some(),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(target) = open
                            .as_ref()
                            .filter(|t| t.connection(&this.database).is_some())
                        {
                            this.database_actions().open_database_table(
                                target.connection.clone(),
                                target.table.clone(),
                                window,
                                cx,
                            );
                        }
                    })),
                )
                .child(
                    object_button(
                        "object-design-table",
                        I::SquarePen,
                        design_label,
                        can_design,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(target) = design
                            .as_ref()
                            .filter(|t| t.connection(&this.database).is_some())
                        {
                            if mongo {
                                target.open_mongo_structure(this, 0, window, cx);
                            } else {
                                this.database_actions().open_database_table_mode(
                                    target.connection.clone(),
                                    target.table.clone(),
                                    TableMode::Structure,
                                    window,
                                    cx,
                                );
                            }
                        }
                    })),
                )
                .child(create)
                .child(
                    object_button("object-drop-table", I::CircleMinus, drop_label, can_change)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(target) = drop.clone() {
                                this.database_actions().prompt_table_change(
                                    target,
                                    TableChange::Drop,
                                    window,
                                    cx,
                                );
                            }
                        })),
                )
                .children(
                    [
                        (
                            Direction::Import,
                            "object-import-data",
                            I::Upload,
                            "导入向导",
                            can_change,
                        ),
                        (
                            Direction::Export,
                            "object-export-data",
                            I::Download,
                            "导出向导",
                            can_transfer,
                        ),
                    ]
                    .into_iter()
                    .map(|(direction, id, icon, label, enabled)| {
                        let target = selected.clone();
                        object_button(id, icon, label, enabled).on_click(cx.listener(
                            move |this, _, window, cx| {
                                if let Some(target) = target.clone() {
                                    if mongo {
                                        this.database_actions().choose_mongo_format(
                                            target,
                                            direction == Direction::Import,
                                            window,
                                            cx,
                                        );
                                    } else {
                                        this.database_actions()
                                            .choose_transfer_format(target, direction, window, cx);
                                    }
                                }
                            },
                        ))
                    }),
                )
                .into_any_element(),
        )
    }
}
