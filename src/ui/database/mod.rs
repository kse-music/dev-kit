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
pub(super) use browser::sql_completion_bindings;
use explain::{ExplainPlan, PlanView, QueryReport, QueryReportPage};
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
    es_documents: Option<Vec<bool>>,
    widths: BTreeMap<String, u16>,
}
impl ResultGrid {
    fn visible_data(&self, cx: &App) -> ResultSet {
        let indices = (0..self.columns_count(cx))
            .filter_map(|index| self.source_column(index))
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

    fn data_columns_count(&self) -> usize {
        self.visible_columns
            .as_ref()
            .map_or(self.data.columns.len(), Vec::len)
    }

    fn details_column(&self) -> Option<usize> {
        self.es_documents.as_ref()?;
        // Put the action beside _id, or first when _id is hidden.
        Some(usize::from(
            self.visible_columns
                .as_ref()
                .is_none_or(|columns| columns.first() == Some(&0)),
        ))
    }

    fn source_column(&self, column: usize) -> Option<usize> {
        let detail = self.details_column();
        if detail == Some(column) {
            return None;
        }
        let column = column - usize::from(detail.is_some_and(|detail| column > detail));
        Some(
            self.visible_columns
                .as_ref()
                .map_or(column, |visible| visible[column]),
        )
    }

    fn visible_column(&self, source: usize) -> Option<usize> {
        let column = match &self.visible_columns {
            Some(visible) => visible.iter().position(|&column| column == source),
            None => (source < self.data.columns.len()).then_some(source),
        }?;
        Some(column + usize::from(self.details_column().is_some_and(|detail| column >= detail)))
    }

    fn selected_cell(grid: &TableState<Self>) -> Option<(usize, usize)> {
        let (row, column) = grid.selected_cell()?;
        Some((row, grid.delegate().source_column(column)?))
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
                Workbench::table_grid_menu(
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
        self.data_columns_count() + usize::from(self.es_documents.is_some())
    }
    fn rows_count(&self, _: &App) -> usize {
        self.data.rows.len()
    }
    fn column(&self, index: usize, _: &App) -> Column {
        let Some(index) = self.source_column(index) else {
            return Column::new("es-document-details", tr("详情"))
                .width(ui_px(64.))
                .resizable(false)
                .selectable(false)
                .movable(false);
        };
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
            .child(self.source_column(column).map_or_else(
                || tr("详情").to_owned(),
                |column| self.data.columns[column].clone(),
            ))
    }
    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(column) = self.source_column(column) else {
            let available =
                self.es_documents.as_ref().and_then(|rows| rows.get(row)) == Some(&true);
            return Button::new(("es-document-details", row))
                .small()
                .ghost()
                .icon(action_icon(assets::IconName::ChevronRight, true).size(px(14.)))
                .accessibility_label(tr("查看文档"))
                .tooltip(tr("查看文档"))
                .disabled(!available)
                .when_some(self.data_menu.clone(), |button, (view, token, _)| {
                    button.on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = view.update(cx, |this, cx| {
                            this.view_elasticsearch_document(token, row, window, cx);
                        });
                    })
                })
                .into_any_element();
        };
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
        let column = self.source_column(column)?;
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
    drafts: BTreeMap<usize, SqlDraft>,
    saved_queries: BTreeMap<usize, SqlDraft>,
    next_query: usize,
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
                            if let Some(draft) = connection.drafts.get_mut(&i) {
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
            drafts: BTreeMap::new(),
            saved_queries: BTreeMap::new(),
            next_query: 0,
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
    fn can_manage(&self, cx: &App) -> bool {
        !self.working() && !self.browse.pending(cx)
    }
}
#[derive(Default)]
struct TabOrders {
    next: u64,
}

impl TabOrders {
    fn allocate(&mut self) -> u64 {
        let order = self.next;
        self.next += 1;
        order
    }
}

pub(super) struct DatabaseState {
    pub(super) sidebar_auto_hide: bool,
    pub(super) sidebar_open: bool,
    pub(super) sidebar_focus: FocusHandle,
    search: Entity<InputState>,
    _search_subscription: Subscription,
    search_collapsed_groups: BTreeSet<String>,
    connections: Vec<DatabaseConnection>,
    active: Option<String>,
    form: Option<ConnectionForm>,
    groups: Vec<ConnectionGroup>,
    selected_group: Option<String>,
    objects_focus: FocusHandle,
    tree_focus: FocusHandle,
    connection_focus: FocusHandle,
    group_editor: Option<browser::GroupEditor>,
    group_focus: FocusHandle,
    tree_scroll: ScrollHandle,
    objects_scroll: ScrollHandle,
    object_column_resize_origin: Option<(Pixels, Pixels)>,
    tabs_scroll: ScrollHandle,
    tab_orders: TabOrders,
    last_revealed_tab_order: std::cell::Cell<Option<u64>>,
    tab_to_reveal: std::cell::Cell<Option<u64>>,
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
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索连接、分组、地址或用户…")));
        let search_subscription = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.database.search_collapsed_groups.clear();
                this.database.tree_scroll.set_offset(Point::default());
                cx.notify();
            }
        });
        let connections: Vec<_> = saved
            .connections
            .into_iter()
            .map(|profile| {
                let mut drafts = saved.queries.remove(&profile.id).unwrap_or_default();
                if profile.config.kind() == DriverKind::SqlServer {
                    for draft in &mut drafts {
                        // Earlier profiles kept saved queries directly under their database.
                        draft.schema.get_or_insert_with(|| "dbo".into());
                    }
                }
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
                connection.drafts = drafts.into_iter().map(|draft| (draft.id, draft)).collect();
                connection.saved_queries = connection.drafts.clone();
                connection.next_query = connection
                    .drafts
                    .last_key_value()
                    .map_or(0, |(&id, _)| id + 1);
                connection
            })
            .collect();
        let active = saved.active_connection.or_else(|| {
            connections
                .first()
                .map(|connection| connection.profile.id.clone())
        });
        Self {
            sidebar_auto_hide: saved.sidebar_auto_hide,
            sidebar_open: false,
            sidebar_focus: cx.focus_handle(),
            search,
            _search_subscription: search_subscription,
            search_collapsed_groups: BTreeSet::new(),
            connections,
            active,
            form: None,
            groups,
            selected_group: None,
            objects_focus: cx.focus_handle(),
            tree_focus: cx.focus_handle(),
            connection_focus: cx.focus_handle(),
            group_editor: None,
            group_focus: cx.focus_handle(),
            tree_scroll: ScrollHandle::new(),
            objects_scroll: ScrollHandle::new(),
            object_column_resize_origin: None,
            tabs_scroll: ScrollHandle::new(),
            tab_orders: TabOrders::default(),
            last_revealed_tab_order: std::cell::Cell::default(),
            tab_to_reveal: std::cell::Cell::default(),
            group_delete_prompt: false,
            table_change_prompt: false,
        }
    }
    pub(super) fn snapshot(&self) -> SavedDatabase {
        SavedDatabase {
            sidebar_auto_hide: self.sidebar_auto_hide,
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
                .filter(|c| !c.saved_queries.is_empty())
                .map(|c| {
                    (
                        c.profile.id.clone(),
                        c.saved_queries.values().cloned().collect(),
                    )
                })
                .collect(),
        }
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
                                    let draft = &connection.drafts[&id];
                                    queries.iter().any(|query| {
                                        query.id == id
                                            && query.command
                                                == pane.editor.read(cx).value().as_ref()
                                            && query.database == draft.database
                                            && query.schema == draft.schema
                                    })
                                })
                    })
            })
    }
    fn index(&self) -> Option<usize> {
        self.connection_index(self.active.as_deref()?)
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
        self.connections[index].browse.clear_selection();
        Some(index)
    }
    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(form) = &self.form {
            form.name.read(cx).focus_handle(cx).focus(window, cx);
        } else if let Some(index) = self.index() {
            if self.connections[index].browse.focus(window, cx) {
                return;
            }
            let connection = &self.connections[index];
            if let browser::DatabasePage::Query(query) = connection.browse.page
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
            self.group_focus.focus(window, cx);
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
impl ConnectionFeedback {
    fn success(description: String, cx: &mut Context<Workbench>) -> Self {
        let timer = cx.background_executor().timer(Duration::from_secs(3));
        let dismiss = cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |this, cx| {
                if let Some(form) = &mut this.database.form {
                    form.feedback = Self::Hidden;
                    cx.notify();
                }
            });
        });
        Self::Success {
            message: format!("连接成功 · {description}"),
            _dismiss: dismiss,
        }
    }
    fn message(&self) -> &str {
        match self {
            Self::Hidden => "",
            Self::Testing => "正在测试连接…",
            Self::Success { message, .. } | Self::TestError(message) | Self::FormError(message) => {
                message
            }
        }
    }
    fn is_error(&self) -> bool {
        matches!(self, Self::TestError(_) | Self::FormError(_))
    }
    fn clear_on_edit(&mut self) -> bool {
        if matches!(
            self,
            Self::FormError(_) | Self::Success { .. } | Self::Testing
        ) {
            *self = Self::Hidden;
            true
        } else {
            false
        }
    }
}
impl ConnectionForm {
    fn testing(&self) -> bool {
        matches!(self.test_status, ConnectionTestStatus::Testing(_))
    }

