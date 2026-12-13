use super::*;
use devkit::database::catalog::design::ItemGroup;
use devkit::database::catalog::edit::{CommitOutcome, EditValue, RowChange};
use devkit::database::catalog::{
    BrowseReply, BrowseRequest, Browser, CatalogNamespace, ElasticsearchFind,
    ElasticsearchIndexRequest, PgObjectKind, SqlObjectKind, SqliteObjectKind, TABLE_PAGE_SIZE,
    TableRef,
};
use gpui_kit::base::Selectable;
use gpui_kit::component::Size as ComponentSize;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};

mod catalog;
mod console;
mod designer;
mod editing;
mod elasticsearch;
mod find_panel;
mod grid_actions;
mod groups;
mod maintenance;
mod mongodb;
mod mysql;
mod objects;
mod postgres;
mod queries;
mod redis;
mod refresh;
#[cfg(test)]
mod result_preview_tests;
mod row_clipboard;
mod script_window;
mod sqlite;
mod table_actions;
mod table_data;
mod table_transaction;
mod table_view;
mod tabs;
#[cfg(test)]
pub(super) mod test_support;
#[cfg(test)]
mod tests;
mod transfer;
mod tree;

use designer::{NewTableDesign, TableDesigner};
use devkit::database::catalog::mysql_catalog::{
    DefinitionKind, Find as MysqlFind, Request as MysqlRequest,
};
use editing::{CellEditor, TableDraft};
use elasticsearch::ElasticsearchFindControls;
use objects::{CatalogClass, CatalogEditor, object_form, object_icon};
use queries::query_object;
pub(in crate::ui) use queries::sql_completion_bindings;
pub(super) use queries::{Chat2dbSidebar, QuerySchemaPicker};
use redis::{RedisFilter, RedisFilterControls};
use table_actions::{TableRename, TableTarget};

const TREE_ROW_HEIGHT: Pixels = px(20.);

fn database_group_icon(collapsed: bool) -> Img {
    use std::sync::LazyLock;
    static CLOSED: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            include_bytes!("../../../../assets/database-group-folder.svg").to_vec(),
        ))
    });
    static OPEN: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            include_bytes!("../../../../assets/database-group-folder-open.svg").to_vec(),
        ))
    });
    let folder = if collapsed { &CLOSED } else { &OPEN };
    img(Arc::clone(folder)).size(px(16.)).flex_none()
}

fn table_icon_button(
    id: &'static str,
    icon: assets::IconName,
    label: impl Into<SharedString>,
    enabled: bool,
) -> Button {
    let label = label.into();
    let label = SharedString::from(tr(label.as_ref()).to_owned());
    Button::new(id)
        .small()
        .ghost()
        .icon(action_icon(icon, enabled))
        .disabled(!enabled)
        .tooltip(label.clone())
        .accessibility_label(label)
}

fn preview_document(document: String, id: &'static str, window: &mut Window, cx: &mut App) {
    let editor = cx.new(|cx| {
        EditorState::new(window, cx)
            .language("json")
            .default_value(document)
    });
    dialogs::open(
        window,
        cx,
        dialogs::EDITOR,
        tr("查看文档"),
        move |dialog, window, _| {
            dialog.child(
                dialogs::body().child(
                    div()
                        .id(id)
                        .test_support()
                        .h(dialogs::editor_height(window))
                        .child(Editor::new(&editor).readonly(true).size_full()),
                ),
            )
        },
    );
}

fn database_grid_horizontal_scrollbar(
    id: &'static str,
    grid: &TableState<ResultGrid>,
    palette: Palette,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .w_full()
        .flex_none()
        .h(Scrollbar::width())
        .pl_3()
        .bg(palette.background)
        .child(
            Scrollbar::horizontal(&grid.horizontal_scroll_handle)
                .mode(ScrollbarMode::Always)
                .viewport_from_layout(),
        )
}

fn tree_menu_item(
    view: &WeakEntity<Workbench>,
    label: &str,
    icon: assets::IconName,
    action: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(tr(label).to_owned())
        .icon(action_icon(icon, true))
        .on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| action(this, window, cx));
        })
}

fn tree_menu(view: &WeakEntity<Workbench>, group: Option<String>, menu: PopupMenu) -> PopupMenu {
    let destination = group.clone();
    let menu = menu
        .item(tree_menu_item(
            view,
            "新建连接…",
            assets::IconName::Plug,
            move |this, window, cx| {
                this.database_actions()
                    .open_database_form(None, destination.clone(), window, cx);
            },
        ))
        .separator()
        .item(tree_menu_item(
            view,
            "新建组",
            assets::IconName::FolderPlus,
            |this, window, cx| {
                this.database_actions()
                    .open_database_group(None, window, cx);
            },
        ));
    if group.is_some() {
        return menu
            .menu_with_icon(
                "删除组",
                action_icon(assets::IconName::Trash, true),
                Box::new(DeleteDatabaseGroup),
            )
            .menu_with_icon(
                "重命名",
                action_icon(assets::IconName::FolderPen, true),
                Box::new(RenameDatabaseGroup),
            )
            .separator()
            .menu_with_icon(
                "刷新",
                action_icon(assets::IconName::RefreshCw, true),
                Box::new(RefreshDatabase),
            );
    }
    menu.separator().item(tree_menu_item(
        view,
        "刷新",
        assets::IconName::RefreshCw,
        |this, window, cx| {
            this.database_actions()
                .refresh_database_tree(None, window, cx);
        },
    ))
}

