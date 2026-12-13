use super::{display::action_icon, *};
use anyhow::Context as _;
use devkit::database::{
    Cell, ConnectionConfig, ConnectionGroup, ConnectionProfile, ConnectionType, DriverKind,
    ElasticsearchConfig, Execution, MongoConfig, RedisConfig, RedisTopology, ResultSet,
    SavedDatabase, SavedPassword, ServerConfig, Session, SqlDraft, SqliteConfig, TableColumnWidths,
};
use gpui_kit::component::button::ButtonCustomVariant;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputContentType, Textarea, TextareaState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::select::SearchableVec;
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use std::collections::BTreeSet;

mod browser;
mod explain;
mod form;
mod query_drafts;
mod session;
pub(super) use browser::sql_completion_bindings;
use explain::{ExplainPlan, PlanView, QueryReport, QueryReportPage};
use query_drafts::QueryDrafts;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

const SQL_DEFAULT_LABEL: &str = "(Default)";

fn database_product_icon(product: ConnectionType, size: f32) -> Img {
    macro_rules! icon {
        ($file:literal) => {{
            static IMAGE: std::sync::LazyLock<Arc<Image>> = std::sync::LazyLock::new(|| {
                let bytes = include_bytes!(concat!("../../../assets/database-icons/", $file));
                Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
            });
            IMAGE.clone()
        }};
    }
    let image = match product {
        ConnectionType::Mysql => icon!("mysql.png"),
        ConnectionType::Mariadb => icon!("mariadb.png"),
        ConnectionType::Postgres => icon!("postgresql.png"),
        ConnectionType::Kingbase => icon!("kingbase.png"),
        ConnectionType::Dameng => icon!("dameng.png"),
        ConnectionType::SqlServer => icon!("microsoftsqlserver.png"),
        ConnectionType::Oracle => icon!("oracle.png"),
        ConnectionType::Sqlite => icon!("sqlite.png"),
        ConnectionType::Mongodb => icon!("mongodb.png"),
        ConnectionType::Redis => icon!("redis.png"),
        ConnectionType::Elasticsearch => icon!("elasticsearch.png"),
    };
    img(image).size(px(size)).flex_none()
}

fn database_connection_diagram(
    palette: Palette,
    status: ConnectionTestStatus,
    theme: &Theme,
) -> AnyElement {
    let icon_size = px(36.);
    let (line_color, label) = match status {
        ConnectionTestStatus::Untested => (palette.muted.opacity(0.45), "尚未测试连接"),
        ConnectionTestStatus::Testing(_) => (palette.muted.opacity(0.45), "测试连接中…"),
        ConnectionTestStatus::Passed => (theme.success, "连接测试通过"),
        ConnectionTestStatus::Failed => (theme.danger.opacity(0.55), "连接测试失败"),
    };
    let line = || div().flex_1().h(px(2.)).bg(line_color);
    let endpoint = |icon: AnyElement, label: &'static str| {
        div()
            .w(ui_px(64.))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .child(icon)
            .child(Label::new(label))
    };
    div()
        .id("database-form-connection-diagram")
        .test_support()
        .w_full()
        .flex_none()
        .flex()
        .items_start()
        .justify_center()
        .text_size(ui_px(12.))
        .text_color(palette.muted)
        .child(endpoint(
            display::devkit_logo(icon_size)
                .grayscale(true)
                .into_any_element(),
            "DevKit",
        ))
        .child(
            div()
                .id("database-form-connection-line")
                .test_support()
                .aria_label(tr(label))
                .w(px(112.))
                .h(icon_size)
                .flex()
                .items_center()
                .child(line())
                .when(status == ConnectionTestStatus::Failed, |track| {
                    track
                        .child(
                            svg()
                                .data(include_bytes!(
                                    "../../../assets/database-connection-warning.svg"
                                ))
                                .size(px(16.))
                                .flex_none()
                                .text_color(theme.danger)
                                .id("database-form-connection-warning")
                                .test_support(),
                        )
                        .child(line())
                }),
        )
        .child(endpoint(
            Icon::new(assets::IconName::Database)
                .size(icon_size)
                .into_any_element(),
            tr("数据库"),
        ))
        .into_any_element()
}