    fn parameters_changed(&mut self) -> bool {
        let had_test = self.test_status != ConnectionTestStatus::Untested;
        self.test_status = ConnectionTestStatus::Untested;
        self.feedback.clear_on_edit() || had_test
    }

    fn finish_test(&mut self, result: anyhow::Result<String>, cx: &mut Context<Workbench>) {
        (self.test_status, self.feedback) = match result {
            Ok(description) => (
                ConnectionTestStatus::Passed,
                ConnectionFeedback::success(description, cx),
            ),
            Err(error) => (
                ConnectionTestStatus::Failed,
                ConnectionFeedback::TestError(format!("{error:#}")),
            ),
        };
    }

    fn database_placeholder(kind: DriverKind) -> &'static str {
        if kind == DriverKind::Postgres {
            tr("留空连接与用户名同名的数据库")
        } else if kind == DriverKind::Oracle {
            "例如 FREEPDB1"
        } else if kind == DriverKind::SqlServer {
            "留空使用登录用户的默认数据库"
        } else if kind == DriverKind::Dameng {
            "留空使用登录用户的默认模式"
        } else {
            "数据库名"
        }
    }
    fn credential_fields(&self, kind: DriverKind, cx: &App) -> (bool, bool) {
        match kind {
            DriverKind::Mongodb => {
                let password = self
                    .mongo_auth
                    .read(cx)
                    .selected_value()
                    .is_some_and(|v| v == "密码");
                (password, password)
            }
            DriverKind::Redis => match self
                .redis_auth
                .read(cx)
                .selected_value()
                .map(|v| v.as_ref())
            {
                Some("用户名和密码") => (true, true),
                Some("密码") => (false, true),
                _ => (false, false),
            },
            DriverKind::Sqlite => (false, false),
            _ => (true, true),
        }
    }
    fn redis_mode<'a>(&'a self, cx: &'a App) -> &'a str {
        self.redis_mode
            .read(cx)
            .selected_value()
            .map(|s| s.as_ref())
            .unwrap_or("单机")
    }
    fn update_default_port(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        let kind = self.connection_type.driver();
        let port = if kind == DriverKind::Redis && self.redis_mode(cx) == "哨兵" {
            26379
        } else {
            self.connection_type.port()
        };
        if self.port.read(cx).value() == self.previous_default_port.to_string() {
            self.port.update(cx, |state, cx| {
                state.set_value(port.to_string(), window, cx)
            });
        }
        self.previous_default_port = port;
    }
    fn values(&self, cx: &App) -> anyhow::Result<(ConnectionProfile, String)> {
        let kind = self.connection_type.driver();
        let (with_user, with_password) = self.credential_fields(kind, cx);
        let password = if with_password {
            self.password.read(cx).value().to_string()
        } else {
            String::new()
        };
        let host = self.host.read(cx).value().trim().to_string();
        let server = ServerConfig {
            host: host.clone(),
            port: if kind == DriverKind::Sqlite {
                0
            } else {
                self.port
                    .read(cx)
                    .value()
                    .parse::<u16>()
                    .context("端口必须在 1–65535 之间")?
            },
            user: if with_user {
                self.user.read(cx).value().trim().into()
            } else {
                String::new()
            },
            database: if matches!(
                kind,
                DriverKind::Postgres
                    | DriverKind::Dameng
                    | DriverKind::SqlServer
                    | DriverKind::Oracle
            ) {
                self.database.read(cx).value().trim().into()
            } else {
                kind.default_database().into()
            },
            tls: self.tls,
        };
        let config = match kind {
            DriverKind::Sqlite => ConnectionConfig::Sqlite(SqliteConfig {
                path: self.sqlite_path.read(cx).value().trim().into(),
            }),
            DriverKind::Mysql if self.connection_type == ConnectionType::Mariadb => {
                ConnectionConfig::mariadb(server)
            }
            DriverKind::Mysql => ConnectionConfig::mysql(server),
            DriverKind::Postgres if self.connection_type == ConnectionType::Kingbase => {
                ConnectionConfig::kingbase(server)
            }
            DriverKind::Postgres => ConnectionConfig::postgres(server),
            DriverKind::Dameng => ConnectionConfig::Dameng {
                server,
                show_system_objects: false,
            },
            DriverKind::SqlServer => ConnectionConfig::SqlServer {
                server,
                trust_server_certificate: self.trust_server_certificate,
                show_system_objects: false,
            },
            DriverKind::Oracle => ConnectionConfig::Oracle {
                server,
                show_system_objects: false,
            },
            DriverKind::Mongodb => ConnectionConfig::Mongodb(MongoConfig {
                host: server.host,
                port: server.port,
                user: server.user,
                database: server.database,
                auth_database: self.auth_database.read(cx).value().trim().into(),
                tls: server.tls,
            }),
            DriverKind::Redis => {
                let nodes = || {
                    let text = self.redis_nodes.read(cx).value();
                    if text.trim().is_empty() {
                        Ok(Vec::new())
                    } else {
                        text.split([',', '，'])
                            .map(str::parse)
                            .collect::<anyhow::Result<Vec<_>>>()
                    }
                };
                let topology = match self.redis_mode(cx) {
                    "集群" => RedisTopology::Cluster { nodes: nodes()? },
                    "哨兵" => RedisTopology::Sentinel {
                        nodes: nodes()?,
                        service: self.sentinel_service.read(cx).value().trim().into(),
                        authenticate_sentinel: self
                            .sentinel_auth
                            .read(cx)
                            .selected_value()
                            .is_some_and(|s| s == "使用 Redis 凭据"),
                    },
                    _ => RedisTopology::Standalone,
                };
                ConnectionConfig::Redis(RedisConfig {
                    host: server.host,
                    port: server.port,
                    user: server.user,
                    database: 0,
                    topology,
                    tls: server.tls,
                })
            }
            DriverKind::Elasticsearch => ConnectionConfig::Elasticsearch(ElasticsearchConfig {
                host: server.host,
                port: server.port,
                user: server.user,
                tls: server.tls,
            }),
        };
        config.validate()?;
        if kind == DriverKind::Redis && with_password && !with_user {
            anyhow::ensure!(!password.is_empty(), "请填写 Redis 验证密码");
        }
        if with_user && matches!(kind, DriverKind::Mongodb | DriverKind::Redis) {
            anyhow::ensure!(!config.endpoint().2.is_empty(), "请填写验证用户名");
        }
        anyhow::ensure!(
            !matches!(kind, DriverKind::Mongodb | DriverKind::Elasticsearch)
                || !config.endpoint().2.is_empty()
                || password.is_empty(),
            "使用密码认证时请填写用户名"
        );
        let name = self.name.read(cx).value().trim().to_string();
        Ok((
            ConnectionProfile {
                id: self
                    .editing
                    .clone()
                    .unwrap_or_else(|| format!("connection-{:016x}", rand::random::<u64>())),
                name: if name.is_empty() {
                    if let ConnectionConfig::Sqlite(s) = &config {
                        s.path
                            .file_stem()
                            .context("请选择数据库文件")?
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        format!("{host}:{}", config.endpoint().1)
                    }
                } else {
                    name
                },
                config,
                command: String::new(),
                group: self.group.clone(),
            },
            password,
        ))
    }
}