fn connection_menu(
    view: &WeakEntity<Workbench>,
    connection: &DatabaseConnection,
    menu: PopupMenu,
    cx: &App,
) -> PopupMenu {
    let item =
        |label,
         icon,
         action: fn(&mut DatabaseActions<'_>, &str, &mut Window, &mut Context<Workbench>)| {
            let id = connection.profile.id.clone();
            tree_menu_item(view, label, icon, move |this, window, cx| {
                action(&mut this.database_actions(), &id, window, cx)
            })
            .disabled(!connection.can_manage(cx))
        };
    let session = if connection.main.connected {
        item(
            "关闭连接",
            assets::IconName::Unplug,
            |db, id, window, cx| db.confirm_disconnect_database(id, window, cx),
        )
    } else {
        item(
            "打开连接",
            assets::IconName::Plug,
            |db, id, window, cx| db.connect_database(id, window, cx),
        )
    };
    let menu = menu
        .item(session)
        .separator()
        .item(item(
            "编辑连接",
            assets::IconName::SquarePen,
            |db, id, window, cx| db.open_database_form(Some(id), None, window, cx),
        ))
        .item(tree_menu_item(
            view,
            "新建连接…",
            assets::IconName::Plug,
            {
                let group = connection.profile.group.clone();
                let kind = connection.profile.config.connection_type();
                move |this, window, cx| {
                    this.database_actions()
                        .open_database_form(None, group.clone(), window, cx);
                    this.database_actions()
                        .select_database_form_type(kind, window, cx);
                }
            },
        ))
        .item(
            item(
                "删除连接",
                assets::IconName::Trash,
                |db, id, window, cx| db.confirm_remove_database(id, window, cx),
            )
            .action(Box::new(DeleteDatabaseConnection)),
        )
        .item(item(
            "复制连接…",
            assets::IconName::Copy,
            |db, id, window, cx| {
                let Some(index) = db.database.connection_index(id) else {
                    return;
                };
                let c = &db.database.connections[index];
                let group = c.profile.group.clone();
                let name = format!("{} - 副本", c.profile.name);
                db.open_database_form(Some(id), group, window, cx);
                if let Some(form) = db
                    .database
                    .form
                    .as_mut()
                    .filter(|f| f.editing.as_deref() == Some(id))
                {
                    form.editing = None;
                    form.name
                        .update(cx, |state, cx| state.set_value(name, window, cx));
                }
            },
        ));
    let menu = if let Some(show) = connection.profile.config.system_objects_visibility() {
        let id = connection.profile.id.clone();
        menu.check_side(gpui_kit::component::Side::Right)
            .separator()
            .item(
                tree_menu_item(
                    view,
                    "显示系统对象",
                    if show {
                        assets::IconName::Eye
                    } else {
                        assets::IconName::EyeOff
                    },
                    move |wb, w, cx| {
                        let Some(index) = wb.database.connection_index(&id) else {
                            return;
                        };
                        let c = &mut wb.database.connections[index];
                        c.profile.config.set_system_objects_visibility(!show);
                        c.refresh_database_pickers(w, cx);
                        c.refresh_schema_visibility(w, cx);
                        wb.persist(cx);
                        cx.notify();
                    },
                )
                .checked(show),
            )
    } else {
        menu
    };
    match connection.profile.config.kind() {
        DriverKind::Mysql => connection.mysql_menu(view, menu, None, cx),
        DriverKind::Mongodb => connection.mongo_connection_menu(view, menu),
        DriverKind::Postgres => connection
            .pg_catalog_menu(view, menu, None, None, cx)
            .separator()
            .item(connection.sql_script_item(view, None))
            .item(connection.catalog_refresh_item(view, None)),
        DriverKind::Sqlite => connection.sqlite_database_menu(view, menu.separator(), None),
        DriverKind::Redis => menu
            .separator()
            .item(connection.catalog_refresh_item(view, None)),
        DriverKind::Dameng => connection
            .pg_catalog_menu(view, menu, None, None, cx)
            .separator()
            .item(connection.sql_script_item(view, None))
            .item(connection.catalog_refresh_item(view, None)),
        DriverKind::Oracle => menu
            .separator()
            .item(connection.sql_script_item(view, None))
            .item(connection.catalog_refresh_item(view, None)),
        DriverKind::SqlServer => menu
            .separator()
            .item(connection.catalog_refresh_item(view, None)),
        DriverKind::Elasticsearch => menu
            .separator()
            .item(connection.new_query_item(view, ""))
            .item(connection.catalog_refresh_item(view, None)),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Section {
    Tables,
    Views,
    Functions,
    Queries,
    Collections,
    Keys,
    MaterializedViews,
    Indexes,
    Triggers,
}
impl Section {
    fn label(&self) -> &'static str {
        match self {
            Self::Tables => "表",
            Self::Views => "视图",
            Self::Functions => "函数",
            Self::Queries => "查询",
            Self::Collections => "集合",
            Self::Keys => "数据",
            Self::MaterializedViews => "物化视图",
            Self::Indexes => "索引",
            Self::Triggers => "触发器",
        }
    }
    fn icon(&self) -> assets::IconName {
        match self {
            Self::Tables => assets::IconName::Table,
            Self::Views => assets::IconName::PanelsTopLeft,
            Self::Functions => assets::IconName::SquareFunction,
            Self::Queries => assets::IconName::FileCode,
            Self::Collections => assets::IconName::Files,
            Self::Keys => assets::IconName::KeyRound,
            Self::MaterializedViews => assets::IconName::Layers,
            Self::Indexes => assets::IconName::KeyRound,
            Self::Triggers => assets::IconName::SquareFunction,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Object {
    Database(String),
    Schema {
        database: String,
        name: String,
    },
    Folder {
        database: String,
        section: Section,
    },
    PgFolder {
        database: String,
        schema: String,
        section: Section,
    },
    PgRelation {
        table: TableRef,
        section: Section,
    },
    PgFunction {
        database: String,
        schema: String,
        signature: String,
    },
    CatalogItem {
        database: String,
        section: Section,
        procedure: bool,
        name: String,
    },
    Query {
        database: String,
        index: usize,
        name: String,
    },
    Table(TableRef),
}
impl Object {
    fn sql_folder(database: &str, schema: Option<&str>, section: Section) -> Self {
        match schema {
            Some(schema) => Self::PgFolder {
                database: database.into(),
                schema: schema.into(),
                section,
            },
            None => Self::Folder {
                database: database.into(),
                section,
            },
        }
    }
    fn can_expand_in_tree(&self) -> bool {
        matches!(self, Self::Database(_) | Self::Schema { .. })
    }

    fn is_navigation_item(&self) -> bool {
        self.can_expand_in_tree() || matches!(self, Self::Folder { .. } | Self::PgFolder { .. })
    }

    fn connection_queries() -> Self {
        Self::Folder {
            database: String::new(),
            section: Section::Queries,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Database(name) | Self::Schema { name, .. } => name,
            Self::Folder { section, .. } | Self::PgFolder { section, .. } => section.label(),
            Self::CatalogItem { name, .. } | Self::Query { name, .. } => name,
            Self::PgFunction { signature, .. } => signature,
            Self::Table(table) | Self::PgRelation { table, .. } => &table.name,
        }
    }
    fn request(&self, kind: DriverKind) -> Option<BrowseRequest> {
        match self {
            Self::Database(database)
                if matches!(
                    kind,
                    DriverKind::Postgres | DriverKind::SqlServer | DriverKind::Oracle
                ) =>
            {
                Some(BrowseRequest::Namespaces {
                    database: Some(database.clone()),
                })
            }
            Self::Database(database) => Some(BrowseRequest::Tables {
                database: database.clone(),
                schema: None,
            }),
            Self::Schema { database, name } => Some(BrowseRequest::Tables {
                database: database.clone(),
                schema: Some(name.clone()),
            }),
            Self::PgFolder {
                database,
                schema,
                section,
            } => Some(match section {
                Section::Tables => BrowseRequest::Tables {
                    database: database.clone(),
                    schema: Some(schema.clone()),
                },
                Section::Views | Section::MaterializedViews | Section::Functions => {
                    BrowseRequest::PgObjects {
                        database: database.clone(),
                        schema: schema.clone(),
                        kind: match section {
                            Section::Views => PgObjectKind::View,
                            Section::MaterializedViews => PgObjectKind::MaterializedView,
                            _ => PgObjectKind::Function,
                        },
                    }
                }
                _ => return None,
            }),
            Self::Folder {
                database,
                section: Section::Tables,
            } if matches!(
                kind,
                DriverKind::Mysql | DriverKind::Sqlite | DriverKind::Dameng
            ) =>
            {
                Some(BrowseRequest::Tables {
                    database: database.clone(),
                    schema: None,
                })
            }
            Self::Folder {
                database,
                section: Section::Views,
            } if kind == DriverKind::Mysql => {
                Some(BrowseRequest::Mysql(MysqlRequest::Views(database.clone())))
            }
            Self::Folder {
                database,
                section:
                    section @ (Section::Views | Section::MaterializedViews | Section::Functions),
            } if kind == DriverKind::Dameng => Some(BrowseRequest::PgObjects {
                database: database.clone(),
                schema: database.clone(),
                kind: match section {
                    Section::Views => PgObjectKind::View,
                    Section::MaterializedViews => PgObjectKind::MaterializedView,
                    _ => PgObjectKind::Function,
                },
            }),
            Self::Folder {
                database,
                section: Section::Functions,
            } if kind == DriverKind::Mysql => Some(BrowseRequest::Mysql(MysqlRequest::Routines(
                database.clone(),
            ))),
            Self::Folder {
                database,
                section: Section::Functions,
            } if kind == DriverKind::Mongodb => Some(BrowseRequest::Mongo(
                devkit::database::catalog::mongo::Operation::ListFunctions(database.clone()),
            )),
            Self::Folder { section, .. } if kind == DriverKind::Sqlite => {
                section.sqlite_kind().map(BrowseRequest::SqliteObjects)
            }
            Self::Folder { database, section } => Some(BrowseRequest::SqlObjects {
                database: database.clone(),
                kind: match section {
                    Section::Views => SqlObjectKind::View,
                    Section::Functions => SqlObjectKind::Function,
                    _ => return None,
                },
            }),
            _ => None,
        }
    }
}
struct Node {
    id: u64,
    system: bool,
    can_open: bool,
    object: Object,
    expanded: bool,
    loaded: bool,
    loading: bool,
    error: Option<String>,
    children: Vec<Node>,
    details: Vec<String>,
    redis_key_count: Option<u64>,
}
impl Node {
    fn query(index: usize, draft: &SqlDraft) -> Self {
        let mut node = Self::new(query_object(index, draft));
        node.details = vec![
            draft.modified_at.map_or_else(String::new, |date| {
                date.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            }),
            format!("{} B", draft.command.len()),
        ];
        node
    }
    fn new(object: Object) -> Self {
        Self {
            id: rand::random(),
            system: false,
            can_open: true,
            object,
            expanded: false,
            loaded: false,
            loading: false,
            error: None,
            children: Vec::new(),
            details: Vec::new(),
            redis_key_count: None,
        }
    }
    fn element_id(&self) -> SharedString {
        format!("database-object-{}", self.id).into()
    }
    fn find<'a>(nodes: &'a [Node], object: &Object) -> Option<&'a Node> {
        nodes.iter().find_map(|node| {
            if &node.object == object {
                Some(node)
            } else {
                Self::find(&node.children, object)
            }
        })
    }
    fn find_mut<'a>(nodes: &'a mut [Node], object: &Object) -> Option<&'a mut Node> {
        for node in nodes {
            if &node.object == object {
                return Some(node);
            }
            if let Some(found) = Self::find_mut(&mut node.children, object) {
                return Some(found);
            }
        }
        None
    }
    fn loading(&self) -> bool {
        self.loading || self.children.iter().any(Self::loading)
    }
    fn collapse(&mut self) {
        self.expanded = false;
        for child in self
            .children
            .iter_mut()
            .filter(|child| child.object.can_expand_in_tree())
        {
            child.collapse();
        }
    }
    fn find_id_mut(nodes: &mut [Node], id: u64) -> Option<&mut Node> {
        for node in nodes {
            if node.id == id {
                return Some(node);
            }
            if let Some(found) = Self::find_id_mut(&mut node.children, id) {
                return Some(found);
            }
        }
        None
    }
}
impl DatabaseConnection {
    pub(super) fn shows_system_objects(&self) -> bool {
        self.profile.config.system_objects_visibility() == Some(true)
    }