#[derive(Default)]
struct ResultGrid {
    data: ResultSet,
    query_plan: bool,
    default_cells: BTreeSet<(usize, usize)>,
    inline_cell: Option<(usize, usize, Entity<TextareaState>)>,
    row_marks: Vec<u8>,
    compact_json: bool,
    table_data: bool,
    data_menu: Option<(WeakEntity<Workbench>, u64, DriverKind)>,
    visible_columns: Option<Vec<usize>>,
    widths: BTreeMap<String, u16>,
}
impl ResultGrid {
    fn visible_data(&self, cx: &App) -> ResultSet {
        let indices = (0..self.columns_count(cx))
            .map(|index| self.source_column(index))
            .collect::<Vec<_>>();
        ResultSet {
            columns: indices
                .iter()
                .map(|&index| self.data.columns[index].clone())
                .collect(),
            rows: self
                .data
                .rows
                .iter()
                .map(|row| indices.iter().map(|&index| row[index].clone()).collect())
                .collect(),
            row_count: self.data.rows.len() as u64,
            ..Default::default()
        }
    }

    fn source_column(&self, column: usize) -> usize {
        self.visible_columns
            .as_ref()
            .map_or(column, |visible| visible[column])
    }

    fn visible_column(&self, source: usize) -> Option<usize> {
        match &self.visible_columns {
            Some(visible) => visible.iter().position(|&column| column == source),
            None => (source < self.data.columns.len()).then_some(source),
        }
    }

    fn selected_cell(grid: &TableState<Self>) -> Option<(usize, usize)> {
        let (row, column) = grid.selected_cell()?;
        Some((row, grid.delegate().source_column(column)))
    }

    fn data_context_target(
        &self,
        target: impl ContextMenuExt + IntoElement + 'static,
        row: usize,
        column: Option<usize>,
        cx: &Context<TableState<Self>>,
    ) -> AnyElement {
        let Some((view, token, _)) = &self.data_menu else {
            return target.into_any_element();
        };
        let view = view.clone();
        let token = *token;
        let grid = cx.entity().downgrade();
        target
            .context_menu(move |menu, window, cx| {
                let Some(grid) = grid.upgrade() else {
                    return menu;
                };
                let data = &grid.read(cx).delegate().data;
                let Some(values) = data.rows.get(row).cloned() else {
                    return menu;
                };
                let columns = data.columns.clone();
                DatabaseView::table_grid_menu(
                    &view,
                    token,
                    (row, column),
                    (&columns, &values),
                    menu,
                    window,
                    cx,
                )
            })
            .into_any_element()
    }

