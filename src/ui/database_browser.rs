use super::*;
use devkit::database::catalog::edit::{CommitOutcome, EditMetadata, EditValue, RowChange};
use devkit::database::catalog::{BrowseReply, BrowseRequest, Browser, TABLE_PAGE_SIZE, TableRef};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};

fn tree_menu_item(
    view: &WeakEntity<Workbench>,
    label: &str,
    icon: assets::IconName,
    action: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label.to_owned())
        .icon(Icon::new(icon))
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
            assets::IconName::DatabasePlus,
            move |this, window, cx| {
                this.database.active_group = destination.clone();
                this.open_database_form(false, window, cx);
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
                Icon::new(assets::IconName::Trash),
                Box::new(DeleteDatabaseGroup),
            )
            .menu_with_icon(
                "重命名",
                Icon::new(assets::IconName::FolderPen),
                Box::new(RenameDatabaseGroup),
            )
            .separator()
            .menu_with_icon(
                "刷新",
                Icon::new(assets::IconName::RefreshCw),
                Box::new(RefreshDatabaseGroup),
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

#[path = "database_editing.rs"]
mod editing;
use editing::{CellEditor, TableDraft};

#[cfg(test)]
#[path = "database_browser_tests.rs"]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Object {
    Database(String),
    Schema { database: String, name: String },
    Table(TableRef),
}
impl Object {
    fn name(&self) -> &str {
        match self {
            Self::Database(name) | Self::Schema { name, .. } => name,
            Self::Table(table) => &table.name,
        }
    }
    fn request(&self, kind: DriverKind) -> Option<BrowseRequest> {
        match self {
            Self::Database(database) if kind == DriverKind::Postgres => {
                Some(BrowseRequest::Schemas {
                    database: database.clone(),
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
            Self::Table(_) => None,
        }
    }
}
struct Node {
    id: u64,
    object: Object,
    expanded: bool,
    loaded: bool,
    loading: bool,
    error: Option<String>,
    children: Vec<Node>,
}
impl Node {
    fn new(object: Object) -> Self {
        Self {
            id: rand::random(),
            object,
            expanded: false,
            loaded: false,
            loading: false,
            error: None,
            children: Vec::new(),
        }
    }
    fn element_id(&self) -> SharedString {
        format!("database-object-{}", self.id).into()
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
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum TableMode {
    Data,
    Structure,
}
struct TablePage {
    object: TableRef,
    token: u64,
    mode: TableMode,
    data: Option<(ResultSet, u64, bool)>,
    structure: Option<(ResultSet, ResultSet)>,
    structure_index: usize,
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
impl TablePage {
    fn selected_data(&self) -> ResultSet {
        match self.mode {
            TableMode::Data => self
                .draft
                .as_ref()
                .map(TableDraft::display)
                .unwrap_or_default(),
            TableMode::Structure => self
                .structure
                .as_ref()
                .map(|(columns, indexes)| {
                    if self.structure_index == 0 {
                        columns.clone()
                    } else {
                        indexes.clone()
                    }
                })
                .unwrap_or_default(),
        }
    }
    fn refresh_grid(&self, cx: &mut Context<Workbench>) {
        let data = self.selected_data();
        self.grid.update(cx, |grid, cx| {
            grid.delegate_mut().data = data;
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
        self.draft.as_ref().is_some_and(TableDraft::pending)
            || self.editor.is_some()
            || self.uncertain
    }
}
#[derive(Default)]
pub(super) struct ConnectionBrowser {
    session: Option<Browser>,
    expanded: bool,
    loading: bool,
    error: Option<String>,
    nodes: Vec<Node>,
    selected: Option<Object>,
    tables: Vec<TablePage>,
    active_table: Option<usize>,
}
impl ConnectionBrowser {
    pub(super) fn pending(&self) -> bool {
        self.tables.iter().any(TablePage::pending)
    }
    pub(super) fn working(&self) -> bool {
        self.loading
            || self.nodes.iter().any(Node::loading)
            || self.tables.iter().any(|table| table.busy)
    }
    pub(super) fn has_active_table(&self) -> bool {
        self.active_table.is_some()
    }
    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) -> bool {
        if let Some(table) = self.active_table.and_then(|index| self.tables.get(index)) {
            if let Some(editor) = &table.editor {
                editor.value.read(cx).focus_handle(cx).focus(window, cx);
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
        connection.browse = ConnectionBrowser {
            expanded: true,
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
    fn load_database_catalog(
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
        if !connection.connected {
            return;
        }
        let Some(session) = &connection.browse.session else {
            return;
        };
        let request = match &object {
            None => {
                if connection.browse.loading {
                    return;
                }
                connection.browse.loading = true;
                connection.browse.error = None;
                BrowseRequest::Databases
            }
            Some(object) => {
                let Some(request) = object.request(connection.profile.config.kind()) else {
                    return;
                };
                let Some(node) = Node::find_mut(&mut connection.browse.nodes, object) else {
                    return;
                };
                if node.loading {
                    return;
                }
                node.loading = true;
                node.error = None;
                request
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
            let _ = view.update_in(cx, |this, _, cx| {
                let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) else {
                    return;
                };
                let nodes = match reply {
                    Ok(BrowseReply::Names(names)) => Ok(names
                        .into_iter()
                        .map(|name| {
                            Node::new(match &request {
                                BrowseRequest::Schemas { database } => Object::Schema {
                                    database: database.clone(),
                                    name,
                                },
                                _ => Object::Database(name),
                            })
                        })
                        .collect()),
                    Ok(BrowseReply::Tables(tables)) => Ok(tables
                        .into_iter()
                        .map(|table| Node::new(Object::Table(table)))
                        .collect()),
                    Ok(_) => Err("数据库目录返回了不匹配的结果".into()),
                    Err(error) => Err(format!("{error:#}")),
                };
                if let Some(object) = &object {
                    if let Some(node) = Node::find_mut(&mut connection.browse.nodes, object) {
                        node.loading = false;
                        match nodes {
                            Ok(children) => {
                                node.children = children;
                                node.loaded = true;
                                node.error = None;
                            }
                            Err(error) => node.error = Some(error),
                        }
                    }
                } else {
                    connection.browse.loading = false;
                    match nodes {
                        Ok(nodes) => {
                            connection.browse.nodes = nodes;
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
        self.database.active = Some(id.clone());
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if !connection.connected {
            self.connect_database(window, cx);
        } else {
            connection.browse.expanded = !connection.browse.expanded;
        }
        self.persist(cx);
        cx.notify();
    }
    fn toggle_database_object(
        &mut self,
        id: String,
        object: Object,
        double: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.database.active = Some(id.clone());
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        connection.browse.selected = Some(object.clone());
        if let Object::Table(table) = object {
            if double {
                self.open_database_table(id, table, window, cx);
            }
        } else if !double {
            if let Some(node) = Node::find_mut(&mut connection.browse.nodes, &object) {
                node.expanded = !node.expanded;
                if node.expanded && !node.loaded && !node.loading {
                    self.load_database_catalog(id, Some(object), window, cx);
                }
            }
        }
        cx.notify();
    }
    fn open_database_table(
        &mut self,
        id: String,
        object: TableRef,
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
        if let Some(index) = connection
            .browse
            .tables
            .iter()
            .position(|table| table.object == object)
        {
            connection.browse.active_table = Some(index);
            cx.notify();
            return;
        }
        let grid =
            cx.new(|cx| TableState::new(ResultGrid::default(), window, cx).cell_selectable(true));
        let connection_id = id.clone();
        let table_object = object.clone();
        let selection = cx.subscribe_in(
            &grid,
            window,
            move |this, _, event: &TableEvent, window, cx| {
                if let TableEvent::DoubleClickedCell(row, column) = event {
                    this.open_database_cell(
                        &connection_id,
                        &table_object,
                        *row,
                        *column,
                        window,
                        cx,
                    );
                }
                cx.notify();
            },
        );
        connection.browse.tables.push(TablePage {
            object: object.clone(),
            token: rand::random(),
            mode: TableMode::Data,
            data: None,
            structure: None,
            structure_index: 0,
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
        connection.browse.active_table = Some(connection.browse.tables.len() - 1);
        self.load_database_table(id, object, TableMode::Data, 0, window, cx);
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
        let Some(connection) = self
            .database
            .connections
            .iter_mut()
            .find(|connection| connection.profile.id == id)
        else {
            return;
        };
        if !connection.connected {
            return;
        }
        let Some(table) = connection
            .browse
            .tables
            .iter_mut()
            .find(|table| table.object == object)
        else {
            return;
        };
        if table.busy || (mode == TableMode::Data && table.pending()) {
            return;
        }
        let Some(session) = &connection.browse.session else {
            return;
        };
        let request = match mode {
            TableMode::Data => BrowseRequest::Data {
                table: object.clone(),
                page,
            },
            TableMode::Structure => BrowseRequest::Structure {
                table: object.clone(),
            },
        };
        let response = match session.load(request) {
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
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let reply = response
                .await
                .context("表浏览线程意外退出")
                .and_then(|reply| reply);
            let _ = view.update_in(cx, |this, _, cx| {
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
                        editing,
                    }) => {
                        table.draft = Some(
                            TableDraft::new(&result, editing)
                                .with_kind(connection.profile.config.kind()),
                        );
                        table.data = Some((result, page, has_more));
                    }
                    Ok(BrowseReply::Structure { columns, indexes }) => {
                        table.structure = Some((columns, indexes))
                    }
                    Ok(_) => table.error = Some("表浏览返回了不匹配的结果".into()),
                    Err(error) => table.error = Some(format!("{error:#}")),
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
            .active_table
            .and_then(|index| connection.browse.tables.get_mut(index))
        else {
            return;
        };
        if table.busy {
            return;
        }
        table.mode = mode;
        table.error = None;
        table.refresh_grid(cx);
        let missing = match mode {
            TableMode::Data => table.data.is_none(),
            TableMode::Structure => table.structure.is_none(),
        };
        let object = table.object.clone();
        let id = connection.profile.id.clone();
        if missing {
            self.load_database_table(id, object, mode, 0, window, cx);
        }
        cx.notify();
    }
    fn refresh_database_table(&mut self, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &self.database.connections[index];
        let Some(table) = connection
            .browse
            .active_table
            .and_then(|index| connection.browse.tables.get(index))
        else {
            return;
        };
        let current = table.data.as_ref().map(|(_, page, _)| *page).unwrap_or(0);
        let page = if delta < 0 {
            current.saturating_sub(1)
        } else if delta > 0 {
            current.saturating_add(1)
        } else {
            current
        };
        self.load_database_table(
            connection.profile.id.clone(),
            table.object.clone(),
            table.mode,
            page,
            window,
            cx,
        );
    }
    fn close_database_table(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(connection) = self
            .database
            .index()
            .map(|index| &mut self.database.connections[index])
        else {
            return;
        };
        if let Some(table) = connection.browse.tables.get_mut(index) {
            if table.busy || table.pending() {
                table.error = Some("请先提交或撤销暂存改动，再关闭表标签".into());
                cx.notify();
                return;
            }
        }
        connection.browse.tables.remove(index);
        connection.browse.active_table = match connection.browse.active_table {
            Some(active) if active == index => None,
            Some(active) if active > index => Some(active - 1),
            other => other,
        };
        cx.notify();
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
            connection.profile.group = group.clone();
            self.database.active_group = group.clone();
            if let Some(group) =
                group.and_then(|id| self.database.groups.iter_mut().find(|group| group.id == id))
            {
                group.collapsed = false;
            }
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
                .placeholder("分组名称")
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
            self.database.active_group = Some(id);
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
            window.prompt(
                PromptLevel::Info,
                "暂时无法删除分组",
                Some("组内连接有正在进行的操作，请在操作结束后删除。"),
                &[PromptButton::ok("知道了")],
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
            window.prompt(
                PromptLevel::Warning,
                &format!("删除分组“{}”？", group.name),
                Some(&detail),
                &[PromptButton::cancel("取消"), PromptButton::new("删除分组")],
                cx,
            )
        };
        self.database.group_delete_prompt = true;
        let id = id.to_owned();
        cx.spawn_in(window, async move |view, cx| {
            let confirmed = answer.await.ok() == Some(1);
            let _ = view.update_in(cx, |this, window, cx| {
                let db = &mut this.database;
                db.group_delete_prompt = false;
                if !confirmed {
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
                db.active_group = db
                    .index()
                    .and_then(|i| db.connections[i].profile.group.clone());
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
        let ids: Vec<_> = self
            .database
            .connections
            .iter()
            .filter(|connection| {
                connection.connected
                    && !connection.browse.working()
                    && group.is_none_or(|id| connection.profile.group.as_deref() == Some(id))
            })
            .map(|connection| connection.profile.id.clone())
            .collect();
        for id in ids {
            self.load_database_catalog(id, None, window, cx);
        }
        cx.notify();
    }
    fn database_node(
        &self,
        connection_id: &str,
        node: &Node,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let id = connection_id.to_string();
        let object = node.object.clone();
        let icon = match &node.object {
            Object::Database(_) => assets::IconName::Database,
            Object::Schema { .. } => assets::IconName::FolderOpen,
            Object::Table(_) => assets::IconName::Table,
        };
        let mut body = div().flex().flex_col().child(
            Button::new(node.element_id())
                .ghost()
                .small()
                .w_full()
                .pl(px(12. + depth as f32 * 14.))
                .accessibility_label(node.object.name().to_string())
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Icon::new(if matches!(node.object, Object::Table(_)) {
                                icon
                            } else if node.expanded {
                                assets::IconName::ChevronDown
                            } else {
                                assets::IconName::ChevronRight
                            })
                            .size(px(12.)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_ellipsis()
                                .child(node.object.name().to_string()),
                        ),
                )
                .tooltip(node.object.name().to_string())
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.toggle_database_object(
                        id.clone(),
                        object.clone(),
                        event.click_count() == 2,
                        window,
                        cx,
                    );
                })),
        );
        if node.expanded {
            if node.loading {
                body = body.child(
                    div()
                        .pl(px(26. + depth as f32 * 14.))
                        .py_1()
                        .text_size(px(11.))
                        .text_color(palette.muted)
                        .child("正在加载…"),
                );
            }
            if let Some(error) = &node.error {
                let id = connection_id.to_string();
                let object = node.object.clone();
                body = body.child(
                    div()
                        .pl(px(20. + depth as f32 * 14.))
                        .text_size(px(11.))
                        .text_color(rgb(0xe58b98))
                        .child(error.clone())
                        .child(
                            Button::new(SharedString::from(format!("database-retry-{}", node.id)))
                                .label("重试")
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
            } else if node.loaded && node.children.is_empty() {
                body = body.child(
                    div()
                        .pl(px(26. + depth as f32 * 14.))
                        .py_1()
                        .text_size(px(11.))
                        .text_color(palette.muted)
                        .child("暂无对象"),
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
        let payload = ConnectionDrag {
            id: id.clone(),
            name: connection.profile.name.clone(),
        };
        let mut body = div().flex().flex_col().child(
            div()
                .id(("database-connection", index))
                .test_support()
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .bg(if self.database.active.as_ref() == Some(&id) {
                    palette.tint
                } else {
                    palette.background
                })
                .child(
                    Button::new(("database-expand-connection", index))
                        .ghost()
                        .small()
                        .icon(
                            Icon::new(if connection.browse.expanded {
                                assets::IconName::ChevronDown
                            } else {
                                assets::IconName::ChevronRight
                            })
                            .size(px(12.)),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.toggle_database_connection(toggle_id.clone(), window, cx);
                        })),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(if connection.connected {
                            rgb(0x70bf91).into()
                        } else {
                            palette.muted
                        })
                        .child("●"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .text_ellipsis()
                        .child(connection.profile.name.clone()),
                )
                .on_drag(payload, |payload, _, _, cx| cx.new(|_| payload.clone()))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.database.active = Some(id.clone());
                    this.database.active_group = this
                        .database
                        .connections
                        .iter()
                        .find(|connection| connection.profile.id == id)
                        .and_then(|connection| connection.profile.group.clone());
                    if event.click_count() == 2 {
                        this.toggle_database_connection(id.clone(), window, cx);
                    } else {
                        this.database.focus(window, cx);
                        this.persist(cx);
                        cx.notify();
                    }
                })),
        );
        if connection.browse.expanded && connection.connected {
            if connection.browse.loading {
                body = body.child(
                    div()
                        .pl_5()
                        .text_size(px(11.))
                        .text_color(palette.muted)
                        .child("正在加载数据库…"),
                );
            }
            if let Some(error) = &connection.browse.error {
                body = body.child(
                    div()
                        .pl_4()
                        .text_size(px(11.))
                        .text_color(rgb(0xe58b98))
                        .child(error.clone()),
                );
            }
            let mut visible: Vec<_> = connection
                .browse
                .nodes
                .iter()
                .rev()
                .map(|node| (node, 1))
                .collect();
            while let Some((node, depth)) = visible.pop() {
                body = body.child(self.database_node(&connection.profile.id, node, depth, cx));
                if node.expanded {
                    visible.extend(node.children.iter().rev().map(|child| (child, depth + 1)));
                }
            }
        }
        body.into_any_element()
    }
    fn database_group_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let group = &self.database.groups[index];
        let destination = group.id.clone();
        let header = if let Some(editor) = self
            .database
            .group_editor
            .as_ref()
            .filter(|e| e.id.as_ref() == Some(&group.id))
        {
            Self::database_group_input(editor)
        } else {
            self.database_group_header(index, cx)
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
        if !group.collapsed {
            body = body.child(
                div().pl_3().children(
                    self.database
                        .connections
                        .iter()
                        .enumerate()
                        .filter(|(_, connection)| {
                            connection.profile.group.as_deref() == Some(&group.id)
                        })
                        .map(|(index, _)| self.database_connection_row(index, cx)),
                ),
            );
        }
        body.into_any_element()
    }
    fn database_group_header(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let group = &self.database.groups[index];
        let click_id = group.id.clone();
        let select_id = group.id.clone();
        let menu_group = group.id.clone();
        let rename = group.id.clone();
        let refresh = group.id.clone();
        let delete = group.id.clone();
        let focus = self.database.group_focus.clone();
        let view = cx.entity().downgrade();
        div()
            .id(SharedString::from(format!("database-group-header-{index}")))
            .test_support()
            .key_context("DatabaseFolder")
            .when(
                self.database.active_group.as_ref() == Some(&group.id),
                |el| el.track_focus(&focus),
            )
            .on_action(
                cx.listener(move |this, _: &RenameDatabaseGroup, window, cx| {
                    this.open_database_group(Some(rename.clone()), window, cx)
                }),
            )
            .on_action(
                cx.listener(move |this, _: &RefreshDatabaseGroup, window, cx| {
                    this.refresh_database_tree(Some(&refresh), window, cx)
                }),
            )
            .on_action(
                cx.listener(move |this, _: &DeleteDatabaseGroup, window, cx| {
                    this.remove_database_group(&delete, window, cx)
                }),
            )
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .py_1()
            .cursor_pointer()
            .bg(if self.database.active_group.as_ref() == Some(&group.id) {
                palette.tint
            } else {
                palette.background
            })
            .child(
                Icon::new(if group.collapsed {
                    assets::IconName::ChevronRight
                } else {
                    assets::IconName::ChevronDown
                })
                .size(px(12.)),
            )
            .child(Icon::new(assets::IconName::FolderOpen).size(px(14.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .text_size(px(12.))
                    .child(group.name.clone()),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.database.active_group = Some(select_id.clone());
                    this.database.group_focus.focus(window, cx);
                    window.prevent_default();
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.database.active_group = Some(click_id.clone());
                this.database.group_focus.focus(window, cx);
                if let Some(group) = this
                    .database
                    .groups
                    .iter_mut()
                    .find(|group| group.id == click_id)
                {
                    group.collapsed = !group.collapsed;
                }
                this.persist(cx);
                cx.notify();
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
    pub(super) fn database_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let view = cx.entity().downgrade();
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
                    .p_2()
                    .border_b_1()
                    .border_color(palette.border)
                    .child("数据库连接"),
            )
            .child(
                div()
                    .id("database-connections")
                    .test_support()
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
                    .children(
                        (0..self.database.groups.len())
                            .map(|index| self.database_group_row(index, cx)),
                    )
                    .children(
                        self.database
                            .group_editor
                            .as_ref()
                            .filter(|e| e.id.is_none())
                            .map(Self::database_group_input),
                    )
                    .children(
                        self.database
                            .connections
                            .iter()
                            .enumerate()
                            .filter(|(_, connection)| connection.profile.group.is_none())
                            .map(|(index, _)| self.database_connection_row(index, cx)),
                    )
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
    pub(super) fn database_pages(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(index) = self.database.index() else {
            return div().into_any_element();
        };
        let connection = &self.database.connections[index];
        let palette = Palette::new(self.workspace.dark);
        div()
            .id("database-pages")
            .flex()
            .flex_none()
            .min_h(px(36.))
            .overflow_x_scroll()
            .bg(palette.background)
            .border_b_1()
            .border_color(palette.border)
            .child(
                Button::new("database-query-page")
                    .ghost()
                    .small()
                    .label(connection.profile.config.kind().command_label())
                    .when(!connection.browse.has_active_table(), |button| {
                        button.primary()
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(index) = this.database.index() {
                            this.database.connections[index].browse.active_table = None;
                            this.database.focus(window, cx);
                            cx.notify();
                        }
                    })),
            )
            .children(
                connection
                    .browse
                    .tables
                    .iter()
                    .enumerate()
                    .map(|(table_index, table)| {
                        div()
                            .id(("database-table-page", table_index))
                            .test_support()
                            .flex()
                            .items_center()
                            .gap_1()
                            .pl_2()
                            .pr_1()
                            .border_r_1()
                            .border_color(palette.border)
                            .cursor_pointer()
                            .bg(if connection.browse.active_table == Some(table_index) {
                                palette.tint
                            } else {
                                palette.background
                            })
                            .child(div().text_size(px(12.)).child(format!(
                                "{}{}",
                                table.object.name,
                                if table.pending() { " *" } else { "" }
                            )))
                            .child(
                                Button::new(("database-close-table", table_index))
                                    .label("×")
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.close_database_table(table_index, cx);
                                    })),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(index) = this.database.index() {
                                    this.database.connections[index].browse.active_table =
                                        Some(table_index);
                                    this.database.focus(window, cx);
                                    cx.notify();
                                }
                            }))
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }
    pub(super) fn database_table_center(&self, cx: &mut Context<Self>) -> AnyElement {
        let connection = &self.database.connections[self.database.index().unwrap()];
        let table = &connection.browse.tables[connection.browse.active_table.unwrap()];
        let palette = Palette::new(self.workspace.dark);
        let grid = table.grid.clone();
        let copy_grid = grid.clone();
        let mut body = div()
            .id(("module-workspace", Module::Database as usize))
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.panel)
            .child(self.database_pages(cx))
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(div().text_size(px(17.)).child(table.object.name.clone()))
                    .child(
                        div()
                            .mt_1()
                            .text_size(px(11.))
                            .text_color(palette.muted)
                            .child(format!(
                                "{} · {}",
                                connection.profile.name,
                                table.object.label()
                            )),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        Button::new("database-table-data")
                            .label("数据")
                            .small()
                            .ghost()
                            .when(table.mode == TableMode::Data, |button| button.primary())
                            .disabled(table.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_database_table_mode(TableMode::Data, window, cx)
                            })),
                    )
                    .child(
                        Button::new("database-table-structure")
                            .label("结构")
                            .small()
                            .ghost()
                            .when(table.mode == TableMode::Structure, |button| {
                                button.primary()
                            })
                            .disabled(table.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_database_table_mode(TableMode::Structure, window, cx)
                            })),
                    )
                    .child(
                        Button::new("database-table-refresh")
                            .label("刷新")
                            .small()
                            .disabled(
                                table.busy
                                    || !connection.connected
                                    || (table.mode == TableMode::Data && table.pending()),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.refresh_database_table(0, window, cx)
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("database-table-copy-cell")
                            .label("复制单元格")
                            .small()
                            .disabled(grid.read(cx).selected_cell().is_none())
                            .on_click(move |_, _, cx| {
                                let grid = copy_grid.read(cx);
                                if let Some((row, column)) = grid.selected_cell() {
                                    if let Some(cell) = grid
                                        .delegate()
                                        .data
                                        .rows
                                        .get(row)
                                        .and_then(|row| row.get(column))
                                    {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            cell.text(),
                                        ));
                                    }
                                }
                            }),
                    )
                    .child(
                        Button::new("database-table-copy")
                            .label(if table.mode == TableMode::Data {
                                "复制本页"
                            } else {
                                "复制结构"
                            })
                            .small()
                            .disabled(grid.read(cx).delegate().data.columns.is_empty())
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    grid.read(cx).delegate().data.tsv(),
                                ))
                            }),
                    ),
            );
        if table.mode == TableMode::Structure {
            body = body.child(
                div().flex().gap_2().px_3().py_2().children(
                    (if connection.profile.config.kind() == DriverKind::Elasticsearch {
                        ["Mapping", "Settings"]
                    } else if connection.profile.config.kind() == DriverKind::Mongodb {
                        ["样本字段", "索引"]
                    } else {
                        ["字段", "索引"]
                    })
                    .into_iter()
                    .enumerate()
                    .map(|(part, label)| {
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
                                        .active_table
                                        .and_then(|index| connection.browse.tables.get_mut(index))
                                    {
                                        table.structure_index = part;
                                        table.refresh_grid(cx);
                                        cx.notify();
                                    }
                                }
                            }))
                            .into_any_element()
                    }),
                ),
            );
        }
        if table.mode == TableMode::Data {
            body = body.child(self.database_edit_toolbar(cx));
        }
        if let Some(notice) = &table.notice {
            body = body.child(div().px_3().py_1().text_size(px(12.)).child(notice.clone()));
        }
        if let Some(error) = &table.error {
            body = body.child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(rgb(0xe58b98))
                    .child(error.clone()),
            );
        }
        body = body.child(if table.busy {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(palette.muted)
                .child("正在读取表…")
                .into_any_element()
        } else if table.grid.read(cx).delegate().data.columns.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(palette.muted)
                .child("暂无可显示的内容")
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .child(
                    DataTable::new(&table.grid)
                        .stripe(true)
                        .small()
                        .accessibility_label(if table.mode == TableMode::Data {
                            "表数据"
                        } else {
                            "表结构"
                        }),
                )
                .into_any_element()
        });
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
            body = body.child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_t_1()
                    .border_color(palette.border)
                    .child(
                        Button::new("database-table-prev")
                            .label("上一页")
                            .small()
                            .disabled(table.busy || table.pending() || page == 0)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.refresh_database_table(-1, window, cx)
                            })),
                    )
                    .child(
                        Button::new("database-table-next")
                            .label("下一页")
                            .small()
                            .disabled(table.busy || table.pending() || !more)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.refresh_database_table(1, window, cx)
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(palette.muted)
                            .child(format!(
                                "第 {} 页 · {range} · 每页 {TABLE_PAGE_SIZE} 行",
                                page + 1
                            )),
                    ),
            );
        }
        body.into_any_element()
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
                    .child(Icon::new(assets::IconName::FolderPen).size(px(14.)))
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
                        .text_size(px(12.))
                        .child(editor.error.clone()),
                )
            })
            .into_any_element()
    }
}