    fn visible_node(&self, node: &Node) -> bool {
        !node.system || self.shows_system_objects()
    }

    fn matches_search(&self, query: &str) -> bool {
        if query.is_empty() || self.profile.name.to_lowercase().contains(query) {
            return true;
        }
        if let ConnectionConfig::Sqlite(config) = &self.profile.config {
            return config.path.to_string_lossy().to_lowercase().contains(query);
        }
        let (host, port, user, _) = self.profile.config.endpoint();
        format!("{}:{port}", host.to_lowercase()).contains(query)
            || user.to_lowercase().contains(query)
    }

    fn new_query_item(&self, view: &WeakEntity<Workbench>, database: &str) -> PopupMenuItem {
        let id = self.profile.id.clone();
        let disabled =
            !self.main.connected || self.main.working() || self.browse.changing_database(database);
        let generation = self.generation;
        let database = database.to_owned();
        tree_menu_item(
            view,
            "新建查询",
            assets::IconName::FilePlus,
            move |this, window, cx| {
                let Some(index) = this.database.connection_index(&id) else {
                    return;
                };
                let c = &this.database.connections[index];
                if c.generation != generation || c.main.working() {
                    return;
                }
                this.database_actions()
                    .new_sql_query(&id, &database, window, cx);
            },
        )
        .disabled(disabled)
    }