    fn cell_preview(&self, row: usize, column: usize) -> String {
        let text = self.data.rows[row][column].text();
        if self.compact_json && text.contains(['\r', '\n']) {
            if let Ok(value @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) =
                serde_json::from_str::<serde_json::Value>(&text)
            {
                return value.to_string();
            }
        }
        text
    }
}
impl TableDelegate for ResultGrid {
    fn columns_count(&self, _: &App) -> usize {
        self.visible_columns
            .as_ref()
            .map_or(self.data.columns.len(), Vec::len)
    }
    fn rows_count(&self, _: &App) -> usize {
        self.data.rows.len()
    }
    fn column(&self, index: usize, _: &App) -> Column {
        let index = self.source_column(index);
        let name = &self.data.columns[index];
        let width = match (self.query_plan, name.as_str()) {
            (true, "id" | "parent" | "rows") => 52.,
            (true, "type" | "key_len" | "filtered" | "notused") => 68.,
            (true, "select_type" | "partitions" | "key" | "ref") => 96.,
            (true, "table" | "possible_keys") => 120.,
            (true, "Extra") => 240.,
            (true, "detail") => 500.,
            (_, "document") => 600.,
            (_, "_source") => 480.,
            (_, "_id") if self.table_data => 200.,
            _ if self.table_data => {
                let label = name
                    .chars()
                    .map(|c| if c.is_ascii() { 7. } else { 12. })
                    .sum::<f32>();
                (label + 30.).clamp(118., 240.)
            }
            _ => 180.,
        };
        let width = if self.table_data {
            self.widths
                .get(name)
                .copied()
                .map_or(width, |width| f32::from(width.clamp(32, 2000)))
        } else {
            width
        };
        Column::new(index.to_string(), name.clone())
            .width(px(width))
            .movable(false)
    }
    fn render_th(
        &mut self,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .when(self.table_data || self.query_plan, |label| {
                label
                    .text_ellipsis()
                    .text_size(ui_px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(Palette::new(cx.global::<Theme>().mode.is_dark()).text)
            })
            .child(self.data.columns[self.source_column(column)].clone())
    }
    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let column = self.source_column(column);
        let cell = &self.data.rows[row][column];
        let is_default = self.default_cells.contains(&(row, column));
        let palette = Palette::new(cx.global::<Theme>().mode.is_dark());
        if let Some((edit_row, edit_column, input)) = &self.inline_cell
            && (*edit_row, *edit_column) == (row, column)
        {
            return div()
                .id("database-inline-cell")
                .test_support()
                .key_context("DatabaseInlineCell")
                .absolute()
                .inset_0()
                .overflow_hidden()
                .border_1()
                .border_color(palette.accent)
                .bg(palette.panel)
                .child(
                    Textarea::new(input)
                        .small()
                        .h(relative(1.))
                        .w_full()
                        .appearance(false)
                        .aria_label(self.data.columns[column].clone()),
                )
                .into_any_element();
        }
        let content = div()
            .w_full()
            .bg(match self.row_marks.get(row).copied().unwrap_or(0) {
                1 => rgba(0x26784855).into(),
                2 => rgba(0xa4772055).into(),
                3 => rgba(0xa83a3a66).into(),
                _ => gpui_kit::Hsla::transparent_black(),
            })
            .text_ellipsis()
            .text_size(ui_px(12.))
            .text_color(if is_default || matches!(cell, Cell::Null) {
                palette.muted
            } else {
                palette.text
            })
            .child(if is_default {
                SQL_DEFAULT_LABEL.to_owned()
            } else {
                self.cell_preview(row, column)
            });
        if let Some((_, _, kind)) = &self.data_menu
            && self.table_data
        {
            let id = match kind {
                DriverKind::Mysql | DriverKind::Sqlite => "mysql-grid-cell",
                DriverKind::Redis => "redis-grid-cell",
                _ => "database-grid-cell",
            };
            let target = div()
                .id((id, row * self.data.columns.len() + column))
                .test_support()
                .absolute()
                .inset_0()
                .px(px(6.))
                .flex()
                .items_center()
                .child(content);
            self.data_context_target(target, row, Some(column), cx)
        } else {
            content.into_any_element()
        }
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div()
            .id(("row", row))
            .when(self.table_data && row < self.data.rows.len(), |line| {
                // The native table row header is 12 px wide. Give that area its
                // own menu trigger while leaving its normal left-click selection intact.
                let gutter = div()
                    .id(("database-grid-row-menu", row))
                    .test_support()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w_3();
                line.relative()
                    .child(self.data_context_target(gutter, row, None, cx))
            })
    }
    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        let column = self.source_column(column);
        Some(if self.default_cells.contains(&(row, column)) {
            SQL_DEFAULT_LABEL.into()
        } else {
            self.data.rows[row][column].text().into()
        })
    }
    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(if self.table_data {
                "当前页没有数据"
            } else {
                "查询成功，结果集为空"
            })
    }
}