impl Workbench {
    pub(super) fn open_database_form(
        &mut self,
        editing: Option<&str>,
        group: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.database.group_editor = None;
        let connection = if let Some(id) = editing {
            let Some(index) = self.database.connection_index(id) else {
                return;
            };
            let connection = &self.database.connections[index];
            if !connection.can_manage(cx) {
                return;
            }
            Some(connection)
        } else {
            None
        };
        let connection_type = connection
            .map(|connection| connection.profile.config.connection_type())
            .unwrap_or_default();
        let kind = connection_type.driver();
        let server = connection
            .map(|connection| {
                let config = &connection.profile.config;
                let (host, port, user, tls) = config.endpoint();
                ServerConfig {
                    host: host.into(),
                    port,
                    user: user.into(),
                    database: match config {
                        ConnectionConfig::Postgres { server: s, .. }
                        | ConnectionConfig::Kingbase { server: s, .. } => s.database.clone(),
                        _ => config.database(),
                    },
                    tls,
                }
            })
            .unwrap_or_else(|| ServerConfig {
                host: "127.0.0.1".into(),
                port: connection_type.port(),
                user: connection_type.default_user().into(),
                database: kind.default_database().into(),
                tls: false,
            });
        let name_value = connection
            .map(|connection| connection.profile.name.clone())
            .unwrap_or_default();
        let password_value = connection
            .map(DatabaseConnection::saved_password)
            .unwrap_or_default();
        let editing = connection.map(|connection| connection.profile.id.clone());
        let auth_value = match connection.map(|connection| &connection.profile.config) {
            Some(ConnectionConfig::Mongodb(config)) => config.auth_database.clone(),
            _ => "admin".into(),
        };
        let redis = connection.and_then(|c| match &c.profile.config {
            ConnectionConfig::Redis(config) => Some(config),
            _ => None,
        });
        let (mode_index, service, authenticate_sentinel) = match redis.map(|r| &r.topology) {
            Some(RedisTopology::Cluster { .. }) => (1, "", false),
            Some(RedisTopology::Sentinel {
                service,
                authenticate_sentinel,
                ..
            }) => (2, service.as_str(), *authenticate_sentinel),
            _ => (0, "", false),
        };
        let nodes = redis
            .into_iter()
            .flat_map(|r| r.topology.nodes())
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let input = |value: String,
                     placeholder: &'static str,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder(placeholder)
            })
        };
        let sqlite = connection.and_then(|c| match &c.profile.config {
            ConnectionConfig::Sqlite(s) => Some(s),
            _ => None,
        });
        let sqlite_path = input(
            sqlite
                .map(|s| s.path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            "SQLite 数据库文件的完整路径",
            window,
            cx,
        );
        let mongo_auth = cx.new(|cx| {
            SelectState::new(
                vec!["无认证".into(), "密码".into()],
                Some(IndexPath::new(usize::from(
                    kind == DriverKind::Mongodb && !server.user.is_empty(),
                ))),
                window,
                cx,
            )
        });
        let redis_auth_index = if kind != DriverKind::Redis {
            0
        } else if !server.user.is_empty() {
            2
        } else if !password_value.is_empty() {
            1
        } else {
            0
        };
        let redis_auth = cx.new(|cx| {
            SelectState::new(
                vec!["无认证".into(), "密码".into(), "用户名和密码".into()],
                Some(IndexPath::new(redis_auth_index)),
                window,
                cx,
            )
        });
        let name = input(name_value, "例如：本地开发库", window, cx);
        let host = input(server.host, "主机或 IP 地址", window, cx);
        let port = input(server.port.to_string(), "端口", window, cx);
        let user = input(server.user, "用户名", window, cx);
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(password_value)
                .placeholder(tr("连接密码"))
                .masked(true)
        });
        let database = input(
            server.database,
            ConnectionForm::database_placeholder(kind),
            window,
            cx,
        );
        let redis_nodes = input(nodes, "主机:端口，多个节点用逗号分隔", window, cx);
        let sentinel_service = input(service.into(), "例如：mymaster", window, cx);
        let redis_mode = cx.new(|cx| {
            SelectState::new(
                vec!["单机".into(), "集群".into(), "哨兵".into()],
                Some(IndexPath::new(mode_index)),
                window,
                cx,
            )
        });
        let sentinel_auth = cx.new(|cx| {
            SelectState::new(
                vec!["无认证".into(), "使用 Redis 凭据".into()],
                Some(IndexPath::new(usize::from(authenticate_sentinel))),
                window,
                cx,
            )
        });
        let auth_database = input(auth_value, "admin", window, cx);
        let mut subscriptions = Vec::from(
            [&redis_mode, &mongo_auth, &redis_auth, &sentinel_auth].map(|select| {
                cx.subscribe_in(
                    select,
                    window,
                    |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                        if let Some(form) = &mut this.database.form {
                            form.update_default_port(window, cx);
                            form.parameters_changed();
                            cx.notify();
                        }
                    },
                )
            }),
        );
        subscriptions.push(cx.subscribe_in(
            &password,
            window,
            |_, password, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) && password.read(cx).text().len() == 0 {
                    password.update(cx, |state, cx| state.set_masked(true, window, cx));
                }
            },
        ));
        subscriptions.extend(
            [
                &name,
                &host,
                &port,
                &user,
                &password,
                &sqlite_path,
                &database,
                &auth_database,
                &redis_nodes,
                &sentinel_service,
            ]
            .map(|input| {
                cx.subscribe(input, |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change)
                        && let Some(form) = &mut this.database.form
                    {
                        let changed = if input == form.name {
                            form.feedback.clear_on_edit()
                        } else {
                            form.parameters_changed()
                        };
                        if changed {
                            cx.notify();
                        }
                    }
                })
            }),
        );
        self.database.form = Some(ConnectionForm {
            id: rand::random(),
            editing,
            group,
            name,
            connection_type,
            host,
            port,
            user,
            password,
            sqlite_path,
            database,
            mongo_auth,
            redis_auth,
            auth_database,
            redis_mode,
            redis_nodes,
            sentinel_service,
            sentinel_auth,
            previous_default_port: if mode_index == 2 {
                26379
            } else {
                connection_type.port()
            },
            body_scroll: ScrollHandle::new(),
            tls: server.tls,
            trust_server_certificate: connection.is_some_and(|c| {
                matches!(
                    c.profile.config,
                    ConnectionConfig::SqlServer {
                        trust_server_certificate: true,
                        ..
                    }
                )
            }),
            feedback: ConnectionFeedback::Hidden,
            test_status: ConnectionTestStatus::Untested,
            _subscriptions: subscriptions,
        });
        self.database.focus(window, cx);
        cx.notify();
    }
    fn select_database_form_type(
        &mut self,
        connection_type: ConnectionType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &mut self.database.form else {
            return;
        };
        if form.testing() || form.connection_type == connection_type {
            return;
        }
        let previous = std::mem::replace(&mut form.connection_type, connection_type);
        form.trust_server_certificate = false;
        let kind = connection_type.driver();
        form.update_default_port(window, cx);
        if form.user.read(cx).value() == previous.default_user() {
            form.user.update(cx, |state, cx| {
                state.set_value(connection_type.default_user(), window, cx)
            });
        }
        form.database.update(cx, |state, cx| {
            state.set_placeholder(ConnectionForm::database_placeholder(kind), window, cx);
            state.set_value(kind.default_database(), window, cx)
        });
        form.parameters_changed();
        form.body_scroll.set_offset(Point::default());
        form.name.focus_handle(cx).focus(window, cx);
        cx.notify();
    }
    fn pick_sqlite_file(&mut self, create: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.database.form.as_ref().map(|f| f.id) else {
            return;
        };
        let prompt = if create {
            dialogs::save_file("database.sqlite3", cx)
        } else {
            dialogs::open_file("选择 SQLite 数据库文件", cx)
        };
        cx.spawn_in(window, async move |view, cx| {
            let result = match prompt.await {
                Ok(Some(path)) if create => {
                    cx.background_executor()
                        .spawn(async move {
                            SqliteConfig::create_file(&path)?;
                            Ok(Some(path))
                        })
                        .await
                }
                other => other,
            };
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(form) = this
                    .database
                    .form
                    .as_mut()
                    .filter(|f| f.id == id && f.connection_type == ConnectionType::Sqlite)
                else {
                    return;
                };
                match result {
                    Ok(Some(path)) => {
                        form.sqlite_path.update(cx, |s, cx| {
                            s.set_value(path.to_string_lossy().into_owned(), window, cx)
                        });
                        form.parameters_changed();
                    }
                    Ok(None) => return,
                    Err(error) => {
                        form.feedback = ConnectionFeedback::FormError(format!("{error:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn save_database_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.try_save_database_form(window, cx)
            && let Some(form) = &mut self.database.form
        {
            form.feedback = ConnectionFeedback::FormError(format!("{error:#}"));
            cx.notify();
        }
    }
    fn try_save_database_form(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let Some(form) = &self.database.form else {
            return Ok(());
        };
        if form.testing() {
            return Ok(());
        }
        let (mut profile, password) = form.values(cx)?;
        let index = form
            .editing
            .as_ref()
            .map(|id| self.database.connection_index(id).context("连接已移除"))
            .transpose()?;
        let mut saved = self.database.snapshot();
        if let Some(index) = index {
            let existing = &self.database.connections[index];
            anyhow::ensure!(existing.can_manage(cx), "请在连接操作结束后保存。");
            anyhow::ensure!(
                !existing
                    .query_tabs
                    .keys()
                    .any(|&query| existing.query_is_dirty(query, cx)),
                "请先保存或关闭该连接中有未保存修改的查询。"
            );
            profile.group = existing.profile.group.clone();
            if profile.config.kind() == existing.profile.config.kind()
                && let Some(show) = existing.profile.config.system_objects_visibility()
            {
                profile.config.set_system_objects_visibility(show);
            }
            if profile.config.kind() == DriverKind::Elasticsearch
                && existing.profile.config.kind() == DriverKind::Elasticsearch
            {
                profile.command = existing.profile.command.clone();
            }
            saved.connections[index] = profile.clone();
        } else {
            saved.connections.push(profile.clone());
        }
        let saved_password = SavedPassword::new(password.clone());
        if let Some(password) = &saved_password {
            saved.passwords.insert(profile.id.clone(), password.clone());
        } else {
            saved.passwords.remove(&profile.id);
        }
        self.save_workspace(saved).context("保存数据库连接失败")?;
        let id = profile.id.clone();
        let mut reopen = false;
        if let Some(index) = index {
            let connection = &mut self.database.connections[index];
            reopen = connection.main.connected;
            if profile.config.kind() != connection.profile.config.kind() {
                let mut replacement = DatabaseConnection::new(profile, window, cx);
                replacement.object_column_widths =
                    std::mem::take(&mut connection.object_column_widths);
                replacement.saved_queries = std::mem::take(&mut connection.saved_queries);
                replacement.next_query = connection.next_query;
                *connection = replacement;
            } else {
                connection.profile = profile;
            }
            connection.password = password;
            connection.saved_password = saved_password;
            connection.main.session = None;
            connection.main.connected = false;
            connection.main.tab_order = None;
            connection.generation += 1;
            connection.query_tabs.clear();
            connection.drafts = connection.saved_queries.clone();
            connection.browse = browser::ConnectionBrowser::default();
            connection.description.clear();
            connection.main.error = false;
            connection.main.message = "配置已保存 · 未连接".into();
        } else {
            let mut connection = DatabaseConnection::new(profile, window, cx);
            connection.password = password;
            connection.saved_password = saved_password;
            self.database.connections.push(connection);
        }
        self.database.form = None;
        self.database.focus(window, cx);
        if reopen {
            self.connect_database(&id, window, cx);
        }
        cx.notify();
        Ok(())
    }
    fn test_database_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.database.form else {
            return;
        };
        if form.testing() {
            return;
        }
        let connection = form
            .values(cx)
            .and_then(|(profile, password)| Session::connect(profile.config, password));
        let (session, response) = match connection {
            Ok(value) => value,
            Err(error) => {
                form.finish_test(Err(error), cx);
                cx.notify();
                return;
            }
        };
        let attempt = ConnectionTestStatus::Testing(rand::random());
        form.test_status = attempt;
        form.feedback = ConnectionFeedback::Testing;
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("连接测试线程意外退出")
                .and_then(|result| result);
            drop(session);
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(form) = &mut this.database.form
                    && form.test_status == attempt
                {
                    form.finish_test(result, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn connect_database(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if !connection.can_manage(cx) || connection.main.connected {
            return;
        }
        let password = connection.saved_password().to_owned();
        let (session, response) =
            match Session::connect(connection.profile.config.clone(), password.clone()) {
                Ok(value) => value,
                Err(error) => {
                    connection.main.message = format!("{error:#}");
                    connection.main.error = true;
                    cx.notify();
                    return;
                }
            };
        connection.password = password;
        connection.generation += 1;
        let generation = connection.generation;
        let id = connection.profile.id.clone();
        connection.main.session = Some(session);
        connection.main.busy = true;
        connection.main.message = "正在连接…".into();
        connection.main.error = false;
        connection.main.execution = Execution::default();
        connection.main.query_report = None;
        connection.main.selected_result = None;
        connection.main.grid.update(cx, |grid, cx| {
            grid.delegate_mut().data = ResultSet::default();
            grid.refresh(cx);
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("数据库后台线程意外退出")
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) else {
                    return;
                };
                connection.main.busy = false;
                connection.main.error = result.is_err();
                match result {
                    Ok(description) => {
                        connection.main.connected = true;
                        connection.description = description.clone();
                        connection.main.message = format!("已连接 · {description}");
                    }
                    Err(error) => {
                        connection.main.connected = false;
                        connection.main.session = None;
                        connection.description.clear();
                        connection.main.message = format!("{error:#}");
                    }
                }
                if connection.main.connected {
                    this.start_database_browser(&id, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn run_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_database_command(QueryAction::Run, window, cx);
    }

    fn run_database_command(
        &mut self,
        action: QueryAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.database.form_open() || self.database.group_editor.is_some() {
            return;
        }
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        let browser::DatabasePage::Query(query) = connection.browse.page else {
            return;
        };
        let kind = connection.profile.config.kind();
        let explain = matches!(action, QueryAction::Explain);
        if explain && !kind.supports_explain() {
            return;
        }
        if kind == DriverKind::Mongodb {
            let database = query
                .map(|i| connection.drafts[&i].database.clone())
                .unwrap_or_else(|| connection.profile.config.database());
            if connection.browse.changing_database(&database) {
                return;
            }
        }
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        let database = query.map(|query| &connection.drafts[&query]).map_or_else(
            || connection.profile.config.database(),
            |draft| {
                draft.schema.as_ref().map_or_else(
                    || draft.database.clone(),
                    |schema| format!("{}.{schema}", draft.database),
                )
            },
        );
        let profile = connection.profile.name.clone();
        let run_selection = matches!(
            kind,
            DriverKind::Mysql
                | DriverKind::Sqlite
                | DriverKind::Dameng
                | DriverKind::Oracle
                | DriverKind::SqlServer
        ) || (explain && kind == DriverKind::Postgres);
        let Some(pane) = connection.pane_mut(query) else {
            return;
        };
        if pane.working() || !pane.connected {
            return;
        }
        let Some(session) = &pane.session else { return };
        let (command, editor_command) = match action {
            QueryAction::RunGenerated(sql) => (sql, None),
            QueryAction::Run | QueryAction::Explain => {
                let editor = pane.editor.read(cx);
                let full = editor.value().to_string();
                let selection = run_selection.then(|| editor.selected_text().to_string());
                let command = selection
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| full.clone());
                (command, Some(full))
            }
        };
        let mut report = QueryReport::new(explain, profile, database, command.clone());
        pane.show_output = true;
        let response = if explain {
            session.explain(command).map(|response| (None, response))
        } else if matches!(
            kind,
            DriverKind::Mysql | DriverKind::Postgres | DriverKind::Sqlite
        ) {
            session
                .execute_with_preview(command)
                .map(|(preview, response)| (Some(preview), response))
        } else {
            session.execute(command).map(|response| (None, response))
        };
        let (preview, response) = match response {
            Ok(response) => response,
            Err(error) => {
                pane.message = format!("{error:#}");
                pane.error = true;
                report.finished = Some(chrono::Local::now());
                pane.selected_result = None;
                pane.execution = Execution {
                    error: Some(pane.message.clone()),
                    ..Default::default()
                };
                pane.query_report = Some(report);
                cx.notify();
                return;
            }
        };
        pane.busy = true;
        pane.message = if explain {
            tr("正在生成执行计划…")
        } else {
            "正在执行…"
        }
        .into();
        pane.error = false;
        pane.execution = Execution::default();
        pane.query_report = Some(report);
        pane.selected_result = None;
        let refresh_after_run = editor_command.is_some() && !explain;
        if let Some(command) = editor_command {
            match query {
                Some(i) => connection.drafts.get_mut(&i).unwrap().command = command,
                None => connection.profile.command = command,
            }
        }
        cx.spawn_in(window, async move |view, cx| {
            if let Some(preview) = preview
                && let Ok(data) = preview.await
            {
                let _ = view.update_in(cx, |this, _, cx| {
                    let Some(pane) = this
                        .database
                        .connections
                        .iter_mut()
                        .find(|connection| {
                            connection.profile.id == id && connection.generation == generation
                        })
                        .and_then(|connection| connection.pane_mut(query))
                    else {
                        return;
                    };
                    if !pane.session.as_ref().is_some_and(Session::can_show_preview) {
                        return;
                    }
                    let Some(report) = &mut pane.query_report else {
                        return;
                    };
                    report.preview_rows = Some(data.rows.len());
                    if report.page == QueryReportPage::Messages {
                        report.page = QueryReportPage::Preview;
                    }
                    pane.grid.update(cx, |grid, cx| {
                        let delegate = grid.delegate_mut();
                        delegate.query_plan = false;
                        delegate.data = data;
                        grid.refresh(cx);
                    });
                    cx.notify();
                });
            }
            let result = response.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) else {
                    return;
                };
                let Some(pane) = connection.pane_mut(query) else {
                    return;
                };
                pane.busy = false;
                let cancellation_error = pane.error.then(|| pane.message.clone());
                pane.execution = result.unwrap_or_else(|_| Execution {
                    error: Some("数据库后台线程意外退出，请重新连接".into()),
                    disconnected: true,
                    ..Default::default()
                });
                if pane.execution.disconnected {
                    pane.connected = false;
                    pane.session = None;
                    if let Some(chat) = &mut pane.chat2db {
                        chat.cancel();
                    }
                }
                pane.error = pane.execution.error.is_some();
                let elapsed = pane.execution.elapsed.as_millis();
                pane.message = if pane.execution.cancelled {
                    format!(
                        "已请求取消查询 · {elapsed} ms{}",
                        pane.execution
                            .error
                            .as_ref()
                            .map(|error| format!(" · {error}"))
                            .unwrap_or_default()
                    )
                } else if let Some(error) = &pane.execution.error {
                    let status = if explain {
                        tr("解释失败")
                    } else {
                        "执行失败"
                    };
                    format!("{status} · {elapsed} ms · {error}")
                } else {
                    let status = if explain {
                        tr("解释完成")
                    } else {
                        "执行完成"
                    };
                    format!("{status} · {elapsed} ms")
                };
                if let Some(error) = cancellation_error {
                    pane.error = true;
                    pane.message.push_str(&format!(" · 取消请求失败：{error}"));
                }
                let data = if let Some(report) = &mut pane.query_report {
                    report.finished = Some(chrono::Local::now());
                    report.preview_rows = None;
                    if report.page == QueryReportPage::Preview {
                        report.page = QueryReportPage::Messages;
                    }
                    if explain && !pane.execution.cancelled {
                        report.plan =
                            ExplainPlan::from_execution(kind, &pane.execution, window, cx);
                    }
                    let result = if explain {
                        report.plan.is_some().then_some(0)
                    } else if pane.execution.error.is_none() && !pane.execution.cancelled {
                        pane.execution.results.len().checked_sub(1)
                    } else {
                        None
                    };
                    if report.page == QueryReportPage::Messages && result.is_some() {
                        pane.selected_result = result;
                        report.page = QueryReportPage::Results;
                    }
                    if explain {
                        report.plan.as_ref().map(|plan| plan.grid.clone())
                    } else {
                        pane.selected_result
                            .map(|index| pane.execution.results[index].clone())
                    }
                } else {
                    None
                }
                .unwrap_or_default();
                pane.grid.update(cx, |grid, cx| {
                    let delegate = grid.delegate_mut();
                    delegate.query_plan = explain;
                    delegate.data = data;
                    grid.refresh(cx);
                    if explain && grid.delegate().data.row_count > 0 {
                        grid.horizontal_scroll_handle
                            .set_offset(point(px(0.), px(0.)));
                        grid.scroll_to_row(0, cx);
                    }
                });
                let refresh = (refresh_after_run
                    && !pane.execution.cancelled
                    && pane.execution.error.is_none())
                .then(|| pane.refresh_catalog_after_run.clone())
                .flatten();
                if query.is_none()
                    && !pane.connected
                    && connection.browse.page == browser::DatabasePage::Query(None)
                {
                    connection.browse.page = browser::DatabasePage::Objects;
                }
                if let Some(folder) = refresh {
                    this.load_database_catalog(id.clone(), Some(folder), window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        if query.is_none() {
            self.persist(cx);
        }
        cx.notify();
    }
    fn cancel_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        let browser::DatabasePage::Query(query) = connection.browse.page else {
            return;
        };
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        let Some(pane) = connection.pane_mut(query) else {
            return;
        };
        if !pane.busy || !pane.connected || pane.cancel_pending {
            return;
        }
        let Some(session) = &pane.session else {
            return;
        };
        let response = match session.cancel() {
            Ok(response) => response,
            Err(error) => {
                pane.message = format!("{error:#}");
                pane.error = true;
                cx.notify();
                return;
            }
        };
        pane.cancel_pending = true;
        if let Some(report) = &mut pane.query_report {
            report.preview_rows = None;
            if report.page == QueryReportPage::Preview {
                report.page = QueryReportPage::Messages;
            }
        }
        pane.message = "正在请求取消查询…".into();
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("查询取消线程意外退出")
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) {
                    let Some(pane) = connection.pane_mut(query) else {
                        return;
                    };
                    pane.cancel_pending = false;
                    if let Err(error) = result {
                        pane.error = true;
                        pane.message = format!("取消失败：{error:#}");
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn confirm_disconnect_database(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &self.database.connections[index];
        if !connection
            .query_tabs
            .keys()
            .any(|&query| connection.query_is_dirty(query, cx))
        {
            self.disconnect_database(id, cx);
            return;
        }
        let answer = dialogs::confirm(
            "关闭连接",
            "此连接有未保存的查询修改。关闭后会丢弃这些修改。",
            Some("继续编辑"),
            "丢弃并关闭",
            w,
            cx,
        );
        let id = id.to_owned();
        cx.spawn_in(w, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update(cx, |this, cx| this.disconnect_database(&id, cx));
            }
        })
        .detach();
    }
    fn disconnect_database(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if !connection.can_manage(cx) || !connection.main.connected {
            return;
        }
        connection.main.session = None;
        connection.main.connected = false;
        connection.main.tab_order = None;
        connection.generation += 1;
        connection.description.clear();
        connection.main.message = "已断开连接".into();
        connection.main.error = false;
        connection.query_tabs.clear();
        connection.drafts = connection.saved_queries.clone();
        connection.browse = browser::ConnectionBrowser::default();
        cx.notify();
    }
    fn confirm_remove_database(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::component::WindowExt;

        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &self.database.connections[index];
        if window.has_active_dialog(cx) || !connection.can_manage(cx) {
            return;
        }
        let answer = dialogs::confirm(
            format!("{} · {}", tr("删除连接"), connection.profile.name),
            tr(
                "将关闭此连接，并移除本地连接配置、密码、已保存的查询和草稿。服务器数据和本地数据库文件会保留。",
            ),
            Some("取消"),
            "删除连接",
            window,
            cx,
        );
        let id = id.to_owned();
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ =
                    view.update_in(cx, |this, window, cx| this.remove_database(&id, window, cx));
            }
        })
        .detach();
    }
    fn remove_database(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        if !self.database.connections[index].can_manage(cx) {
            return;
        }
        self.database.connections.remove(index);
        if self.database.active.as_deref() == Some(id) {
            self.database.active = self
                .database
                .connections
                .first()
                .map(|connection| connection.profile.id.clone());
        }
        self.database.focus(window, cx);
        self.persist(cx);
        cx.notify();
    }
    pub(super) fn database_explorer(&self, cx: &mut Context<Self>) -> AnyElement {
        self.database_tree(cx)
    }
    pub(super) fn database_center(&self, cx: &mut Context<Self>) -> AnyElement {
        match self
            .database
            .index()
            .map(|index| self.database.connections[index].browse.page)
        {
            Some(browser::DatabasePage::Query(query)) => self.database_query_center(query, cx),
            Some(browser::DatabasePage::Table(_)) => self.database_table_center(cx),
            Some(browser::DatabasePage::NewTable(key)) => self.new_table_center(key, cx),
            Some(browser::DatabasePage::NewCollection(key)) => self.new_collection_center(key, cx),
            Some(browser::DatabasePage::CatalogEditor(key)) => self.catalog_editor_center(key, cx),
            _ => self.database_objects_center(cx),
        }
    }
    pub(super) fn database_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let form = self.database.form.as_ref().expect("connection form open");
        let testing = form.testing();
        let reconnect = form
            .editing
            .as_deref()
            .and_then(|id| self.database.connection_index(id))
            .is_some_and(|i| self.database.connections[i].main.connected);
        let connection_type = form.connection_type;
        let kind = connection_type.driver();
        let redis_mode = form.redis_mode(cx);
        let (with_user, with_password) = form.credential_fields(kind, cx);
        let type_choices = ConnectionType::ALL.map(|choice| {
            let selected = choice == connection_type;
            Button::new(("database-form-driver", choice as usize))
                .ghost()
                .selected(selected)
                .toggled(selected)
                .disabled(testing)
                .accessibility_label(choice.name())
                .w_full()
                .h(px(34.))
                .px_2()
                .rounded_md()
                .text_size(ui_px(13.))
                .when(selected, |button| {
                    button
                        .bg(palette.tint)
                        .border_1()
                        .border_color(palette.accent.opacity(0.42))
                        .text_color(palette.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(database_product_icon(choice, 26.))
                        .child(div().min_w_0().text_ellipsis().child(choice.name())),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_database_form_type(choice, window, cx);
                }))
        });
        let caption = |label| {
            div()
                .text_size(ui_px(12.))
                .text_color(palette.muted)
                .child(tr(label))
        };
        let input_field = |label, id: &'static str, input: Input| {
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(caption(label))
                .child(div().id(id).test_support().child(input.disabled(testing)))
        };
        let field =
            |label, id, state: &Entity<InputState>| input_field(label, id, Input::new(state));
        let select = |label, id: &'static str, state: &Entity<ChoiceState>| {
            div()
                .id(id)
                .test_support()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(caption(label))
                .child(Select::new(state).disabled(testing))
        };
        let driver_rail = div()
            .id("database-form-driver-list")
            .test_support()
            .aria_label(tr("数据库类型"))
            .w(ui_px(220.))
            .flex_none()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(palette.border)
            .bg(palette.soft.opacity(0.54))
            .px_2()
            .py_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                caption("数据库类型")
                    .px_2()
                    .pb_1()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .children(type_choices);
        let body = div()
            .id("database-form-body")
            .test_support()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&form.body_scroll)
            .px(px(20.))
            .py(px(18.))
            .flex()
            .flex_col()
            .gap_3()
            .child(database_connection_diagram(
                palette,
                form.test_status,
                cx.global::<Theme>(),
            ))
            .child(field("连接名称", "database-form-name", &form.name));
        let body = if kind == DriverKind::Sqlite {
            body.child(field(
                "数据库文件",
                "database-form-sqlite-path",
                &form.sqlite_path,
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        dialogs::button("database-form-sqlite-browse")
                            .label(tr("浏览…"))
                            .disabled(testing)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_sqlite_file(false, window, cx);
                            })),
                    )
                    .child(
                        dialogs::button("database-form-sqlite-create")
                            .label(tr("新建文件…"))
                            .disabled(testing)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_sqlite_file(true, window, cx);
                            })),
                    ),
            )
            .child(caption("连接名称留空时使用文件名。"))
        } else {
            let host_label = match (kind, redis_mode) {
                (DriverKind::Redis, "集群") => "集群种子节点",
                (DriverKind::Redis, "哨兵") => "哨兵节点",
                _ => "主机",
            };
            body.when(kind == DriverKind::Redis, |body| {
                body.child(select(
                    "连接模式",
                    "database-form-redis-mode",
                    &form.redis_mode,
                ))
            })
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(field(host_label, "database-form-host", &form.host).flex_1())
                    .child(field("端口", "database-form-port", &form.port).w(px(100.))),
            )
            .when(kind == DriverKind::Redis && redis_mode != "单机", |body| {
                body.child(field(
                    "其他节点（可选）",
                    "database-form-redis-nodes",
                    &form.redis_nodes,
                ))
            })
            .when(kind == DriverKind::Redis && redis_mode == "哨兵", |body| {
                body.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            field(
                                "主服务名",
                                "database-form-sentinel-service",
                                &form.sentinel_service,
                            )
                            .flex_1(),
                        )
                        .child(
                            select(
                                "哨兵认证",
                                "database-form-sentinel-auth",
                                &form.sentinel_auth,
                            )
                            .flex_1(),
                        ),
                )
            })
            .when(
                matches!(
                    kind,
                    DriverKind::Postgres
                        | DriverKind::Dameng
                        | DriverKind::SqlServer
                        | DriverKind::Oracle
                ),
                |body| {
                    body.child(field(
                        match kind {
                            DriverKind::Oracle => "服务名（Service Name）",
                            DriverKind::Dameng => "初始模式（可选）",
                            _ => "初始数据库（可选）",
                        },
                        "database-form-database",
                        &form.database,
                    ))
                },
            )
            .when(
                matches!(kind, DriverKind::Mongodb | DriverKind::Redis),
                |body| {
                    let auth = if kind == DriverKind::Mongodb {
                        &form.mongo_auth
                    } else {
                        &form.redis_auth
                    };
                    body.child(select("验证", "database-form-auth-mode", auth))
                },
            )
            .when(with_password, |body| {
                let password = Input::new(&form.password)
                    .content_type(InputContentType::Password)
                    .when(form.password.read(cx).text().len() > 0, Input::mask_toggle);
                body.child(
                    div()
                        .flex()
                        .gap_3()
                        .when(with_user, |row| {
                            row.child(field("用户名", "database-form-user", &form.user).flex_1())
                        })
                        .child(input_field("密码", "database-form-password", password).flex_1()),
                )
            })
            .when(kind == DriverKind::Mongodb && with_user, |body| {
                body.child(field(
                    "认证数据库",
                    "database-form-auth-database",
                    &form.auth_database,
                ))
            })
            .child(
                div()
                    .id("database-form-tls")
                    .self_start()
                    .test_support()
                    .child(
                        Checkbox::new("database-form-tls-toggle")
                            .label(tr(if kind == DriverKind::SqlServer {
                                "要求全程 TLS 加密"
                            } else {
                                "启用 TLS（验证证书）"
                            }))
                            .checked(form.tls)
                            .disabled(testing)
                            .on_change(cx.listener(|this, checked, _, cx| {
                                if let Some(form) = &mut this.database.form {
                                    form.tls = *checked;
                                    if !checked {
                                        form.trust_server_certificate = false;
                                    }
                                    form.parameters_changed();
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .when(kind == DriverKind::SqlServer, |body| {
                body.child(
                    div()
                        .id("database-form-trust-server-certificate")
                        .test_support()
                        .self_start()
                        .child(
                            Checkbox::new("database-form-trust-toggle")
                                .label(tr("信任服务器证书（跳过验证）"))
                                .checked(form.trust_server_certificate)
                                .disabled(!form.tls || testing)
                                .on_change(cx.listener(|this, checked, _, cx| {
                                    if let Some(form) = &mut this.database.form {
                                        form.trust_server_certificate = *checked;
                                        form.parameters_changed();
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            })
        };
        let title = tr(if form.editing.is_some() {
            "编辑数据库连接"
        } else {
            "新建数据库连接"
        });
        let theme = cx.global::<Theme>();
        let (status_icon, status_color) = if form.feedback.is_error() {
            (assets::IconName::CircleAlert, theme.danger)
        } else if testing {
            (assets::IconName::Info, palette.accent)
        } else {
            (assets::IconName::Check, theme.success)
        };
        let message = form.feedback.message();
        let feedback = (!message.is_empty()).then(|| {
            div()
                .id("database-form-message")
                .test_support()
                .absolute()
                .left_3()
                .right_3()
                .bottom_3()
                .occlude()
                .flex()
                .items_start()
                .gap_2()
                .pl_3()
                .pr(px(40.))
                .py_2()
                .min_h(px(36.))
                .rounded_md()
                .bg(theme.background.blend(status_color.opacity(0.12)))
                .border_1()
                .border_color(status_color.opacity(0.35))
                .shadow_sm()
                .child(
                    Icon::new(status_icon)
                        .size(px(15.))
                        .text_color(status_color),
                )
                .child(
                    div()
                        .id("database-form-message-text")
                        .flex_1()
                        .min_w_0()
                        .max_h(px(96.))
                        .overflow_y_scroll()
                        .child(Label::new(message.to_owned()).text_size(ui_px(12.))),
                )
                .child(
                    Button::new("database-form-message-close")
                        .small()
                        .ghost()
                        .absolute()
                        .top_1()
                        .right_1()
                        .size(px(28.))
                        .icon(Icon::new(assets::IconName::X))
                        .accessibility_label(tr("关闭提示"))
                        .tooltip(tr("关闭提示"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(form) = &mut this.database.form {
                                form.feedback = ConnectionFeedback::Hidden;
                                cx.notify();
                            }
                        })),
                )
        });
        let save_style = ButtonCustomVariant::new(cx)
            .color(palette.accent)
            .foreground(if self.workspace.dark {
                palette.background
            } else {
                palette.panel
            })
            .hover(palette.accent.opacity(0.96))
            .active(palette.accent.opacity(0.9));
        dialogs::overlay(cx)
            .child(
                dialogs::surface(cx)
                    .id("database-connection-form")
                    .test_support()
                    .w(px(dialogs::EDITOR))
                    .h(px(610.))
                    .child(
                        dialogs::header_row(cx)
                            .child(
                                div()
                                    .size(px(32.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_md()
                                    .bg(palette.tint)
                                    .text_color(palette.accent)
                                    .child(Icon::new(assets::IconName::Database).size(px(16.))),
                            )
                            .child(
                                div()
                                    .id("workbench-dialog-title")
                                    .test_support()
                                    .aria_label(title)
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(ui_px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                dialogs::style_close(Button::new("database-form-close"))
                                    .icon(action_icon(assets::IconName::X, true))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.database.close_form();
                                        this.focus_current(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div().flex().min_h_0().flex_1().child(driver_rail).child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(body)
                                .children(feedback),
                        ),
                    )
                    .child(
                        dialogs::footer(cx)
                            .child(
                                dialogs::button("database-test")
                                    .label(tr(if testing {
                                        "测试连接中…"
                                    } else {
                                        "测试连接"
                                    }))
                                    .disabled(testing)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.test_database_form(window, cx)
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                dialogs::button("database-form-cancel")
                                    .ghost()
                                    .label(tr("取消"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.database.close_form();
                                        this.focus_current(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                dialogs::button("database-form-save")
                                    .label(tr(if reconnect {
                                        "保存并重新连接"
                                    } else {
                                        "保存"
                                    }))
                                    .custom(save_style)
                                    .when(!testing, |button| button.bg(palette.accent))
                                    .disabled(testing)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_database_form(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