    fn catalog_scope_ready(&self, database: Option<&str>) -> bool {
        self.main.connected
            && !self.browse.working()
            && database.is_none_or(|name| {
                Node::find(&self.browse.nodes, &Object::Database(name.to_owned()))
                    .is_some_and(|node| node.loaded)
            })
    }

    fn sql_script_item(
        &self,
        view: &WeakEntity<Workbench>,
        database: Option<&str>,
    ) -> PopupMenuItem {
        let enabled = self.catalog_scope_ready(database);
        let scope = database.map(str::to_owned);
        let target = TableTarget::new(
            self,
            &TableRef {
                database: scope.clone().unwrap_or_else(|| {
                    if self.profile.config.kind() == DriverKind::Mysql {
                        String::new()
                    } else {
                        self.profile.config.database()
                    }
                }),
                schema: None,
                name: String::new(),
            },
        );
        tree_menu_item(
            view,
            &format!(
                "{}…",
                script_window::script_title(self.profile.config.kind())
            ),
            assets::IconName::FileCode,
            move |this, window, cx| {
                if target
                    .connection(&this.database)
                    .is_some_and(|c| c.catalog_scope_ready(scope.as_deref()))
                {
                    this.database_actions()
                        .open_sql_script(target.clone(), window, cx);
                }
            },
        )
        .disabled(!enabled)
    }

    fn query_nodes(&self, database: &str) -> Vec<Node> {
        self.queries
            .saved
            .iter()
            .filter(|(_, query)| query.database == database && query.schema.is_none())
            .map(|(&i, draft)| Node::query(i, draft))
            .collect()
    }

    fn connection_queries(&self) -> Node {
        let mut node = Node::new(Object::connection_queries());
        node.children = self.saved_query_nodes(&node.object);
        node.loaded = true;
        node
    }

    fn table_designer_available(&self, table: &TableRef) -> bool {
        if self.profile.config.kind() == DriverKind::Oracle {
            let Some(schema) = &table.schema else {
                return false;
            };
            let owner = Object::Schema {
                database: table.database.clone(),
                name: schema.clone(),
            };
            return !self.is_pg_relation(table)
                && !Node::find(&self.browse.nodes, &owner).is_some_and(|node| node.system);
        }
        self.profile.config.kind().has_table_designer()
            && !(self.profile.config.kind() == DriverKind::Dameng
                && (table.database == "SYS" || self.is_pg_relation(table)))
    }