struct DatabaseConnection {
    profile: ConnectionProfile,
    password: String,
    saved_password: Option<SavedPassword>,
    main: CommandPane,
    generation: u64,
    description: String,
    browse: browser::ConnectionBrowser,
    object_search: Entity<InputState>,
    _object_search_subscription: Subscription,
    object_column_widths: BTreeMap<String, u16>,
    table_widths: Vec<TableColumnWidths>,
    queries: QueryDrafts,
    query_tabs: BTreeMap<usize, CommandPane>,
}
struct CommandPane {
    tab_order: Option<u64>,
    editor: Entity<EditorState>,
    grid: Entity<TableState<ResultGrid>>,
    session: Option<Session>,
    connected: bool,
    busy: bool,
    cancel_pending: bool,
    switching_database: bool,
    database_picker: Option<Entity<SelectState<SearchableVec<SharedString>>>>,
    schema_picker: Option<browser::QuerySchemaPicker>,
    chat2db: Option<browser::Chat2dbSidebar>,
    refresh_catalog_after_run: Option<browser::Object>,
    execution: Execution,
    query_report: Option<QueryReport>,
    selected_result: Option<usize>,
    show_output: bool,
    show_snippets: bool,
    side_by_side: bool,
    message: String,
    error: bool,
    _subscriptions: Vec<Subscription>,
}
impl CommandPane {
    fn new(
        id: String,
        query: Option<usize>,
        language: &'static str,
        command: String,
        tab_order: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .default_value(command)
        });
        let subscription = cx.subscribe_in(
            &editor,
            window,
            move |this, editor, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(index) = this.database.connection_index(&id)
                {
                    let connection = &mut this.database.connections[index];
                    let text = editor.read(cx).value().to_string();
                    match query {
                        Some(i) => {
                            if let Some(draft) = connection.queries.current.get_mut(&i) {
                                draft.command = text;
                            }
                            cx.notify();
                        }
                        None => {
                            connection.profile.command = text;
                            this.schedule_save(window, cx);
                        }
                    }
                }
            },
        );
        let grid =
            cx.new(|cx| TableState::new(ResultGrid::default(), window, cx).cell_selectable(true));
        let selection = cx.subscribe(&grid, |_, _, _: &TableEvent, cx| cx.notify());
        let mut position = editor.read(cx).cursor_position();
        let cursor = cx.observe(&editor, move |_, editor, cx| {
            let next = editor.read(cx).cursor_position();
            if position != next {
                position = next;
                cx.notify();
            }
        });
        Self {
            tab_order,
            editor,
            grid,
            session: None,
            connected: false,
            busy: false,
            cancel_pending: false,
            switching_database: false,
            database_picker: None,
            schema_picker: None,
            chat2db: None,
            refresh_catalog_after_run: None,
            execution: Execution::default(),
            query_report: None,
            selected_result: None,
            show_output: false,
            show_snippets: true,
            side_by_side: false,
            message: "尚未连接".into(),
            error: false,
            _subscriptions: vec![subscription, selection, cursor],
        }
    }
    fn working(&self) -> bool {
        self.busy || self.cancel_pending || self.switching_database
    }
}

enum QueryAction {
    Run,
    RunGenerated(String),
    Explain,
}
impl DatabaseConnection {
    fn new(profile: ConnectionProfile, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let main = CommandPane::new(
            profile.id.clone(),
            None,
            profile.config.kind().language(),
            profile.command.clone(),
            None,
            window,
            cx,
        );
        let object_search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索对象…")));
        let id = profile.id.clone();
        let object_search_subscription =
            cx.subscribe(&object_search, move |this, input, event, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(index) = this.database.connection_index(&id)
                {
                    let query = input.read(cx).value().trim().to_lowercase();
                    this.database.connections[index]
                        .browse
                        .catalog
                        .filter_list_selection(&query);
                    cx.notify();
                }
            });
        Self {
            profile,
            password: String::new(),
            saved_password: None,
            main,
            generation: 0,
            description: String::new(),
            browse: Default::default(),
            object_search,
            _object_search_subscription: object_search_subscription,
            object_column_widths: BTreeMap::new(),
            table_widths: Vec::new(),
            queries: QueryDrafts::default(),
            query_tabs: BTreeMap::new(),
        }
    }
    fn saved_password(&self) -> &str {
        self.saved_password
            .as_ref()
            .map_or(&self.password, SavedPassword::as_str)
    }
    fn pane(&self, query: Option<usize>) -> Option<&CommandPane> {
        match query {
            Some(i) => self.query_tabs.get(&i),
            None => Some(&self.main),
        }
    }
    fn pane_mut(&mut self, query: Option<usize>) -> Option<&mut CommandPane> {
        match query {
            Some(i) => self.query_tabs.get_mut(&i),
            None => Some(&mut self.main),
        }
    }
    fn working(&self) -> bool {
        self.main.working()
            || self.query_tabs.values().any(CommandPane::working)
            || self.browse.working()
    }
    fn has_unsaved_queries(&self, cx: &App) -> bool {
        self.query_tabs
            .keys()
            .any(|&query| self.query_is_dirty(query, cx))
    }

    fn can_manage(&self, cx: &App) -> bool {
        !self.working() && !self.browse.pending(cx)
    }
}
#[derive(Default)]
struct DatabaseTabs {
    next: u64,
    scroll: ScrollHandle,
    last_revealed: std::cell::Cell<Option<u64>>,
    reveal: std::cell::Cell<Option<u64>>,
}
impl DatabaseTabs {
    fn allocate(&mut self) -> u64 {
        let order = self.next;
        self.next += 1;
        order
    }
}

