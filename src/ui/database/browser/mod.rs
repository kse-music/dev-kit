use super::*;
use devkit::database::catalog::design::ItemGroup;
use devkit::database::catalog::edit::{CommitOutcome, EditMetadata, EditValue, RowChange};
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

mod console;
mod designer;
mod editing;
mod elasticsearch;
mod find_panel;
mod grid_actions;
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
mod table_transaction;
mod tabs;
#[cfg(test)]
pub(super) mod test_support;
#[cfg(test)]
mod tests;
mod transfer;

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

fn database_group_icon() -> Img {
    static FOLDER: std::sync::LazyLock<Arc<Image>> = std::sync::LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            include_bytes!("../../../../assets/database-group-folder.svg").to_vec(),
        ))
    });
    img(FOLDER.clone()).size(px(16.)).flex_none()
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
                this.open_database_form(None, destination.clone(), window, cx);
            },
        ))
        .separator()
        .item(tree_menu_item(
            view,
            "新建组",
            assets::IconName::FolderPlus,
            |this, window, cx| {
                this.open_database_group(None, window, cx);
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
            this.refresh_database_tree(None, window, cx);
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
        |label, icon, action: fn(&mut Workbench, &str, &mut Window, &mut Context<Workbench>)| {
            let id = connection.profile.id.clone();
            tree_menu_item(view, label, icon, move |this, window, cx| {
                action(this, &id, window, cx)
            })
            .disabled(!connection.can_manage(cx))
        };
    let session = if connection.main.connected {
        item(
            "关闭连接",
            assets::IconName::Unplug,
            Workbench::confirm_disconnect_database,
        )
    } else {
        item(
            "打开连接",
            assets::IconName::Plug,
            Workbench::connect_database,
        )
    };
    let menu = menu
        .item(session)
        .separator()
        .item(item(
            "编辑连接",
            assets::IconName::SquarePen,
            |this, id, window, cx| this.open_database_form(Some(id), None, window, cx),
        ))
        .item(tree_menu_item(
            view,
            "新建连接…",
            assets::IconName::Plug,
            {
                let group = connection.profile.group.clone();
                let kind = connection.profile.config.connection_type();
                move |this, window, cx| {
                    this.open_database_form(None, group.clone(), window, cx);
                    this.select_database_form_type(kind, window, cx);
                }
            },
        ))
        .item(
            item(
                "删除连接",
                assets::IconName::Trash,
                Workbench::confirm_remove_database,
            )
            .action(Box::new(DeleteDatabaseConnection)),
        )
        .item(item(
            "复制连接…",
            assets::IconName::Copy,
            |this, id, window, cx| {
                let Some(index) = this.database.connection_index(id) else {
                    return;
                };
                let c = &this.database.connections[index];
                let group = c.profile.group.clone();
                let name = format!("{} - 副本", c.profile.name);
                this.open_database_form(Some(id), group, window, cx);
                if let Some(form) = this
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
                this.new_sql_query(&id, &database, window, cx);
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
                    .connection(this)
                    .is_some_and(|c| c.catalog_scope_ready(scope.as_deref()))
                {
                    this.open_sql_script(target.clone(), window, cx);
                }
            },
        )
        .disabled(!enabled)
    }

    fn query_nodes(&self, database: &str) -> Vec<Node> {
        self.saved_queries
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
    fn refresh_grid(&self, cx: &mut Context<Workbench>) {
        let data = self.selected_data();
        let es_documents = self
            .draft
            .as_ref()
            .filter(|draft| self.mode == TableMode::Data && draft.kind == DriverKind::Elasticsearch)
            .map(|draft| {
                (0..data.rows.len())
                    .map(|row| elasticsearch::document_source(draft, row).is_some())
                    .collect()
            });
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
            grid.delegate_mut().es_documents = es_documents;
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
    fn remove_table_or_design_tab(&mut self, page: DatabasePage) {
        match page {
            DatabasePage::Table(index) => self.remove_table_tab(index),
            DatabasePage::NewTable(key) => self.remove_design(key),
            DatabasePage::NewCollection(key) => self.remove_new_collection(key),
            _ => unreachable!(),
        }
    }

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
    pub(super) fn working(&self) -> bool {
        self.changing_table.is_some()
            || self.index_alias_write
            || self.pg_function_loading
            || self.loading
            || self.nodes.iter().any(Node::loading)
            || self.tables.iter().any(|table| table.busy)
            || self.catalog_editors.values().any(|editor| editor.busy)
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
    pub(super) fn start_database_browser(
        &mut self,
        id: &str,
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
        connection.main.tab_order = None;
        connection.browse = ConnectionBrowser {
            expanded: true,
            nodes: (!matches!(
                connection.profile.config.kind(),
                DriverKind::Dameng | DriverKind::SqlServer | DriverKind::Oracle
            ))
            .then(|| connection.connection_queries())
            .into_iter()
            .collect(),
            ..Default::default()
        };
        match Browser::new(
            connection.profile.config.clone(),
            connection.password.clone(),
        ) {
            Ok(session) => connection.browse.session = Some(session),
            Err(error) => {
                connection.browse.error = Some(format!("{error:#}"));
                cx.notify();
                return;
            }
        }
        self.load_database_catalog(id.to_string(), None, window, cx);
    }
    pub(super) fn load_database_catalog(
        &mut self,
        id: String,
        object: Option<Object>,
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
        if !connection.main.connected {
            return;
        }
        let Some(session) = &connection.browse.session else {
            return;
        };
        let (request, node_id) = match &object {
            None => {
                if connection.browse.loading {
                    return;
                }
                connection.browse.loading = true;
                connection.browse.error = None;
                let request = match connection.profile.config.kind() {
                    DriverKind::Redis => BrowseRequest::RedisDatabases { only: None },
                    DriverKind::Mysql
                    | DriverKind::Postgres
                    | DriverKind::SqlServer
                    | DriverKind::Oracle => BrowseRequest::Namespaces { database: None },
                    _ => BrowseRequest::Databases,
                };
                (request, None)
            }
            Some(object) => {
                let Some(request) = object.request(connection.profile.config.kind()) else {
                    return;
                };
                let Some(node) = Node::find_mut(&mut connection.browse.nodes, object) else {
                    return;
                };
                if node.loading || !node.can_open {
                    return;
                }
                node.loading = true;
                node.error = None;
                (request, Some(node.id))
            }
        };
        let response = match session.load(request.clone()) {
            Ok(response) => response,
            Err(error) => {
                if let Some(object) = &object {
                    if let Some(node) = Node::find_mut(&mut connection.browse.nodes, object) {
                        node.loading = false;
                        node.error = Some(format!("{error:#}"));
                    }
                } else {
                    connection.browse.loading = false;
                    connection.browse.error = Some(format!("{error:#}"));
                }
                cx.notify();
                return;
            }
        };
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let reply = response
                .await
                .context("数据库浏览线程意外退出")
                .and_then(|reply| reply);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) else {
                    return;
                };
                let nodes = match reply {
                    Ok(BrowseReply::OracleService {
                        service,
                        current_schema,
                    }) => {
                        for draft in connection
                            .saved_queries
                            .values_mut()
                            .chain(connection.drafts.values_mut())
                        {
                            if draft.schema.is_none()
                                && (draft.database.is_empty() || draft.database == service)
                            {
                                draft.database.clone_from(&service);
                                draft.schema = Some(current_schema.clone());
                            }
                        }
                        Ok(vec![Node::new(Object::Database(service))])
                    }
                    Ok(BrowseReply::Namespaces(entries)) => {
                        let nodes: Vec<_> = entries
                            .into_iter()
                            .map(|entry| {
                                let object = match &object {
                                    Some(Object::Database(database)) => Object::Schema {
                                        database: database.clone(),
                                        name: entry.name,
                                    },
                                    _ => Object::Database(entry.name),
                                };
                                let mut node = Node::new(object);
                                node.system = entry.system;
                                node.can_open = entry.can_open;
                                node
                            })
                            .collect();
                        Ok(nodes)
                    }
                    Ok(BrowseReply::DamengSchemas { current, schemas }) => {
                        for draft in connection
                            .saved_queries
                            .values_mut()
                            .chain(connection.drafts.values_mut())
                        {
                            if draft.database.is_empty() {
                                draft.database.clone_from(&current);
                            }
                        }
                        Ok(schemas
                            .into_iter()
                            .map(|s| {
                                let mut node = Node::new(Object::Database(s.name));
                                node.system = s.system;
                                node
                            })
                            .collect())
                    }
                    Ok(BrowseReply::Names(names)) => Ok(match &request {
                        BrowseRequest::Schemas { database } => {
                            postgres::schema_nodes(database, names)
                        }
                        BrowseRequest::Mongo(
                            devkit::database::catalog::mongo::Operation::ListFunctions(database),
                        ) => names
                            .into_iter()
                            .map(|name| {
                                Node::new(Object::CatalogItem {
                                    database: database.clone(),
                                    section: Section::Functions,
                                    procedure: false,
                                    name,
                                })
                            })
                            .collect(),
                        BrowseRequest::SqliteObjects(kind) => names
                            .into_iter()
                            .map(|name| {
                                Node::new(Object::CatalogItem {
                                    database: "main".into(),
                                    section: Section::from_sqlite(*kind),
                                    procedure: false,
                                    name,
                                })
                            })
                            .collect(),
                        BrowseRequest::SqlObjects { database, kind } => names
                            .into_iter()
                            .map(|name| {
                                Node::new(Object::CatalogItem {
                                    database: database.clone(),
                                    procedure: false,
                                    section: match kind {
                                        SqlObjectKind::View => Section::Views,
                                        SqlObjectKind::Function => Section::Functions,
                                    },
                                    name,
                                })
                            })
                            .collect(),
                        _ => names
                            .into_iter()
                            .map(|name| Node::new(Object::Database(name)))
                            .collect(),
                    }),
                    Ok(BrowseReply::RedisDatabases(databases)) => Ok(databases
                        .into_iter()
                        .map(|(name, key_count)| {
                            let mut node = Node::new(Object::Database(name));
                            node.redis_key_count = key_count;
                            node
                        })
                        .collect()),
                    Ok(BrowseReply::MysqlViews(views)) => match &request {
                        BrowseRequest::Mysql(MysqlRequest::Views(database)) => Ok(views
                            .into_iter()
                            .map(|(name, updatable)| {
                                let mut node = Node::new(Object::CatalogItem {
                                    database: database.clone(),
                                    section: Section::Views,
                                    procedure: false,
                                    name,
                                });
                                node.details
                                    .push(if updatable == "YES" { "是" } else { "否" }.into());
                                node
                            })
                            .collect()),
                        _ => Err("目录请求已改变".into()),
                    },
                    Ok(BrowseReply::MysqlRoutines(routines)) => match &request {
                        BrowseRequest::Mysql(MysqlRequest::Routines(database)) => Ok(routines
                            .into_iter()
                            .map(|(name, procedure, modified, deterministic, comment)| {
                                let mut node = Node::new(Object::CatalogItem {
                                    database: database.clone(),
                                    section: Section::Functions,
                                    procedure,
                                    name,
                                });
                                node.details = vec![
                                    modified,
                                    if procedure { "存储过程" } else { "函数" }.into(),
                                    if deterministic == "YES" { "是" } else { "否" }.into(),
                                    comment,
                                ];
                                node
                            })
                            .collect()),
                        _ => Err("目录请求已改变".into()),
                    },
                    Ok(BrowseReply::Tables(tables)) => {
                        let mut children: Vec<_> = tables
                            .into_iter()
                            .map(|entry| {
                                let object = match &request {
                                    BrowseRequest::PgObjects {
                                        kind: PgObjectKind::Function,
                                        ..
                                    } => Object::PgFunction {
                                        schema: entry
                                            .table
                                            .schema
                                            .unwrap_or_else(|| entry.table.database.clone()),
                                        database: entry.table.database,
                                        signature: entry.table.name,
                                    },
                                    BrowseRequest::PgObjects { kind, .. } => Object::PgRelation {
                                        table: entry.table,
                                        section: if *kind == PgObjectKind::MaterializedView {
                                            Section::MaterializedViews
                                        } else {
                                            Section::Views
                                        },
                                    },
                                    _ => Object::Table(entry.table),
                                };
                                let mut node = Node::new(object);
                                node.details = entry.details;
                                node
                            })
                            .collect();
                        let kind = connection.profile.config.kind();
                        if let Some(Object::Schema { database, name }) = &object {
                            children = connection.pg_schema_nodes(database, name, children);
                        }
                        if let BrowseRequest::Tables {
                            database,
                            schema: None,
                        } = &request
                        {
                            if matches!(
                                kind,
                                DriverKind::Mysql | DriverKind::Sqlite | DriverKind::Dameng
                            ) && matches!(object, Some(Object::Database(_)))
                            {
                                children = connection.sql_sections(database, children);
                            } else if kind == DriverKind::Mongodb {
                                children = connection.mongo_sections(database, children);
                            } else if kind == DriverKind::Redis {
                                children = connection.redis_sections(database, children);
                            }
                        }
                        Ok(children)
                    }
                    Ok(_) => Err("数据库目录返回了不匹配的结果".into()),
                    Err(error) => Err(format!("{error:#}")),
                };
                if let Some(object) = &object {
                    if let Some(node) = Node::find_mut(&mut connection.browse.nodes, object)
                        .filter(|node| Some(node.id) == node_id)
                    {
                        node.loading = false;
                        match nodes {
                            Ok(mut children) => {
                                // This reply does not contain the contents of lazily loaded children.
                                for child in children.iter_mut().filter(|child| {
                                    !child.loaded && child.object.is_navigation_item()
                                }) {
                                    if let Some(previous) = node
                                        .children
                                        .iter_mut()
                                        .find(|old| old.object == child.object)
                                    {
                                        previous.system = child.system;
                                        std::mem::swap(child, previous);
                                    }
                                }
                                node.children = children;
                                node.loaded = true;
                                node.error = None;
                                connection.browse.retain_catalog_selection();
                                if let BrowseRequest::Namespaces {
                                    database: Some(database),
                                } = &request
                                {
                                    connection.sync_schema_pickers(database, window, cx);
                                }
                            }
                            Err(error) => node.error = Some(error),
                        }
                    }
                } else {
                    connection.browse.loading = false;
                    match nodes {
                        Ok(mut nodes) => {
                            let mut previous = std::mem::take(&mut connection.browse.nodes);
                            let queries = (!matches!(
                                connection.profile.config.kind(),
                                DriverKind::Dameng | DriverKind::SqlServer | DriverKind::Oracle
                            ))
                            .then(|| {
                                previous
                                    .iter()
                                    .position(|node| node.object == Object::connection_queries())
                                    .map(|index| previous.remove(index))
                                    .unwrap_or_else(|| connection.connection_queries())
                            });
                            if connection.profile.config.kind() != DriverKind::Elasticsearch {
                                let mut previous: BTreeMap<_, _> = previous
                                    .into_iter()
                                    .filter(|node| matches!(node.object, Object::Database(_)))
                                    .map(|node| (node.object.name().to_owned(), node))
                                    .collect();
                                for node in &mut nodes {
                                    if let Some(mut old) = previous.remove(node.object.name())
                                        && node.can_open == old.can_open
                                    {
                                        old.redis_key_count = node.redis_key_count;
                                        old.system = node.system;
                                        *node = old;
                                    }
                                }
                            }
                            if let Some(queries) = queries {
                                nodes.insert(0, queries);
                            }
                            connection.browse.nodes = nodes;
                            connection.browse.retain_catalog_selection();
                            connection.refresh_database_pickers(window, cx);
                            connection.browse.error = None;
                        }
                        Err(error) => connection.browse.error = Some(error),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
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
            self.connect_database(&id, window, cx);
        } else {
            connection.browse.expanded = !connection.browse.expanded;
            self.database.connection_focus.focus(window, cx);
        }
        self.persist(cx);
        cx.notify();
    }
    fn select_database_object(
        &mut self,
        id: String,
        object: Object,
        toggle: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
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
        cx: &mut Context<Self>,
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
    fn open_database_table(
        &mut self,
        id: String,
        object: TableRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_database_table_mode(id, object, TableMode::Data, window, cx);
    }
    fn open_database_table_mode(
        &mut self,
        id: String,
        object: TableRef,
        mode: TableMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_database_table_at(id, object, mode, None, window, cx);
    }
    fn open_database_table_at(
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
                        let cell = grid
                            .read(cx)
                            .delegate()
                            .source_column(*column)
                            .map(|column| (*row, column));
                        this.finish_inline_cell_on_selection(token, cell, window, cx);
                    }
                    TableEvent::SelectRow(_)
                    | TableEvent::SelectColumn(_)
                    | TableEvent::ClearSelection => {
                        this.finish_inline_cell_on_selection(token, None, window, cx);
                    }
                    _ => {}
                }
                if let TableEvent::DoubleClickedCell(row, column) = event
                    && let Some(column) = grid.read(cx).delegate().source_column(*column)
                {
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
    fn load_database_table(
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

    fn load_database_table_with_find(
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
                let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) else {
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
    fn refresh_database_table(&mut self, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.browse_database_table_page(Some(delta), window, cx);
    }

    fn browse_database_table_page(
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
    fn close_database_table_or_design(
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
    fn move_database_connection(
        &mut self,
        id: &str,
        group: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if group
            .as_ref()
            .is_some_and(|id| !self.database.groups.iter().any(|group| &group.id == id))
        {
            return;
        }
        if let Some(connection) = self
            .database
            .connections
            .iter_mut()
            .find(|connection| connection.profile.id == id)
        {
            connection.profile.group = group;
            self.persist(cx);
            cx.notify();
        }
    }
    fn open_database_group(
        &mut self,
        id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = id
            .as_ref()
            .and_then(|id| self.database.groups.iter().find(|group| &group.id == id))
            .map(|group| group.name.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(name)
                .placeholder(tr("分组名称"))
        });
        let subscription = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if !this
                .database
                .group_editor
                .as_ref()
                .is_some_and(|editor| &editor.name == input)
            {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => this.save_database_group(window, cx),
                InputEvent::Blur => {
                    this.database.group_editor = None;
                    cx.notify();
                }
                _ => {}
            }
        });
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        if id.is_none() {
            self.database
                .tree_scroll
                .scroll_to_item(self.database.groups.len());
        }
        self.database.group_editor = Some(GroupEditor {
            member: None,
            id,
            name: input,
            error: String::new(),
            _subscription: subscription,
        });
        cx.notify();
    }
    fn save_database_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.database.group_editor else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            form.error = "分组名称不能为空".into();
            cx.notify();
            return;
        }
        if self
            .database
            .groups
            .iter()
            .any(|group| group.name == name && Some(&group.id) != form.id.as_ref())
        {
            form.error = "分组名称已存在".into();
            cx.notify();
            return;
        }
        if let Some(id) = &form.id {
            if let Some(group) = self
                .database
                .groups
                .iter_mut()
                .find(|group| &group.id == id)
            {
                group.name = name;
            }
        } else {
            let id = format!("group-{:016x}", rand::random::<u64>());
            self.database.groups.push(ConnectionGroup {
                id: id.clone(),
                name,
                collapsed: false,
            });
            if let Some(member) = &form.member
                && let Some(connection) = self
                    .database
                    .connections
                    .iter_mut()
                    .find(|c| &c.profile.id == member)
            {
                connection.profile.group = Some(id.clone());
            }
            self.database.selected_group = Some(id);
        }
        self.database.group_editor = None;
        self.database.group_focus.focus(window, cx);
        self.persist(cx);
        cx.notify();
    }
    fn remove_database_group(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.database.group_delete_prompt {
            return;
        }
        let Some(group) = self.database.groups.iter().find(|group| group.id == id) else {
            return;
        };
        let members = self
            .database
            .connections
            .iter()
            .filter(|c| c.profile.group.as_deref() == Some(id));
        let busy = members.clone().any(DatabaseConnection::working);
        let member_ids: Vec<_> = members
            .map(|connection| connection.profile.id.clone())
            .collect();
        let answer = if busy {
            dialogs::confirm(
                "暂时无法删除分组",
                "组内连接有正在进行的操作，请在操作结束后删除。",
                None,
                "知道了",
                window,
                cx,
            )
        } else {
            let count = member_ids.len();
            let detail = if count == 0 {
                "此分组为空。".to_owned()
            } else {
                format!(
                    "将一并删除组内 {count} 个本地连接配置，关闭这些会话并丢弃命令草稿和未提交的表数据改动。服务器上的数据会保留。"
                )
            };
            dialogs::confirm(
                format!("删除分组“{}”？", group.name),
                detail,
                Some("取消"),
                "删除分组",
                window,
                cx,
            )
        };
        self.database.group_delete_prompt = true;
        let id = id.to_owned();
        cx.spawn_in(window, async move |view, cx| {
            let confirmed = answer.await.unwrap_or(false);
            let _ = view.update_in(cx, |this, window, cx| {
                let db = &mut this.database;
                db.group_delete_prompt = false;
                if busy || !confirmed {
                    return;
                }
                let members = db
                    .connections
                    .iter()
                    .filter(|c| c.profile.group.as_ref() == Some(&id));
                if members.clone().any(DatabaseConnection::working)
                    || members.map(|c| &c.profile.id).ne(&member_ids)
                {
                    this.remove_database_group(&id, window, cx);
                    return;
                }
                db.connections
                    .retain(|c| c.profile.group.as_ref() != Some(&id));
                db.groups.retain(|group| group.id != id);
                if db.index().is_none() {
                    db.active = db.connections.first().map(|c| c.profile.id.clone());
                }
                if db.selected_group.as_ref() == Some(&id) {
                    db.selected_group = None;
                }
                db.focus(window, cx);
                this.persist(cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn refresh_database_tree(
        &mut self,
        group: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connections: Vec<_> = self
            .database
            .connections
            .iter()
            .enumerate()
            .filter(|(_, connection)| {
                group.is_none_or(|id| connection.profile.group.as_deref() == Some(id))
            })
            .map(|(index, _)| index)
            .collect();
        for index in connections {
            self.refresh_catalog(index, None, window, cx);
        }
        cx.notify();
    }
    fn database_node(
        &self,
        connection: &DatabaseConnection,
        node: &Node,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let id = connection.profile.id.clone();
        let object = node.object.clone();
        let kind = connection.profile.config.kind();
        let redis_database = kind == DriverKind::Redis && matches!(object, Object::Database(_));
        let name = node.object.name();
        let label = if redis_database {
            node.redis_key_count.map_or_else(
                || format!("{name}，键数未知"),
                |count| format!("{name}，{count} 个键"),
            )
        } else {
            name.to_owned()
        };
        let (icon, color) = match &object {
            Object::Database(_) if kind == DriverKind::Dameng => {
                (assets::IconName::FolderOpen, palette.accent)
            }
            Object::Database(_) => (
                assets::IconName::Database,
                if node.loaded {
                    rgb(0x18a673).into()
                } else {
                    palette.muted
                },
            ),
            Object::Schema { .. } => (assets::IconName::FolderOpen, palette.accent),
            Object::Folder { section, .. } | Object::PgFolder { section, .. } => {
                (section.icon(), palette.accent)
            }
            _ => unreachable!("only navigation items are rendered in the database tree"),
        };
        let expandable = object.can_expand_in_tree();
        let has_arrow = expandable
            && node.loaded
            && node
                .children
                .iter()
                .any(|child| child.object.is_navigation_item() && connection.visible_node(child));
        let selected = self.database.selected_group.is_none()
            && self.database.active.as_ref() == Some(&id)
            && connection.browse.selected.as_ref() == Some(&object);
        let mut body = div().flex().flex_col().child(
            div()
                .id(node.element_id())
                .role(Role::TreeItem)
                .aria_label(label)
                .aria_selected(selected)
                .when(has_arrow, |row| row.aria_expanded(node.expanded))
                .test_support()
                .flex()
                .items_center()
                .gap_1()
                .min_h(TREE_ROW_HEIGHT)
                .pl(px(4. + depth as f32 * 14.))
                .pr_1()
                .when(node.can_open, |row| row.cursor_pointer())
                .rounded_md()
                .bg(if selected {
                    palette.tint
                } else {
                    palette.background
                })
                .child(
                    div()
                        .w(px(17.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(has_arrow, |slot| {
                            let id = id.clone();
                            let object = object.clone();
                            slot.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "database-disclosure-{}",
                                        node.id
                                    )))
                                    .test_support()
                                    .child(
                                        action_icon(
                                            if node.expanded {
                                                assets::IconName::ChevronDown
                                            } else {
                                                assets::IconName::ChevronRight
                                            },
                                            true,
                                        )
                                        .size(px(12.)),
                                    )
                                    .on_click(cx.listener(
                                        move |this, event: &ClickEvent, window, cx| {
                                            cx.stop_propagation();
                                            if event.click_count() == 1 {
                                                this.database.tree_focus.focus(window, cx);
                                                this.select_database_object(
                                                    id.clone(),
                                                    object.clone(),
                                                    true,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        },
                                    )),
                            )
                        }),
                )
                .child(Icon::new(icon).size(px(15.)).text_color(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(ui_px(12.))
                        .text_ellipsis()
                        .child(name.to_owned()),
                )
                .when(redis_database, |row| {
                    row.child(
                        div()
                            .id("redis-database-key-count")
                            .test_support()
                            .flex_none()
                            .text_size(ui_px(11.))
                            .text_color(palette.muted)
                            .child(
                                node.redis_key_count
                                    .map_or_else(|| "—".into(), |count| count.to_string()),
                            ),
                    )
                })
                .map(|row| {
                    if !node.can_open {
                        return row
                            .text_color(palette.muted)
                            .tooltip(|w, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tr("此数据库禁止连接"))
                                    .build(w, cx)
                            })
                            .into_any_element();
                    }
                    let row =
                        row.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            this.database.tree_focus.focus(window, cx);
                            this.select_database_object(
                                id.clone(),
                                object.clone(),
                                event.click_count() == 2,
                                window,
                                cx,
                            );
                        }));
                    if matches!(
                        node.object,
                        Object::Folder {
                            section: Section::Queries,
                            ..
                        } | Object::PgFolder {
                            section: Section::Queries,
                            ..
                        }
                    ) {
                        return self.query_object_menu(row, connection, &node.object, true, cx);
                    }
                    if kind == DriverKind::Sqlite && matches!(node.object, Object::Folder { .. }) {
                        return self.sqlite_object_menu(row, connection, node, true, cx);
                    }
                    if matches!(
                        node.object,
                        Object::Folder {
                            section: Section::Views | Section::Functions,
                            ..
                        }
                    ) && kind == DriverKind::Mysql
                    {
                        return self.mysql_folder_menu(row, connection, node, true, cx);
                    }
                    if matches!(node.object, Object::Schema { .. } | Object::PgFolder { .. })
                        || (kind == DriverKind::Dameng
                            && matches!(node.object, Object::Folder { .. }))
                    {
                        return self.pg_object_menu(row, connection, node, true, cx);
                    }
                    if matches!(
                        node.object,
                        Object::Folder {
                            section: Section::Keys,
                            ..
                        }
                    ) {
                        return self.redis_keys_folder_menu(row, connection, &node.object, cx);
                    }
                    if kind == DriverKind::Mongodb
                        && matches!(
                            node.object,
                            Object::Folder {
                                section: Section::Collections | Section::Views | Section::Functions,
                                ..
                            }
                        )
                    {
                        let id = connection.profile.id.clone();
                        let object = node.object.clone();
                        let row = row.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, window, cx| {
                                this.select_database_object(
                                    id.clone(),
                                    object.clone(),
                                    false,
                                    window,
                                    cx,
                                );
                            }),
                        );
                        return self.mongo_folder_menu(row, connection, &node.object, cx);
                    }
                    if let Some(folder) = connection.table_design_folder(&node.object)
                        && matches!(node.object, Object::Folder { .. } | Object::Schema { .. })
                    {
                        let id = connection.profile.id.clone();
                        let selected = folder.clone();
                        let row = row.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, window, cx| {
                                this.select_database_object(
                                    id.clone(),
                                    selected.clone(),
                                    false,
                                    window,
                                    cx,
                                );
                            }),
                        );
                        return self.new_table_menu(row, connection, folder, cx);
                    }
                    if !matches!(node.object, Object::Database(_)) {
                        return row.into_any_element();
                    }
                    let view = cx.entity().downgrade();
                    let select_id = connection.profile.id.clone();
                    let object = node.object.clone();
                    let connection_id = select_id.clone();
                    let menu_id = select_id.clone();
                    let node_id = node.id;
                    let open = !node.loaded;
                    let loading = node.loading;
                    let database = node.object.name().to_owned();
                    row.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, window, cx| {
                            this.select_database_object(
                                select_id.clone(),
                                object.clone(),
                                false,
                                window,
                                cx,
                            );
                        }),
                    )
                    .context_menu(move |menu, window, cx| {
                        let (label, icon) = if kind == DriverKind::Dameng && open {
                            ("打开模式", assets::IconName::FolderOpen)
                        } else if kind == DriverKind::Dameng {
                            ("关闭模式", assets::IconName::FolderClosed)
                        } else if open {
                            ("打开数据库", assets::IconName::FolderOpen)
                        } else {
                            ("关闭数据库", assets::IconName::FolderClosed)
                        };
                        let connection_id = connection_id.clone();
                        let menu = menu.item(
                            tree_menu_item(&view, label, icon, move |this, window, cx| {
                                this.set_database_open(&connection_id, node_id, open, window, cx);
                            })
                            .disabled(loading),
                        );
                        if let Some(workbench) = view.upgrade()
                            && let Some(index) =
                                workbench.read(cx).database.connection_index(&menu_id)
                        {
                            let connection = &workbench.read(cx).database.connections[index];
                            let target = TableTarget::new(
                                connection,
                                &TableRef {
                                    database: database.clone(),
                                    schema: None,
                                    name: String::new(),
                                },
                            );
                            let ready = connection.catalog_scope_ready(Some(&database))
                                && connection.can_manage(cx);
                            let writable = target.can_change(connection);
                            let menu = menu.item(connection.console_item(&view, Some(&database)));
                            let menu = if matches!(kind, DriverKind::Mongodb | DriverKind::Redis) {
                                menu.item(connection.sql_script_item(&view, Some(&database)))
                            } else {
                                menu
                            };
                            let menu = match kind {
                                DriverKind::Sqlite => {
                                    connection.sqlite_database_menu(&view, menu, Some(&database))
                                }
                                DriverKind::Mysql => {
                                    connection.mysql_menu(&view, menu, Some(&database), cx)
                                }
                                DriverKind::Mongodb => {
                                    connection.mongo_database_menu(&view, &database, menu)
                                }
                                DriverKind::Redis => {
                                    connection.redis_database_menu(&view, &database, menu, loading)
                                }
                                DriverKind::Postgres => {
                                    connection.pg_database_menu(&view, menu, &database, cx)
                                }
                                DriverKind::Dameng => connection
                                    .pg_catalog_menu(&view, menu, None, Some(&database), cx)
                                    .item(connection.sql_script_item(&view, Some(&database)))
                                    .item(connection.new_query_item(&view, &database))
                                    .item(connection.catalog_refresh_item(&view, Some(&database))),
                                DriverKind::Oracle => menu
                                    .item(connection.sql_script_item(&view, Some(&database)))
                                    .item(connection.catalog_refresh_item(&view, Some(&database))),
                                DriverKind::SqlServer => menu
                                    .item(connection.catalog_refresh_item(&view, Some(&database))),
                                DriverKind::Elasticsearch => menu
                                    .separator()
                                    .item(connection.catalog_refresh_item(&view, Some(&database))),
                            };
                            let menu = if matches!(kind, DriverKind::Mysql | DriverKind::Sqlite) {
                                target.dump_menu(
                                    &view,
                                    menu,
                                    ready,
                                    kind == DriverKind::Mysql,
                                    window,
                                    cx,
                                )
                            } else {
                                menu
                            };
                            return if matches!(
                                kind,
                                DriverKind::Postgres | DriverKind::Sqlite | DriverKind::Dameng
                            ) {
                                target.maintenance_menu(
                                    &view, kind, menu, ready, writable, window, cx,
                                )
                            } else {
                                menu
                            };
                        }
                        menu
                    })
                    .into_any_element()
                }),
        );
        if expandable && node.expanded {
            if node.loading {
                body = body.child(
                    div()
                        .pl(px(26. + depth as f32 * 14.))
                        .py_1()
                        .text_size(ui_px(11.))
                        .text_color(palette.muted)
                        .child(tr("正在加载…")),
                );
            }
            if let Some(error) = &node.error {
                let id = connection.profile.id.clone();
                let object = node.object.clone();
                body = body.child(
                    div()
                        .pl(px(20. + depth as f32 * 14.))
                        .text_size(ui_px(11.))
                        .text_color(rgb(0xe58b98))
                        .child(error.clone())
                        .child(
                            Button::new(SharedString::from(format!("database-retry-{}", node.id)))
                                .label(tr("重试"))
                                .small()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.load_database_catalog(
                                        id.clone(),
                                        Some(object.clone()),
                                        window,
                                        cx,
                                    )
                                })),
                        ),
                );
            }
        }
        body.into_any_element()
    }
    fn database_connection_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let connection = &self.database.connections[index];
        let id = connection.profile.id.clone();
        let toggle_id = id.clone();
        let select_id = id.clone();
        let menu_id = id.clone();
        let delete_id = id.clone();
        let selected = self.database.selected_group.is_none()
            && self.database.active.as_ref() == Some(&id)
            && connection.browse.selected.is_none();
        let view = cx.entity().downgrade();
        let payload = ConnectionDrag {
            id: id.clone(),
            name: connection.profile.name.clone(),
        };
        let mut body = div().flex().flex_col().child(
            div()
                .id(("database-connection", index))
                .test_support()
                .when(selected, |row| {
                    row.track_focus(&self.database.connection_focus)
                        .key_context("DatabaseConnection")
                        .on_action(cx.listener(
                            move |this, _: &DeleteDatabaseConnection, window, cx| {
                                this.confirm_remove_database(&delete_id, window, cx);
                            },
                        ))
                })
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .min_h(TREE_ROW_HEIGHT)
                .rounded_md()
                .cursor_pointer()
                .bg(if selected {
                    palette.tint
                } else {
                    palette.background
                })
                .when(connection.main.connected, |row| {
                    row.child(
                        Button::new(("database-expand-connection", index))
                            .ghost()
                            .with_size(TREE_ROW_HEIGHT)
                            .icon(
                                action_icon(
                                    if connection.browse.expanded {
                                        assets::IconName::ChevronDown
                                    } else {
                                        assets::IconName::ChevronRight
                                    },
                                    true,
                                )
                                .size(px(12.)),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.toggle_database_connection(toggle_id.clone(), window, cx);
                            })),
                    )
                })
                .when(!connection.main.connected, |row| {
                    row.child(div().w(px(20.)).flex_none())
                })
                .child({
                    let color = match connection.profile.config.kind() {
                        DriverKind::Sqlite => 0x289c9d,
                        DriverKind::Mysql => 0x169c66,
                        DriverKind::Postgres => 0x477db4,
                        DriverKind::Dameng => 0xbb922d,
                        DriverKind::Oracle => 0xb74737,
                        DriverKind::SqlServer => 0xa7424c,
                        DriverKind::Mongodb => 0x239657,
                        DriverKind::Redis => 0xd9554c,
                        DriverKind::Elasticsearch => 0x159b9b,
                    };
                    Icon::new(assets::IconName::Plug).size(px(15.)).text_color(
                        if connection.main.connected {
                            rgb(color).into()
                        } else {
                            palette.muted
                        },
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(ui_px(12.))
                        .text_ellipsis()
                        .child(connection.profile.name.clone()),
                )
                .on_drag(payload, |payload, _, _, cx| cx.new(|_| payload.clone()))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        this.database.select_connection(&select_id);
                        this.database.connection_focus.focus(window, cx);
                        this.persist(cx);
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        this.toggle_database_connection(id.clone(), window, cx);
                    } else {
                        this.database.select_connection(&id);
                        this.database.connection_focus.focus(window, cx);
                        this.persist(cx);
                        cx.notify();
                    }
                }))
                .context_menu(move |menu, window, cx| {
                    let Some(workbench) = view.upgrade() else {
                        return menu;
                    };
                    let db = &workbench.read(cx).database;
                    let Some(index) = db.connection_index(&menu_id) else {
                        return menu;
                    };
                    let c = &db.connections[index];
                    let menu = menu.action_context(db.connection_focus.clone());
                    let menu =
                        connection_menu(&view, c, menu, cx).item(c.console_item(&view, None));
                    let group = c.profile.group.clone();
                    let choices: Vec<_> = db
                        .groups
                        .iter()
                        .map(|g| (g.id.clone(), g.name.clone()))
                        .collect();
                    let id = menu_id.clone();
                    let group_view = view.clone();
                    let mysql = c.profile.config.kind() == DriverKind::Mysql;
                    let reload = TableTarget::new(
                        c,
                        &TableRef {
                            database: String::new(),
                            schema: None,
                            name: String::new(),
                        },
                    );
                    let ready = c.catalog_scope_ready(None) && c.can_manage(cx);
                    let menu = if mysql {
                        reload.maintenance_menu(
                            &view,
                            DriverKind::Mysql,
                            menu,
                            ready,
                            true,
                            window,
                            cx,
                        )
                    } else {
                        menu
                    };
                    menu.submenu("管理组", window, cx, move |m, w, cx| {
                        let create = id.clone();
                        let remove = id.clone();
                        let move_id = id.clone();
                        let view = group_view.clone();
                        let groups = choices.clone();
                        let current = group.clone();
                        let m = m.item(tree_menu_item(
                            &group_view,
                            "新建组",
                            assets::IconName::FolderPlus,
                            move |wb, w, cx| {
                                wb.open_database_group(None, w, cx);
                                if let Some(editor) = &mut wb.database.group_editor {
                                    editor.member = Some(create.clone())
                                }
                            },
                        ));
                        let m = if groups.is_empty() {
                            m.item(PopupMenuItem::new("移动到").disabled(true))
                        } else {
                            m.submenu("移动到", w, cx, move |mut m, _, _| {
                                for (choice, name) in &groups {
                                    let connection = move_id.clone();
                                    let dest = choice.clone();
                                    m = m.item(
                                        tree_menu_item(
                                            &view,
                                            name,
                                            assets::IconName::FolderOpen,
                                            move |wb, _, cx| {
                                                wb.move_database_connection(
                                                    &connection,
                                                    Some(dest.clone()),
                                                    cx,
                                                )
                                            },
                                        )
                                        .disabled(current.as_ref() == Some(choice)),
                                    );
                                }
                                m
                            })
                        };
                        m.item(
                            tree_menu_item(
                                &group_view,
                                "从组中排除",
                                assets::IconName::FolderOpen,
                                move |wb, _, cx| wb.move_database_connection(&remove, None, cx),
                            )
                            .disabled(group.is_none()),
                        )
                    })
                }),
        );
        if connection.browse.expanded && connection.main.connected {
            if connection.browse.loading {
                body = body.child(
                    div()
                        .pl_5()
                        .text_size(ui_px(11.))
                        .text_color(palette.muted)
                        .child(tr("正在加载数据库…")),
                );
            }
            if let Some(error) = &connection.browse.error {
                body = body.child(
                    div()
                        .pl_4()
                        .text_size(ui_px(11.))
                        .text_color(rgb(0xe58b98))
                        .child(error.clone()),
                );
            }
            let kind = connection.profile.config.kind();
            let nodes = &connection.browse.nodes;
            let connection_queries = Object::connection_queries();
            let queries = Node::find(nodes, &connection_queries).filter(|node| {
                kind != DriverKind::Dameng
                    && (kind == DriverKind::Elasticsearch
                        || !node.children.is_empty()
                        || connection.browse.selected.as_ref() == Some(&connection_queries))
            });
            let catalogs = nodes.iter().rev().filter(|node| {
                node.object.is_navigation_item()
                    && connection.visible_node(node)
                    && node.object != connection_queries
                    && (kind != DriverKind::Mongodb
                        || connection.browse.mongo_show_system
                        || !mongodb::system_database(node.object.name()))
            });
            let mut visible: Vec<_> = queries
                .into_iter()
                .chain(catalogs)
                .map(|node| (node, 1))
                .collect();
            while let Some((node, depth)) = visible.pop() {
                body = body.child(self.database_node(connection, node, depth, cx));
                if node.object.can_expand_in_tree() && node.expanded {
                    visible.extend(
                        node.children
                            .iter()
                            .rev()
                            .filter(|child| {
                                child.object.is_navigation_item() && connection.visible_node(child)
                            })
                            .map(|child| (child, depth + 1)),
                    );
                }
            }
        }
        body.into_any_element()
    }
    fn database_group_row(
        &self,
        index: usize,
        query: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = Palette::new(self.workspace.dark);
        let group = &self.database.groups[index];
        let group_matches = query.is_empty() || group.name.to_lowercase().contains(query);
        let mut members = self
            .database
            .connections
            .iter()
            .enumerate()
            .filter(|(_, connection)| {
                connection.profile.group.as_ref() == Some(&group.id)
                    && (group_matches || connection.matches_search(query))
            })
            .peekable();
        if !group_matches && members.peek().is_none() {
            return None;
        }
        let collapsed = if query.is_empty() {
            group.collapsed
        } else {
            self.database.search_collapsed_groups.contains(&group.id)
        };
        let destination = group.id.clone();
        let header = if let Some(editor) = self
            .database
            .group_editor
            .as_ref()
            .filter(|e| e.id.as_ref() == Some(&group.id))
        {
            Self::database_group_input(editor)
        } else {
            self.database_group_header(index, collapsed, cx)
        };
        let mut body = div()
            .id(("database-group", index))
            .test_support()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(palette.background)
            .drag_over::<ConnectionDrag>(move |style, _, _, _| {
                style.border_color(palette.accent).bg(palette.tint)
            })
            .on_drop(cx.listener(move |this, payload: &ConnectionDrag, _, cx| {
                this.move_database_connection(&payload.id, Some(destination.clone()), cx)
            }))
            .child(header);
        if !collapsed {
            body = body.child(
                div()
                    .pl_3()
                    .children(members.map(|(index, _)| self.database_connection_row(index, cx))),
            );
        }
        Some(body.into_any_element())
    }
    fn select_database_group(
        &mut self,
        id: &str,
        toggle: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.database.selected_group = Some(id.to_owned());
        self.database.group_focus.focus(window, cx);
        if toggle {
            if !self.database.search.read(cx).value().trim().is_empty() {
                let collapsed = &mut self.database.search_collapsed_groups;
                if !collapsed.remove(id) {
                    collapsed.insert(id.to_owned());
                }
            } else if let Some(group) = self.database.groups.iter_mut().find(|group| group.id == id)
            {
                group.collapsed = !group.collapsed;
                self.persist(cx);
            }
        }
        cx.notify();
    }
    fn database_group_header(
        &self,
        index: usize,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let group = &self.database.groups[index];
        let click_id = group.id.clone();
        let toggle_id = group.id.clone();
        let select_id = group.id.clone();
        let menu_group = group.id.clone();
        let rename = group.id.clone();
        let refresh = group.id.clone();
        let delete = group.id.clone();
        let focus = self.database.group_focus.clone();
        let selected = self.database.selected_group.as_ref() == Some(&group.id);
        let view = cx.entity().downgrade();
        div()
            .id(SharedString::from(format!("database-group-header-{index}")))
            .test_support()
            .key_context("DatabaseFolder")
            .when(selected, |el| el.track_focus(&focus))
            .on_action(
                cx.listener(move |this, _: &RenameDatabaseGroup, window, cx| {
                    this.open_database_group(Some(rename.clone()), window, cx)
                }),
            )
            .on_action(cx.listener(move |this, _: &RefreshDatabase, window, cx| {
                this.refresh_database_tree(Some(&refresh), window, cx)
            }))
            .on_action(
                cx.listener(move |this, _: &DeleteDatabaseGroup, window, cx| {
                    this.remove_database_group(&delete, window, cx)
                }),
            )
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .min_h(TREE_ROW_HEIGHT)
            .cursor_pointer()
            .bg(if selected {
                palette.tint
            } else {
                palette.background
            })
            .child(
                div()
                    .id(("database-group-disclosure", index))
                    .test_support()
                    .w(px(16.))
                    .flex_none()
                    .self_stretch()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        action_icon(
                            if collapsed {
                                assets::IconName::ChevronRight
                            } else {
                                assets::IconName::ChevronDown
                            },
                            true,
                        )
                        .size(px(12.)),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        if event.click_count() == 1 {
                            this.select_database_group(&toggle_id, true, window, cx);
                        }
                    })),
            )
            .child(database_group_icon())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .text_size(ui_px(12.))
                    .child(group.name.clone()),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.select_database_group(&select_id, false, window, cx);
                    window.prevent_default();
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.select_database_group(&click_id, event.click_count() == 2, window, cx);
            }))
            .context_menu(move |menu, _, _| {
                tree_menu(
                    &view,
                    Some(menu_group.clone()),
                    menu.action_context(focus.clone()),
                )
            })
            .into_any_element()
    }
    fn collapse_database_tree(&mut self, cx: &mut Context<Self>) {
        let searching = !self.database.search.read(cx).value().trim().is_empty();
        for group in &mut self.database.groups {
            group.collapsed = true;
            if searching {
                self.database
                    .search_collapsed_groups
                    .insert(group.id.clone());
            }
        }
        for connection in &mut self.database.connections {
            connection.browse.expanded = false;
            for node in &mut connection.browse.nodes {
                node.collapse();
            }
        }
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn database_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let view = cx.entity().downgrade();
        let query = self.database.search.read(cx).value().trim().to_lowercase();
        let mut rows: Vec<_> = (0..self.database.groups.len())
            .filter_map(|index| self.database_group_row(index, &query, cx))
            .collect();
        rows.extend(
            self.database
                .group_editor
                .as_ref()
                .filter(|e| e.id.is_none())
                .map(Self::database_group_input),
        );
        rows.extend(
            self.database
                .connections
                .iter()
                .enumerate()
                .filter(|(_, connection)| {
                    connection.profile.group.is_none() && connection.matches_search(&query)
                })
                .map(|(index, _)| self.database_connection_row(index, cx)),
        );
        let no_matches = !query.is_empty() && rows.is_empty();
        let (pin_icon, pin_label) = if self.database.sidebar_auto_hide {
            (assets::IconName::PinOff, "固定左侧菜单")
        } else {
            (assets::IconName::Pin, "取消固定左侧菜单")
        };
        div()
            .id(("module-explorer", Module::Database as usize))
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.background)
            .border_r_1()
            .border_color(palette.border)
            .child(
                div()
                    .px_2()
                    .h(px(36.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_ellipsis()
                            .child(tr("数据库连接")),
                    )
                    .child(
                        table_icon_button(
                            "database-collapse-all",
                            assets::IconName::ChevronsDownUp,
                            "收起全部",
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.collapse_database_tree(cx))),
                    )
                    .child(
                        table_icon_button("database-pin-sidebar", pin_icon, pin_label, true)
                            .selected(!self.database.sidebar_auto_hide)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.database.sidebar_auto_hide = !this.database.sidebar_auto_hide;
                                this.database.sidebar_open = false;
                                if this.database.sidebar_auto_hide {
                                    this.focus_current(window, cx);
                                }
                                this.persist(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div().px_2().py_1().flex_none().child(
                    Input::new(&self.database.search)
                        .id("database-connection-search")
                        .small()
                        .text_size(ui_px(12.))
                        .prefix(action_icon(assets::IconName::Search, true).size(px(13.)))
                        .cleanable(true),
                ),
            )
            .child(
                div()
                    .id("database-connections")
                    .test_support()
                    .track_focus(&self.database.tree_focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.database.tree_scroll)
                    .p_1()
                    .on_drop(cx.listener(|this, payload: &ConnectionDrag, _, cx| {
                        this.move_database_connection(&payload.id, None, cx)
                    }))
                    .children(rows)
                    .when(no_matches, |tree| {
                        tree.child(
                            div()
                                .id("database-search-empty")
                                .test_support()
                                .p_2()
                                .text_size(ui_px(12.))
                                .text_color(palette.muted)
                                .child(tr("没有匹配的连接或分组")),
                        )
                    })
                    .child(
                        div()
                            .id("database-tree-blank")
                            .test_support()
                            .flex_1()
                            .min_h(px(36.))
                            .drag_over::<ConnectionDrag>(move |style, _, _, _| {
                                style.bg(palette.tint)
                            })
                            .context_menu(move |menu, _, _| tree_menu(&view, None, menu)),
                    ),
            )
            .into_any_element()
    }
    fn activate_database_page(
        &mut self,
        id: &str,
        page: DatabasePage,
        window: &mut Window,
        cx: &mut Context<Self>,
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
        cx: &mut Context<Self>,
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

    pub(super) fn database_pages(&self, cx: &mut Context<Self>) -> AnyElement {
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
        let tab_to_reveal = self
            .database
            .tab_to_reveal
            .take()
            .and_then(|order| tabs.binary_search_by_key(&order, |(order, _)| *order).ok());
        if let Some(index) = tab_to_reveal {
            // The Objects button is the scroll container's first child.
            self.database.tabs_scroll.scroll_to_item(index + 1);
        }
        let last_revealed = &self.database.last_revealed_tab_order;
        if let Some((order, _)) = tabs.last()
            && last_revealed.get().is_none_or(|revealed| *order > revealed)
        {
            last_revealed.set(Some(*order));
            if tab_to_reveal.is_none() {
                // GPUI clamps the offset to the right edge using the new layout width.
                self.database
                    .tabs_scroll
                    .set_offset(point(Pixels::MIN, Pixels::ZERO));
            }
        }
        let palette = Palette::new(self.workspace.dark);
        let tab_count = tabs.len();
        let view = cx.entity().downgrade();
        div()
            .id("database-pages")
            .test_support()
            .flex()
            .flex_none()
            .min_h(px(36.))
            .overflow_x_scroll()
            .track_scroll(&self.database.tabs_scroll)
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
        cx: &mut Context<Self>,
    ) {
        use gpui_kit::ElementId;

        let id = SharedString::from(connection.profile.id.clone());
        let active = self.database.active.as_deref() == Some(id.as_ref());
        let browse = &connection.browse;
        let kind = connection.profile.config.kind();
        let palette = Palette::new(self.workspace.dark);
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
                            this.close_database_page(&close, tab, window, cx);
                        })),
                )
                .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        cx.stop_propagation();
                        this.close_database_page(&middle_close, tab, window, cx);
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate_database_page(&select, tab, window, cx);
                }));
            (order, element.into_any_element())
        }));
    }
    pub(super) fn database_table_center(&self, cx: &mut Context<Self>) -> AnyElement {
        let connection = &self.database.connections[self.database.index().unwrap()];
        let table = &connection.browse.tables[connection.browse.active_table().unwrap()];
        if table.mode == TableMode::Structure && connection.table_designer_available(&table.object)
        {
            return self.table_designer_center(connection.browse.page, cx);
        }
        if table.mode == TableMode::Structure
            && connection.profile.config.kind() == DriverKind::Mongodb
            && !table.mongo_view
            && table.structure_index != mongodb::SAMPLE_PART
        {
            return self.mongo_collection_designer(connection, table, cx);
        }
        let palette = Palette::new(self.workspace.dark);
        let data_mode = table.mode == TableMode::Data;
        let kind = connection.profile.config.kind();
        let has_filter_bar = kind.has_cell_filters()
            || matches!(
                kind,
                DriverKind::Mongodb | DriverKind::Redis | DriverKind::Elasticsearch
            );
        let mut body = div()
            .id(("module-workspace", Module::Database as usize))
            .test_support()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(palette.panel)
            .child(self.database_pages(cx))
            .when(!data_mode, |body| {
                body.child(
                    div()
                        .px_4()
                        .py_3()
                        .border_b_1()
                        .border_color(palette.border)
                        .child(div().text_size(ui_px(17.)).child(table.object.name.clone()))
                        .child(
                            div()
                                .mt_1()
                                .text_size(ui_px(11.))
                                .text_color(palette.muted)
                                .child(format!(
                                    "{} · {}",
                                    connection.profile.name,
                                    table.object.label()
                                )),
                        ),
                )
            })
            .child(
                div()
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .border_b_1()
                    .border_color(palette.border)
                    .flex_none()
                    .flex_wrap()
                    .when(data_mode, |bar| {
                        bar.child(self.database_table_transaction_buttons(connection, table, cx))
                            .when(has_filter_bar, |bar| {
                                let token = table.token;
                                let show = table.show_find;
                                bar.child(
                                    Button::new("database-table-find")
                                        .small()
                                        .ghost()
                                        .label(tr("筛选 & 排序"))
                                        .icon(action_icon(assets::IconName::Search, true).size(px(14.)))
                                        .when(show, |button| {
                                            button.custom(
                                                gpui_kit::component::button::ButtonCustomVariant::new(cx)
                                                    .color(palette.tint)
                                                    .foreground(palette.accent)
                                                    .hover(palette.tint)
                                                    .active(palette.tint),
                                            )
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.set_table_find_visible(token, !show, cx);
                                        })),
                                )
                            })
                            .child(self.database_column_button(table, cx))
                            .child(self.database_table_transfer_buttons(connection, table, cx))
                    })
                    .when(!data_mode, |bar| {
                        bar.child(self.database_structure_actions(connection, table, cx))
                    }),
            );
        if table.mode == TableMode::Structure {
            let parts: &[(usize, &str)] = if kind == DriverKind::Elasticsearch {
                &[(0, "Mapping"), (1, "Settings")]
            } else if kind == DriverKind::Mongodb && table.structure_index == mongodb::SAMPLE_PART {
                &[]
            } else if kind == DriverKind::Mongodb {
                &[(0, "样本字段"), (1, "索引")]
            } else {
                &[(0, "字段"), (1, "索引")]
            };
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .children(parts.iter().map(|&(part, label)| {
                        Button::new(("database-structure-part", part))
                            .label(label)
                            .small()
                            .ghost()
                            .when(part == table.structure_index, |button| button.primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(index) = this.database.index() {
                                    let connection = &mut this.database.connections[index];
                                    if let Some(table) = connection
                                        .browse
                                        .active_table()
                                        .and_then(|index| connection.browse.tables.get_mut(index))
                                    {
                                        table.structure_index = part;
                                        table.refresh_grid(cx);
                                        cx.notify();
                                    }
                                }
                            }))
                            .into_any_element()
                    })),
            );
        }
        if table.mode == TableMode::Data {
            if kind == DriverKind::Mongodb {
                body = body.child(self.mongo_document_toolbar(table, cx));
                if table.show_find {
                    body = body.child(self.mongo_find_toolbar(connection, table, cx));
                }
            }
            if table.show_find && kind.has_cell_filters() {
                body = body.child(self.sql_find_panel(table, cx));
            }
            if table.show_find
                && let Some(filter) = &table.redis_filter
            {
                body = body.child(self.redis_filter_bar(table, filter, cx));
            }
            if table.show_find
                && let Some(controls) = &table.es_find
            {
                body = body.child(self.elasticsearch_find_bar(connection, table, controls, cx));
            }
        }
        if let Some(notice) = &table.notice {
            body = body.child(
                div()
                    .px_3()
                    .py_1()
                    .text_size(ui_px(12.))
                    .child(notice.clone()),
            );
        }
        if let Some(error) = &table.error {
            body = body.child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(ui_px(12.))
                    .text_color(rgb(0xe58b98))
                    .child(error.clone()),
            );
        }
        let has_columns = !table.grid.read(cx).delegate().data.columns.is_empty();
        let grid_area = if table.busy {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(palette.muted)
                .child(tr("正在读取表…"))
                .into_any_element()
        } else if !has_columns {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(palette.muted)
                .child(tr("暂无可显示的内容"))
                .into_any_element()
        } else {
            div()
                .id("database-table-grid")
                .test_support()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .on_action(cx.listener(|this, _: &NextDatabaseInlineCell, window, cx| {
                    this.move_inline_database_cell(true, window, cx);
                }))
                .on_action(
                    cx.listener(|this, _: &PreviousDatabaseInlineCell, window, cx| {
                        this.move_inline_database_cell(false, window, cx);
                    }),
                )
                .child(
                    div().flex_1().min_h_0().min_w_0().overflow_hidden().child(
                        DataTable::new(&table.grid)
                            .stripe(true)
                            .with_size(if data_mode {
                                table.row_size
                            } else {
                                ComponentSize::Small
                            })
                            .bordered(!data_mode)
                            .scrollbar_visible(true, !data_mode)
                            .accessibility_label(if table.mode == TableMode::Data {
                                "表数据"
                            } else {
                                "表结构"
                            }),
                    ),
                )
                .when(data_mode, |area| {
                    area.child(database_grid_horizontal_scrollbar(
                        "database-table-horizontal-scroll",
                        table.grid.read(cx),
                        palette,
                    ))
                })
                .into_any_element()
        };
        body = body.child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .when(data_mode && table.show_columns && has_columns, |area| {
                    area.child(self.database_column_panel(table, palette, cx))
                })
                .child(grid_area),
        );
        if table.mode == TableMode::Data {
            let (page, count, more) = table
                .data
                .as_ref()
                .map(|(result, page, more)| (*page, result.rows.len(), *more))
                .unwrap_or((0, 0, false));
            let range = if count == 0 {
                "当前页无数据".into()
            } else {
                format!(
                    "第 {}–{} 行",
                    page * TABLE_PAGE_SIZE as u64 + 1,
                    page * TABLE_PAGE_SIZE as u64 + count as u64
                )
            };
            body = body.children(self.database_edit_notice(table)).child(
                div()
                    .px_2()
                    .py_1()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_1()
                    .border_t_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(self.database_edit_actions(cx))
                            .child(div().w(px(1.)).h(px(16.)).flex_none().bg(palette.border))
                            .child(self.database_table_refresh_button(connection, table, cx)),
                    )
                    .child(
                        div()
                            .id("database-table-pagination")
                            .test_support()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .px_1()
                                    .text_size(ui_px(11.))
                                    .text_color(palette.muted)
                                    .child(format!(
                                        "第 {} 页 · {range} · 每页 {TABLE_PAGE_SIZE} 行",
                                        page + 1
                                    )),
                            )
                            .child(
                                table_icon_button(
                                    "database-table-first",
                                    assets::IconName::ChevronsLeft,
                                    "首页",
                                    !table.busy && !table.data_pending() && page != 0,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.browse_database_table_page(None, window, cx)
                                    },
                                )),
                            )
                            .child(
                                table_icon_button(
                                    "database-table-prev",
                                    assets::IconName::ChevronLeft,
                                    "上一页",
                                    !table.busy && !table.data_pending() && page != 0,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.refresh_database_table(-1, window, cx)
                                    },
                                )),
                            )
                            .child(
                                table_icon_button(
                                    "database-table-next",
                                    assets::IconName::ChevronRight,
                                    "下一页",
                                    !table.busy && !table.data_pending() && more,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.refresh_database_table(1, window, cx)
                                    },
                                )),
                            ),
                    ),
            );
        }
        body.into_any_element()
    }

    fn database_table_refresh_button(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Self>,
    ) -> Button {
        table_icon_button(
            "database-table-refresh",
            assets::IconName::RefreshCw,
            "刷新",
            !table.busy
                && connection.main.connected
                && !(table.mode == TableMode::Data && table.data_pending()),
        )
        .when(table.mode == TableMode::Data, |button| {
            button.tooltip(format!(
                "{} ({})",
                tr("刷新"),
                self.shortcut_label(Shortcut::Refresh)
            ))
        })
        .on_click(cx.listener(|this, _, window, cx| {
            this.refresh_database_table(0, window, cx);
        }))
    }

    fn database_structure_actions(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let grid = table.grid.clone();
        let copy_grid = grid.clone();
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(self.database_table_refresh_button(connection, table, cx))
            .child(
                Button::new("database-table-copy-cell")
                    .small()
                    .ghost()
                    .label("复制单元格")
                    .disabled(ResultGrid::selected_cell(grid.read(cx)).is_none())
                    .on_click(move |_, _, cx| {
                        let grid = copy_grid.read(cx);
                        if let Some((row, column)) = ResultGrid::selected_cell(grid)
                            && let Some(cell) = grid
                                .delegate()
                                .data
                                .rows
                                .get(row)
                                .and_then(|row| row.get(column))
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(cell.text()));
                        }
                    }),
            )
            .child(
                Button::new("database-table-copy")
                    .small()
                    .ghost()
                    .label("复制结构")
                    .disabled(grid.read(cx).delegate().data.columns.is_empty())
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            grid.read(cx).delegate().data.tsv(),
                        ));
                    }),
            )
    }

    fn remember_table_widths(
        &mut self,
        connection: &str,
        token: u64,
        grid: &Entity<TableState<ResultGrid>>,
        widths: &[Pixels],
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.connection_index(connection) else {
            return;
        };
        let owner = &mut self.database.connections[index];
        let Some(table) = owner
            .browse
            .tables
            .iter()
            .find(|table| table.token == token && table.mode == TableMode::Data)
        else {
            return;
        };
        let object = table.object.clone();
        let delegate = grid.read(cx).delegate();
        if widths.len() != delegate.columns_count(cx) {
            return;
        }
        let changed = widths
            .iter()
            .enumerate()
            .filter_map(|(visible, width)| {
                let source = delegate.source_column(visible)?;
                let width = width.as_f32().round().clamp(32., 2000.) as u16;
                let column = delegate.column(visible, cx);
                (column.width.as_f32().round() != f32::from(width))
                    .then(|| (delegate.data.columns[source].clone(), width))
            })
            .collect::<BTreeMap<_, _>>();
        if changed.is_empty() {
            return;
        }
        grid.update(cx, |grid, _| {
            grid.delegate_mut().widths.extend(changed.clone())
        });
        if let Some(saved) = owner
            .table_widths
            .iter_mut()
            .find(|saved| saved.table == object)
        {
            saved.widths.extend(changed);
        } else {
            owner.table_widths.push(TableColumnWidths {
                table: object,
                widths: changed,
            });
        }
        self.persist(cx);
    }

    fn database_column_button(&self, table: &TablePage, cx: &mut Context<Self>) -> Button {
        let token = table.token;
        let enabled = !table.busy && !table.grid.read(cx).delegate().data.columns.is_empty();
        Button::new("database-table-columns")
            .small()
            .ghost()
            .icon(action_icon(assets::IconName::Table, enabled).size(px(14.)))
            .label(tr("列"))
            .tooltip(tr("显示列"))
            .selected(table.show_columns)
            .toggled(table.show_columns)
            .disabled(!enabled)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(table) = this
                    .active_database_table_mut()
                    .filter(|table| table.token == token && table.mode == TableMode::Data)
                {
                    table.show_columns = !table.show_columns;
                    cx.notify();
                }
            }))
    }

    fn database_column_panel(
        &self,
        table: &TablePage,
        palette: Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let token = table.token;
        let delegate = table.grid.read(cx).delegate();
        let can_hide = delegate.data_columns_count() > 1;
        let can_restore = !table.busy && !table.hidden_columns.is_empty();
        let rows = delegate
            .data
            .columns
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let checked = delegate.visible_column(index).is_some();
                let choice = name.clone();
                let column_name = name.clone();
                let view = view.clone();
                let can_locate = checked && !table.busy;
                div()
                    .id(("database-table-column-row", index))
                    .child(
                        Checkbox::new(("database-table-column", index))
                            .small()
                            .w_full()
                            .min_w_0()
                            .h(ui_px(24.))
                            .items_center()
                            .px_2()
                            .hover(|row| row.bg(palette.soft))
                            .accessibility_label(name.clone())
                            .tooltip(name.clone())
                            .child(div().text_ellipsis().child(name.clone()))
                            .checked(checked)
                            .disabled(table.busy || (checked && !can_hide))
                            .on_change(cx.listener(move |this, _, _, cx| {
                                this.toggle_table_column(token, Some(&choice), cx);
                            })),
                    )
                    .context_menu(move |menu, _, _| {
                        let column_name = column_name.clone();
                        menu.item(
                            tree_menu_item(
                                &view,
                                "定位列",
                                assets::IconName::Table,
                                move |this, _, cx| {
                                    this.locate_table_column(token, &column_name, cx)
                                },
                            )
                            .disabled(!can_locate),
                        )
                        .item(
                            tree_menu_item(
                                &view,
                                "显示全部列",
                                assets::IconName::Columns2,
                                move |this, _, cx| this.toggle_table_column(token, None, cx),
                            )
                            .disabled(!can_restore),
                        )
                    })
            });
        div()
            .id(("database-table-column-panel", token))
            .test_support()
            .aria_label(tr("显示列"))
            .w(ui_px(176.))
            .max_w(relative(0.4))
            .min_w_0()
            .flex_none()
            .border_r_1()
            .border_color(palette.border)
            .overflow_y_scroll()
            .py_1()
            .children(rows)
    }

    fn locate_table_column(&self, token: u64, name: &str, cx: &mut Context<Self>) {
        let Some((_, table)) = self
            .active_data_page(token)
            .filter(|(_, table)| !table.busy)
        else {
            return;
        };
        table.grid.update(cx, |state, cx| {
            let delegate = state.delegate();
            let index = delegate
                .data
                .columns
                .iter()
                .position(|column| column == name)
                .and_then(|source| delegate.visible_column(source));
            if let Some(index) = index {
                state.scroll_to_col(index, cx);
            }
        });
    }

    fn toggle_table_column(&mut self, token: u64, name: Option<&str>, cx: &mut Context<Self>) {
        let Some(table) = self
            .active_database_table_mut()
            .filter(|table| table.token == token && table.mode == TableMode::Data && !table.busy)
        else {
            return;
        };
        if !table.finish_inline_cell(cx) {
            return;
        }
        if let Some(name) = name {
            let delegate = table.grid.read(cx).delegate();
            // Document pages show all fields when their current fields were all hidden.
            if delegate.visible_columns.is_none() {
                table
                    .hidden_columns
                    .retain(|column| !delegate.data.columns.contains(column));
            }
            if !table.hidden_columns.remove(name) && delegate.data_columns_count() > 1 {
                table.hidden_columns.insert(name.to_owned());
            }
        } else {
            table.hidden_columns.clear();
        }
        table.refresh_grid(cx);
        cx.notify();
    }
    fn database_group_input(editor: &GroupEditor) -> AnyElement {
        div()
            .id("database-group-editor")
            .test_support()
            .flex()
            .flex_col()
            .px_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(database_group_icon())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&editor.name).small()),
                    ),
            )
            .when(!editor.error.is_empty(), |el| {
                el.child(
                    div()
                        .text_color(rgb(0xe58b98))
                        .text_size(ui_px(12.))
                        .child(editor.error.clone()),
                )
            })
            .into_any_element()
    }
}