    fn sql_sections(&mut self, database: &str, tables: Vec<Node>) -> Vec<Node> {
        let mut tables = tables;
        let sections: &[Section] = if self.profile.config.kind() == DriverKind::Sqlite {
            &[
                Section::Tables,
                Section::Views,
                Section::Indexes,
                Section::Triggers,
                Section::Queries,
            ]
        } else if self.profile.config.kind() == DriverKind::Dameng {
            &[
                Section::Tables,
                Section::Views,
                Section::MaterializedViews,
                Section::Functions,
                Section::Queries,
            ]
        } else {
            &[
                Section::Tables,
                Section::Views,
                Section::Functions,
                Section::Queries,
            ]
        };
        sections
            .iter()
            .cloned()
            .map(|section| {
                let mut node = Node::new(Object::Folder {
                    database: database.into(),
                    section: section.clone(),
                });
                match section {
                    Section::Tables => {
                        node.loaded = true;
                        node.children = std::mem::take(&mut tables);
                    }
                    Section::Queries => {
                        node.loaded = true;
                        node.children = self.query_nodes(database);
                    }
                    _ => {}
                }
                node
            })
            .collect()
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum TableMode {
    Data,
    Structure,
}
struct TablePage {
    tab_order: u64,
    object: TableRef,
    mysql_find: MysqlFind,
    sql_find_panel: find_panel::SqlFindPanel,
    mongo_find_inputs: Option<find_panel::FindEditors>,
    sql_view: bool,
    mongo_find: Option<devkit::database::catalog::mongo::Find>,
    mongo_options: Option<Result<serde_json::Value, String>>,
    mongo_designer: Option<mongodb::CollectionDesigner>,
    redis_filter: Option<RedisFilterControls>,
    es_find: Option<ElasticsearchFindControls>,
    mongo_fields: bool,
    mongo_view: bool,
    show_find: bool,
    show_columns: bool,
    row_size: ComponentSize,
    transaction: Option<devkit::database::catalog::transaction::TableTransaction>,
    hidden_columns: std::collections::HashSet<String>,
    token: u64,
    mode: TableMode,
    data: Option<(ResultSet, u64, bool)>,
    page_cursors: Option<devkit::database::catalog::PageCursors>,
    structure: Option<(ResultSet, ResultSet)>,
    sqlite_design_writable: bool,
    sqlite_design_object: Option<(ItemGroup, Option<String>)>,
    structure_index: usize,
    designer: Option<TableDesigner>,
    grid: Entity<TableState<ResultGrid>>,
    busy: bool,
    error: Option<String>,
    draft: Option<TableDraft>,
    editor: Option<CellEditor>,
    submitting: bool,
    uncertain: bool,
    notice: Option<String>,
    _selection: Subscription,
}

enum TableFind {
    Mysql(MysqlFind),
    Mongo(devkit::database::catalog::mongo::Find),
    Redis(RedisFilter),
    Elasticsearch(ElasticsearchFind),
}
enum TableLoad {
    Current,
    Filter(TableFind),
    AfterRecordWrite,
}
impl TablePage {
    fn tab_title(&self, profile: &ConnectionProfile) -> String {
        let object = &self.object;
        let connection = match &profile.config {
            ConnectionConfig::Mysql { server, .. }
            | ConnectionConfig::Mariadb { server, .. }
            | ConnectionConfig::Postgres { server, .. }
            | ConnectionConfig::Kingbase { server, .. }
            | ConnectionConfig::Dameng { server, .. }
            | ConnectionConfig::SqlServer { server, .. }
            | ConnectionConfig::Oracle { server, .. } => {
                format!("{} {}", server.host, server.port)
            }
            ConnectionConfig::Sqlite(_) => profile.name.clone(),
            ConnectionConfig::Redis(_) => {
                return format!("(所有数据) @{} ({}) - 数据", object.database, profile.name);
            }
            ConnectionConfig::Mongodb(server) if !self.mongo_view => {
                format!("{} {}", server.host, server.port)
            }
            ConnectionConfig::Elasticsearch(server) => {
                format!("{} {}", server.host, server.port)
            }
            ConnectionConfig::Mongodb(_) => {
                return object.name.clone();
            }
        };
        let database = match &object.schema {
            Some(schema) => format!("{}.{schema}", object.database),
            None => object.database.clone(),
        };
        let kind = if matches!(profile.config, ConnectionConfig::Mongodb(_)) {
            "集合"
        } else if matches!(profile.config, ConnectionConfig::Elasticsearch(_)) {
            "索引"
        } else if self.sql_view {
            "视图"
        } else {
            "表"
        };
        format!("{} @{database} ({connection}) - {kind}", object.name)
    }

    fn selected_data(&self) -> ResultSet {
        match self.mode {
            TableMode::Data => self
                .draft
                .as_ref()
                .map_or_else(ResultSet::default, |draft| {
                    let data = draft.display();
                    if self.mongo_fields && draft.kind == DriverKind::Mongodb {
                        mongodb::document_fields(data)
                    } else if draft.kind == DriverKind::Elasticsearch {
                        elasticsearch::document_fields(data)
                    } else {
                        data
                    }
                }),
            TableMode::Structure => self
                .structure
                .as_ref()
                .map(|(columns, indexes)| match self.structure_index {
                    0 | mongodb::SAMPLE_PART => columns.clone(),
                    1 => indexes.clone(),
                    _ => ResultSet::default(),
                })
                .unwrap_or_default(),
        }
    }
    fn refresh_grid(&self, cx: &mut App) {
        let data = self.selected_data();
        self.grid.update(cx, |grid, cx| {
            let visible = data
                .columns
                .iter()
                .enumerate()
                .filter_map(|(index, name)| (!self.hidden_columns.contains(name)).then_some(index))
                .collect::<Vec<_>>();
            let visible = (self.mode == TableMode::Data
                && !visible.is_empty()
                && visible.len() < data.columns.len())
            .then_some(visible);
            if grid.delegate().visible_columns != visible
                || grid.delegate().data.columns != data.columns
            {
                grid.clear_selection(cx);
            }
            grid.delegate_mut().visible_columns = visible;
            grid.delegate_mut().data = data;
            grid.delegate_mut().table_data = self.mode == TableMode::Data;
            grid.delegate_mut().inline_cell = self.editor.as_ref().map(CellEditor::inline_input);
            grid.delegate_mut().default_cells = self
                .draft
                .as_ref()
                .filter(|draft| self.mode == TableMode::Data && draft.kind.language() == "sql")
                .map(TableDraft::default_cells)
                .unwrap_or_default();
            grid.delegate_mut().compact_json = self.mode == TableMode::Data
                && self
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.kind.language() != "sql");
            grid.delegate_mut().row_marks = if self.mode == TableMode::Data {
                self.draft
                    .as_ref()
                    .map(TableDraft::marks)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            grid.refresh(cx);
        });
    }
    fn pending(&self) -> bool {
        self.data_pending() || self.transaction.is_some() || self.design_dirty()
    }
    fn design_dirty(&self) -> bool {
        self.designer.as_ref().is_some_and(TableDesigner::dirty)
            || self
                .mongo_designer
                .as_ref()
                .is_some_and(mongodb::CollectionDesigner::dirty)
    }
    fn data_pending(&self) -> bool {
        self.draft.as_ref().is_some_and(TableDraft::pending)
            || self.editor.is_some()
            || self.uncertain
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum DatabasePage {
    #[default]
    Objects,
    Query(Option<usize>),
    Table(usize),
    NewTable(usize),
    NewCollection(usize),
    CatalogEditor(usize),
}
#[derive(Default)]
pub(super) struct ConnectionBrowser {
    mongo_show_system: bool,
    pg_function_loading: bool,
    rename: Option<TableRename>,
    changing_table: Option<TableRef>,
    session: Option<Browser>,
    expanded: bool,
    loading: bool,
    error: Option<String>,
    nodes: Vec<Node>,
    selected: Option<Object>,
    list_selection: Option<Object>,
    index_panel: Option<elasticsearch::IndexPanel>,
    index_alias_write: bool,
    tables: Vec<TablePage>,
    designs: BTreeMap<usize, NewTableDesign>,
    design_column_widths: BTreeMap<(usize, usize), f32>,
    design_column_resize_origin: Option<Pixels>,
    new_collections: BTreeMap<usize, mongodb::NewCollectionDraft>,
    next_design: usize,
    catalog_editors: BTreeMap<usize, CatalogEditor>,
    next_catalog_editor: usize,
    pub(super) page: DatabasePage,
}
impl ConnectionBrowser {
    pub(super) fn changing_database(&self, database: &str) -> bool {
        self.changing_table
            .as_ref()
            .is_some_and(|target| target.name.is_empty() && target.database == database)
    }

    fn changing_object(&self, table: &TableRef) -> bool {
        self.changing_table.as_ref() == Some(table) || self.changing_database(&table.database)
    }
    pub(super) fn clear_selection(&mut self) {
        self.selected = None;
        self.list_selection = None;
        self.index_panel = None;
        self.rename = None;
    }
    fn retain_catalog_selection(&mut self) {
        if self
            .selected
            .as_ref()
            .is_some_and(|object| Node::find(&self.nodes, object).is_none())
        {
            self.clear_selection();
        } else if self.list_selection.as_ref().is_some_and(|object| {
            !self
                .listed_nodes()
                .iter()
                .any(|node| &node.object == object)
        }) {
            self.list_selection = None;
            self.index_panel = None;
            self.rename = None;
        }
    }
    pub(super) fn pending(&self, cx: &App) -> bool {
        self.tables.iter().any(TablePage::pending)
            || self.designs.values().any(|d| d.edited(cx))
            || self.new_collections.values().any(|d| d.edited(cx))
            || self.catalog_editors.values().any(|editor| editor.dirty(cx))
    }
    pub(super) fn submitting(&self) -> bool {
        self.changing_table.is_some()
            || self.index_alias_write
            || self.catalog_editors.values().any(|editor| editor.busy)
            || self.tables.iter().any(|table| table.submitting)
    }

    pub(super) fn working(&self) -> bool {
        self.submitting()
            || self.pg_function_loading
            || self.loading
            || self.nodes.iter().any(Node::loading)
            || self.tables.iter().any(|table| table.busy)
    }
    fn active_table(&self) -> Option<usize> {
        if let DatabasePage::Table(index) = self.page {
            Some(index)
        } else {
            None
        }
    }
    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) -> bool {
        if let DatabasePage::NewCollection(key) = self.page
            && let Some(draft) = self.new_collections.get(&key)
        {
            draft.focus.focus(window, cx);
            return true;
        }
        if let DatabasePage::CatalogEditor(key) = self.page
            && let Some(draft) = self.catalog_editors.get(&key)
        {
            draft.focus(window, cx);
            return true;
        }
        if let DatabasePage::NewTable(key) = self.page
            && let Some(design) = self.designs.get(&key)
        {
            design.name.read(cx).focus_handle(cx).focus(window, cx);
            return true;
        }
        if let Some(table) = self.active_table().and_then(|index| self.tables.get(index)) {
            if let Some(editor) = &table.editor {
                editor.focus_handle(cx).focus(window, cx);
                return true;
            }
            table.grid.read(cx).focus_handle(cx).focus(window, cx);
            true
        } else {
            false
        }
    }
}
pub(super) struct GroupEditor {
    member: Option<String>,
    id: Option<String>,
    name: Entity<InputState>,
    error: String,
    _subscription: Subscription,
}
#[derive(Clone)]
struct ConnectionDrag {
    id: String,
    name: String,
}
impl Render for ConnectionDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::new(cx.global::<Theme>().mode.is_dark());
        div()
            .px_3()
            .py_2()
            .rounded_md()
            .shadow_lg()
            .bg(palette.panel)
            .text_color(palette.text)
            .child(self.name.clone())
    }
}

impl Workbench {
    fn toggle_database_connection(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.select_connection(&id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if !connection.main.connected {
            self.database_actions().connect_database(&id, window, cx);
        } else {
            connection.browse.expanded = !connection.browse.expanded;
            self.database.sidebar.connection_focus.focus(window, cx);
        }
        self.persist(cx);
        cx.notify();
    }
}

impl DatabaseActions<'_> {
    fn select_database_object(
        &mut self,
        id: String,
        object: Object,
        toggle: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.select_connection(&id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        connection.browse.selected = Some(object.clone());
        connection.browse.list_selection = None;
        connection.browse.rename = None;
        connection.browse.page = DatabasePage::Objects;
        if let Some(node) = Node::find_mut(&mut connection.browse.nodes, &object) {
            let expandable = object.can_expand_in_tree();
            if expandable && toggle {
                node.expanded = !node.loaded || !node.expanded;
            }
            if (!expandable || node.expanded) && !node.loaded && !node.loading {
                self.load_database_catalog(id, Some(object), window, cx);
            }
        }
        cx.notify();
    }
    fn set_database_open(
        &mut self,
        connection_id: &str,
        node_id: u64,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(connection_id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        let Some(node) = Node::find_id_mut(&mut connection.browse.nodes, node_id) else {
            return;
        };
        if !connection.main.connected || node.loaded == open || node.loading {
            return;
        }
        if open {
            let object = node.object.clone();
            self.select_database_object(connection_id.to_owned(), object, true, window, cx);
        } else {
            node.loaded = false;
            node.expanded = false;
            node.children.clear();
            node.error = None;
            cx.notify();
        }
    }
    fn activate_database_page(
        &mut self,
        id: &str,
        page: DatabasePage,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        self.database.active = Some(id.to_owned());
        self.database.selected_group = None;
        self.database.connections[index].browse.page = page;
        self.database.focus(window, cx);
        cx.notify();
    }

    fn close_database_page(
        &mut self,
        id: &str,
        page: DatabasePage,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        match page {
            DatabasePage::Table(_) | DatabasePage::NewTable(_) | DatabasePage::NewCollection(_) => {
                self.close_database_table_or_design(id, page, window, cx)
            }
            DatabasePage::CatalogEditor(key) => self.close_catalog_editor(id, key, window, cx),
            DatabasePage::Query(Some(query)) => self.close_sql_query(id, query, window, cx),
            DatabasePage::Query(None) => {
                let Some(index) = self.database.connection_index(id) else {
                    return;
                };
                let connection = &mut self.database.connections[index];
                if connection.main.working() {
                    return;
                }
                connection.main.tab_order = None;
                if connection.browse.page == page {
                    connection.browse.page = DatabasePage::Objects;
                    if self.database.active.as_deref() == Some(id) {
                        self.database.focus(window, cx);
                    }
                }
                cx.notify();
            }
            DatabasePage::Objects => {}
        }
    }
}

impl DatabaseView<'_> {
    pub(super) fn database_pages(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let page = self
            .database
            .index()
            .map_or(DatabasePage::Objects, |index| {
                self.database.connections[index].browse.page
            });
        let mut tabs = Vec::new();
        for connection in &self.database.connections {
            self.collect_database_tabs(connection, &mut tabs, cx);
        }
        tabs.sort_unstable_by_key(|(order, _)| *order);
        self.database.tabs.reveal_active(&tabs);
        let palette = Palette::new(self.dark);
        let tab_count = tabs.len();
        let view = cx.entity().downgrade();
        div()
            .id("database-pages")
            .test_support()
            .flex()
            .flex_none()
            .min_h(WORKSPACE_HEADER_HEIGHT)
            .overflow_x_scroll()
            .track_scroll(&self.database.tabs.scroll)
            .bg(palette.background)
            .border_b_1()
            .border_color(palette.border)
            .child(
                Button::new("database-objects-page")
                    .ghost()
                    .small()
                    .flex_none()
                    .h_auto()
                    .label(tr("对象"))
                    .when(page == DatabasePage::Objects, |button| {
                        button.selected(true)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(index) = this.database.index() {
                            this.database.connections[index].browse.page = DatabasePage::Objects;
                            this.database.focus(window, cx);
                            cx.notify();
                        }
                    })),
            )
            .children(tabs.into_iter().enumerate().map(|(index, (order, tab))| {
                let view = view.clone();
                div()
                    .id(("database-tab", order))
                    .flex()
                    .flex_none()
                    .child(tab)
                    .context_menu(move |menu, _, cx| {
                        Self::database_tab_menu(&view, menu, order, index, tab_count, cx)
                    })
            }))
            .into_any_element()
    }