pub(super) struct DatabaseView<'a> {
    database: &'a DatabaseState,
    dark: bool,
    shortcuts: &'a Shortcuts,
    es_index_details_width: u16,
    chat2db_width: u16,
    has_models: bool,
}

pub(super) struct DatabaseActions<'a> {
    database: &'a mut DatabaseState,
    status: &'a mut WorkbenchStatus,
    focus: &'a FocusHandle,
    dark: bool,
}

impl Workbench {
    pub(super) fn database_actions(&mut self) -> DatabaseActions<'_> {
        DatabaseActions {
            database: &mut self.database,
            status: &mut self.status,
            focus: &self.focus,
            dark: self.workspace.dark,
        }
    }

    pub(super) fn database_view(&self) -> DatabaseView<'_> {
        DatabaseView {
            database: &self.database,
            dark: self.workspace.dark,
            shortcuts: &self.workspace.shortcuts,
            es_index_details_width: self.workspace.es_index_details_width,
            chat2db_width: self.workspace.chat2db_width,
            has_models: !self.workspace.models.remote.is_empty(),
        }
    }
}

pub(super) struct DatabaseSidebar {
    pub(super) auto_hide: bool,
    pub(super) open: bool,
    pub(super) focus: FocusHandle,
    search: Entity<InputState>,
    _search_subscription: Subscription,
    search_collapsed_groups: BTreeSet<String>,
    tree_focus: FocusHandle,
    connection_focus: FocusHandle,
    group_focus: FocusHandle,
    scroll: ScrollHandle,
}

impl DatabaseSidebar {
    fn new(auto_hide: bool, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索连接、分组、地址或用户…")));
        let search_subscription = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.database.sidebar.search_collapsed_groups.clear();
                this.database.sidebar.scroll.set_offset(Point::default());
                cx.notify();
            }
        });
        Self {
            auto_hide,
            open: false,
            focus: cx.focus_handle(),
            search,
            _search_subscription: search_subscription,
            search_collapsed_groups: BTreeSet::new(),
            tree_focus: cx.focus_handle(),
            connection_focus: cx.focus_handle(),
            group_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    fn toggle_pin(&mut self) {
        self.auto_hide = !self.auto_hide;
        self.open = false;
    }
}