    fn collect_database_tabs(
        &self,
        connection: &DatabaseConnection,
        tabs: &mut Vec<(u64, AnyElement)>,
        cx: &mut Context<Workbench>,
    ) {
        use gpui_kit::ElementId;

        let id = SharedString::from(connection.profile.id.clone());
        let active = self.database.active.as_deref() == Some(id.as_ref());
        let browse = &connection.browse;
        let kind = connection.profile.config.kind();
        let palette = Palette::new(self.dark);
        tabs.extend(connection.tab_pages().map(|(order, tab)| {
            let (tab_id, close_id, label, pending, icon): (ElementId, ElementId, _, _, _) =
                match tab {
                    DatabasePage::Query(Some(query)) => {
                        let pane = &connection.query_tabs[&query];
                        return (
                            order,
                            self.sql_query_tab(connection, query, pane, active, cx),
                        );
                    }
                    DatabasePage::Query(None) => (
                        "database-query-page".into(),
                        "database-close-http".into(),
                        kind.command_label().to_owned(),
                        false,
                        None,
                    ),
                    DatabasePage::Table(index) => {
                        let table = &browse.tables[index];
                        (
                            ("database-table-page", index).into(),
                            ("database-close-table", index).into(),
                            table.tab_title(&connection.profile),
                            table.pending(),
                            Some(object_icon(kind)),
                        )
                    }
                    DatabasePage::NewTable(key) => (
                        ("database-new-table-page", key).into(),
                        ("database-close-design", key).into(),
                        format!("新建表 {}", key + 1),
                        false,
                        None,
                    ),
                    DatabasePage::NewCollection(key) => {
                        let draft = &browse.new_collections[&key];
                        (
                            ("database-new-collection-page", key).into(),
                            ("database-close-collection-design", key).into(),
                            format!("无标题 · {} · 集合", draft.database),
                            draft.edited(cx),
                            Some(object_icon(DriverKind::Mongodb)),
                        )
                    }
                    DatabasePage::CatalogEditor(key) => (
                        ("database-catalog-editor-page", key).into(),
                        ("database-close-catalog-editor", key).into(),
                        browse.catalog_editors[&key].tab_label(cx),
                        false,
                        None,
                    ),
                    DatabasePage::Objects => unreachable!(),
                };
            let select = id.clone();
            let close = id.clone();
            let middle_close = id.clone();
            let element = div()
                .id(tab_id)
                .test_support()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .pl_2()
                .pr_1()
                .border_r_1()
                .border_color(palette.border)
                .cursor_pointer()
                .bg(if active && browse.page == tab {
                    palette.tint
                } else {
                    palette.background
                })
                .when_some(icon, |el, icon| {
                    let title = if pending {
                        format!("{label} *")
                    } else {
                        label.clone()
                    };
                    el.max_w(px(256.))
                        .aria_label(title.clone())
                        .child(Icon::new(icon).size(px(14.)).text_color(palette.accent))
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(title.clone())
                                .build(window, cx)
                        })
                })
                .child(
                    Label::new(label)
                        .min_w_0()
                        .text_size(ui_px(12.))
                        .text_ellipsis(),
                )
                .when(pending, |el| {
                    el.child(div().flex_none().text_size(ui_px(12.)).child("*"))
                })
                .child(
                    Button::new(close_id)
                        .icon(action_icon(
                            assets::IconName::X,
                            tab != DatabasePage::Query(None) || !connection.main.working(),
                        ))
                        .accessibility_label(tr("关闭"))
                        .ghost()
                        .small()
                        .disabled(tab == DatabasePage::Query(None) && connection.main.working())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.database_actions()
                                .close_database_page(&close, tab, window, cx);
                        })),
                )
                .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        cx.stop_propagation();
                        this.database_actions()
                            .close_database_page(&middle_close, tab, window, cx);
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.database_actions()
                        .activate_database_page(&select, tab, window, cx);
                }));
            (order, element.into_any_element())
        }));
    }
}

impl DatabaseTabs {
    fn reveal_active<T>(&self, tabs: &[(u64, T)]) {
        let tab_to_reveal = self
            .reveal
            .take()
            .and_then(|order| tabs.binary_search_by_key(&order, |(order, _)| *order).ok());
        if let Some(index) = tab_to_reveal {
            // The Objects button is the scroll container's first child.
            self.scroll.scroll_to_item(index + 1);
        }
        let last_revealed = &self.last_revealed;
        if let Some((order, _)) = tabs.last()
            && last_revealed.get().is_none_or(|revealed| *order > revealed)
        {
            last_revealed.set(Some(*order));
            if tab_to_reveal.is_none() {
                // GPUI clamps the offset to the right edge using the new layout width.
                self.scroll.set_offset(point(Pixels::MIN, Pixels::ZERO));
            }
        }
    }
}