pub(super) struct DatabaseState {
    pub(super) sidebar: DatabaseSidebar,
    tabs: DatabaseTabs,
    connections: Vec<DatabaseConnection>,
    active: Option<String>,
    form: Option<ConnectionForm>,
    groups: Vec<ConnectionGroup>,
    selected_group: Option<String>,
    objects_focus: FocusHandle,
    group_editor: Option<browser::GroupEditor>,
    objects_scroll: ScrollHandle,
    object_column_resize_origin: Option<(Pixels, Pixels)>,
    group_delete_prompt: bool,
    table_change_prompt: bool,
}
impl DatabaseState {
    pub(super) fn new(
        mut saved: SavedDatabase,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let groups = saved.groups;
        let sidebar = DatabaseSidebar::new(saved.sidebar_auto_hide, window, cx);
        let connections: Vec<_> = saved
            .connections
            .into_iter()
            .map(|profile| {
                let drafts = saved.queries.remove(&profile.id).unwrap_or_default();
                let password = saved.passwords.remove(&profile.id);
                let mut connection = DatabaseConnection::new(profile, window, cx);
                connection.saved_password = password;
                connection.object_column_widths = saved
                    .object_column_widths
                    .remove(&connection.profile.id)
                    .unwrap_or_default();
                connection.table_widths = saved
                    .table_widths
                    .remove(&connection.profile.id)
                    .unwrap_or_default();
                connection.queries = QueryDrafts::new(drafts);
                connection
            })
            .collect();
        let active = saved.active_connection.or_else(|| {
            connections
                .first()
                .map(|connection| connection.profile.id.clone())
        });
        Self {
            sidebar,
            tabs: DatabaseTabs::default(),
            connections,
            active,
            form: None,
            groups,
            selected_group: None,
            objects_focus: cx.focus_handle(),
            group_editor: None,
            objects_scroll: ScrollHandle::new(),
            object_column_resize_origin: None,
            group_delete_prompt: false,
            table_change_prompt: false,
        }
    }
    pub(super) fn snapshot(&self) -> SavedDatabase {
        SavedDatabase {
            sidebar_auto_hide: self.sidebar.auto_hide,
            connections: self
                .connections
                .iter()
                .map(|connection| connection.profile.clone())
                .collect(),
            active_connection: self.active.clone(),
            groups: self.groups.clone(),
            object_column_widths: self
                .connections
                .iter()
                .filter(|connection| !connection.object_column_widths.is_empty())
                .map(|connection| {
                    (
                        connection.profile.id.clone(),
                        connection.object_column_widths.clone(),
                    )
                })
                .collect(),
            table_widths: self
                .connections
                .iter()
                .filter(|connection| !connection.table_widths.is_empty())
                .map(|connection| {
                    (
                        connection.profile.id.clone(),
                        connection.table_widths.clone(),
                    )
                })
                .collect(),
            passwords: self
                .connections
                .iter()
                .filter_map(|connection| {
                    Some((
                        connection.profile.id.clone(),
                        connection.saved_password.clone()?,
                    ))
                })
                .collect(),
            queries: self
                .connections
                .iter()
                .filter(|c| !c.queries.saved.is_empty())
                .map(|c| {
                    (
                        c.profile.id.clone(),
                        c.queries.saved.values().cloned().collect(),
                    )
                })
                .collect(),
        }
    }
    pub(super) fn submitting(&self) -> bool {
        self.connections.iter().any(|connection| {
            connection.browse.submitting()
                || std::iter::once(&connection.main)
                    .chain(connection.query_tabs.values())
                    .any(|pane| pane.connected && pane.busy)
        })
    }

    pub(super) fn unsaved_edits(&self, cx: &App) -> (bool, bool) {
        let objects = self.connections.iter().any(|c| c.browse.pending(cx));
        let queries = self.connections.iter().any(|c| c.has_unsaved_queries(cx));
        (objects, queries)
    }

    pub(super) fn can_reload(&self, saved: &SavedDatabase, cx: &App) -> bool {
        !self.working()
            && self.connections.iter().all(|connection| {
                !connection.browse.pending(cx)
                    && connection.query_tabs.iter().all(|(&id, pane)| {
                        !connection.query_is_dirty(id, cx)
                            || saved
                                .queries
                                .get(&connection.profile.id)
                                .is_some_and(|queries| {
                                    let draft = &connection.queries.current[&id];
                                    queries.iter().any(|query| {
                                        query.id == id
                                            && query.command
                                                == pane.editor.read(cx).value().as_ref()
                                            && query.same_scope(draft)
                                    })
                                })
                    })
            })
    }
    fn index(&self) -> Option<usize> {
        self.connection_index(self.active.as_deref()?)
    }
    fn current_connection_mut(
        &mut self,
        id: &str,
        generation: u64,
    ) -> Option<&mut DatabaseConnection> {
        self.connections
            .iter_mut()
            .find(|c| c.profile.id == id && c.generation == generation)
    }

    fn connection_index(&self, id: &str) -> Option<usize> {
        self.connections
            .iter()
            .position(|connection| connection.profile.id == id)
    }
    fn select_connection(&mut self, id: &str) -> Option<usize> {
        let index = self.connection_index(id)?;
        self.active = Some(id.to_owned());
        self.selected_group = None;
        self.connections[index].browse.catalog.clear_selection();
        Some(index)
    }
    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(form) = &self.form {
            form.name.read(cx).focus_handle(cx).focus(window, cx);
        } else if let Some(index) = self.index() {
            if self.connections[index].browse.tabs.focus(window, cx) {
                return;
            }
            let connection = &self.connections[index];
            if let browser::DatabasePage::Query(query) = connection.browse.tabs.page
                && let Some(pane) = connection.pane(query)
            {
                pane.editor.read(cx).focus_handle(cx).focus(window, cx);
            } else {
                self.objects_focus.focus(window, cx);
            }
        }
    }
    pub(super) fn form_open(&self) -> bool {
        self.form.is_some()
    }
    pub(super) fn close_form(&mut self) {
        self.form = None;
    }
    pub(super) fn cancel_group_edit(&mut self, window: &mut Window, cx: &mut App) -> bool {
        if self.group_editor.take().is_none() {
            return false;
        }
        if self.selected_group.is_some() {
            self.sidebar.group_focus.focus(window, cx);
        } else {
            self.focus(window, cx);
        }
        true
    }
    pub(super) fn working(&self) -> bool {
        self.connections.iter().any(DatabaseConnection::working)
            || self.form.as_ref().is_some_and(ConnectionForm::testing)
    }
}
struct ConnectionForm {
    id: u64,
    editing: Option<String>,
    group: Option<String>,
    name: Entity<InputState>,
    connection_type: ConnectionType,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    sqlite_path: Entity<InputState>,
    database: Entity<InputState>,
    auth_database: Entity<InputState>,
    mongo_auth: Entity<ChoiceState>,
    redis_auth: Entity<ChoiceState>,
    redis_mode: Entity<ChoiceState>,
    redis_nodes: Entity<InputState>,
    sentinel_service: Entity<InputState>,
    sentinel_auth: Entity<ChoiceState>,
    previous_default_port: u16,
    body_scroll: ScrollHandle,
    tls: bool,
    trust_server_certificate: bool,
    feedback: ConnectionFeedback,
    test_status: ConnectionTestStatus,
    _subscriptions: Vec<Subscription>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectionTestStatus {
    Untested,
    Testing(u64),
    Passed,
    Failed,
}
enum ConnectionFeedback {
    Hidden,
    Testing,
    Success { message: String, _dismiss: Task<()> },
    TestError(String),
    FormError(String),
}
impl DatabaseView<'_> {
    pub(super) fn database_explorer(&self, cx: &mut Context<Workbench>) -> AnyElement {
        self.database_tree(cx)
    }
    pub(super) fn database_center(&self, cx: &mut Context<Workbench>) -> AnyElement {
        match self
            .database
            .index()
            .map(|index| self.database.connections[index].browse.tabs.page)
        {
            Some(browser::DatabasePage::Query(query)) => self.database_query_center(query, cx),
            Some(browser::DatabasePage::Table(_)) => self.database_table_center(cx),
            Some(browser::DatabasePage::NewTable(key)) => self.new_table_center(key, cx),
            Some(browser::DatabasePage::NewCollection(key)) => self.new_collection_center(key, cx),
            Some(browser::DatabasePage::CatalogEditor(key)) => self.catalog_editor_center(key, cx),
            _ => self.database_objects_center(cx),
        }
    }
}
