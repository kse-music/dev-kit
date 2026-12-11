mod new_table;
pub(super) use new_table::NewTableDesign;
#[cfg(test)]
mod tests;

use super::*;
use devkit::database::catalog::{
    TableChange,
    design::{
        DesignCatalog, DesignEdit, DesignItem, FIELD_TYPES, FieldDesign, ItemGroup,
        SQLITE_FIELD_TYPES, SQLITE_STRICT_FIELD_TYPES, TableDefinition, TableOptions,
    },
};
use gpui_kit::base::InteractiveElementExt;
use gpui_kit::component::{
    checkbox::Checkbox,
    resizable::{HandleEdge, resize_handle},
    scroll::ScrollableElement,
};

mod object_editor;
use object_editor::{ItemCell, OptionCell};
mod picker;
use picker::PickKind;

const PARTS: [&str; 9] = [
    "字段",
    "索引",
    "外键",
    "检查",
    "触发器",
    "选项",
    "注释",
    "SQL 预览",
    "唯一键",
];
const FIELD_HEADERS: [(&str, f32); 9] = [
    ("名称", 245.),
    ("类型", 144.),
    ("长度", 64.),
    ("小数点", 60.),
    ("不是 null", 70.),
    ("虚拟", 55.),
    ("键", 58.),
    ("注释", 290.),
    ("排序规则", 110.),
];
const MIN_DESIGN_COLUMN_WIDTH: f32 = 48.;

struct DesignColumnDrag {
    connection: String,
    part: usize,
    column: usize,
    width: f32,
}

pub(super) fn designer_toolbar(p: Palette) -> impl ParentElement + IntoElement {
    div()
        .id("designer-toolbar")
        .test_support()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .px_1()
        .bg(p.soft)
        .border_b_1()
        .border_color(p.border)
}

pub(super) fn designer_tabs(p: Palette) -> impl ParentElement + IntoElement {
    div()
        .id("designer-tabs")
        .test_support()
        .flex()
        .flex_none()
        .overflow_x_scroll()
        .bg(p.background)
        .border_b_1()
        .border_color(p.border)
}

pub(super) fn designer_tab(
    p: Palette,
    index: usize,
    title: &'static str,
    active: bool,
) -> impl StatefulInteractiveElement + IntoElement {
    div()
        .id(("database-structure-part", index))
        .test_support()
        .flex_none()
        .cursor_pointer()
        .px_2()
        .py_1()
        .text_size(ui_px(12.))
        .border_r_1()
        .border_color(p.border)
        .when(active, |tab| tab.bg(p.panel).text_color(p.accent))
        .child(title)
}

pub(super) fn designer_header(
    p: Palette,
    column: usize,
    label: &'static str,
    width: f32,
    selected: bool,
) -> impl IntoElement + ParentElement + Styled {
    div()
        .id(("design-heading", column))
        .aria_label(label)
        .test_support()
        .w(px(width))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .px_1()
        .border_r_1()
        .border_color(p.border)
        .when(selected, |d| d.bg(p.tint))
        .child(
            div()
                .id(("design-heading-text", column))
                .test_support()
                .min_w_0()
                .text_ellipsis()
                .line_height(px(18.))
                .child(label),
        )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CellKind {
    Name,
    Type,
    Length,
    Scale,
    Comment,
    DefaultValue,
    SqliteCollation,
    Expression,
    TableComment,
    Object(ItemGroup, ItemCell),
    Option(OptionCell),
}
impl CellKind {
    fn value(self, def: &TableDefinition, i: usize) -> &str {
        if self == Self::TableComment {
            return &def.comment;
        }
        if let Self::Object(group, attr) = self {
            return def
                .objects
                .items(group)
                .get(i)
                .map_or("", |item| attr.value(item));
        }
        if let Self::Option(key) = self {
            return key.value(&def.objects.options);
        }
        let f = &def.fields[i];
        match self {
            Self::Name => &f.name,
            Self::Type => &f.data_type,
            Self::Length => &f.length,
            Self::Scale => &f.scale,
            Self::Comment => &f.comment,
            Self::DefaultValue => &f.sqlite_default,
            Self::SqliteCollation => &f.sqlite_collation,
            Self::Expression => f.generated.as_deref().unwrap_or(""),
            Self::TableComment | Self::Option(_) | Self::Object(..) => unreachable!(),
        }
    }
    fn set(self, def: &mut TableDefinition, i: usize, value: String) {
        if self == Self::TableComment {
            def.comment = value;
            return;
        }
        if let Self::Object(group, attr) = self {
            let rows = def.objects.items_mut(group);
            if i == rows.len() && !value.is_empty() {
                rows.push(DesignItem::new(group));
            }
            if let Some(item) = rows.get_mut(i) {
                attr.set(item, value);
            }
            return;
        }
        if let Self::Option(key) = self {
            *key.value_mut(&mut def.objects.options) = value;
            return;
        }
        let Some(f) = def.fields.get_mut(i) else {
            return;
        };
        match self {
            Self::Name => f.name = value,
            Self::Type => {
                f.data_type = value;
                let (len, scale) = match f.data_type.as_str() {
                    "char" => ("1", ""),
                    "varchar" => ("255", ""),
                    "decimal" | "numeric" => ("18", "2"),
                    _ => ("", ""),
                };
                f.length = len.into();
                f.scale = scale.into();
            }
            Self::Length => f.length = value,
            Self::Scale => f.scale = value,
            Self::Comment => f.comment = value,
            Self::DefaultValue => f.sqlite_default = value.trim().to_owned(),
            Self::SqliteCollation => f.sqlite_collation = value,
            Self::Expression => f.generated = Some(value),
            Self::TableComment | Self::Option(_) | Self::Object(..) => unreachable!(),
        }
    }
}
enum Control {
    Text(Entity<InputState>),
    Choice(Entity<ChoiceState>),
    Sql(Entity<EditorState>),
}
struct InlineCell {
    row: usize,
    kind: CellKind,
    control: Control,
    _subscription: Subscription,
}

pub(super) struct TableDesigner {
    driver: DriverKind,
    catalog: Option<DesignCatalog>,
    draft: TableDefinition,
    selected: Option<usize>,
    pub(super) part: usize,
    item_selection: [Option<usize>; ItemGroup::ALL.len()],
    field_scroll: ScrollHandle,
    cell: Option<InlineCell>,
    picker_id: Option<EntityId>,
}
impl TableDesigner {
    pub(super) fn select_sqlite_object(&mut self, group: ItemGroup, name: Option<&str>) {
        self.part = match group {
            ItemGroup::Index => 1,
            ItemGroup::Trigger => 4,
            _ => unreachable!(),
        };
        self.cell = None;
        let rows = self.draft.objects.items_mut(group);
        self.item_selection[group as usize] = if let Some(name) = name {
            rows.iter()
                .position(|row| row.name == name || row.original.as_deref() == Some(name))
        } else {
            rows.push(DesignItem::new(group));
            Some(rows.len() - 1)
        };
    }

    pub(super) fn saved_table(&self) -> bool {
        self.catalog.is_some()
    }
    fn sqlite_existing(&self) -> bool {
        self.driver == DriverKind::Sqlite && self.saved_table()
    }
    fn removable_field(&self) -> bool {
        self.selected
            .and_then(|i| self.draft.fields.get(i))
            .is_some_and(|field| {
                !self.sqlite_existing()
                    || field.source.is_none_or(|source| {
                        self.catalog.as_ref().unwrap().snapshot.definition.fields[source]
                            .key
                            .is_none()
                    })
            })
    }
    pub(super) fn recover(&mut self, partial: &devkit::database::catalog::design::PartialDesign) {
        let part = self.part;
        *self = Self::new(Some(partial.catalog.clone()), self.driver);
        self.part = part;
        self.draft = partial.draft.clone();
        self.item_selection =
            ItemGroup::ALL.map(|g| (!self.draft.objects.items(g).is_empty()).then_some(0));
    }
    fn remove_key(&mut self, row: usize) {
        if let Some(old) = self.draft.fields[row].key.take() {
            for n in self.draft.fields.iter_mut().filter_map(|f| f.key.as_mut()) {
                if *n > old {
                    *n -= 1;
                }
            }
        }
    }
    pub(super) fn new(catalog: Option<DesignCatalog>, driver: DriverKind) -> Self {
        let draft = catalog
            .as_ref()
            .map(|c| c.snapshot.definition.clone())
            .unwrap_or_else(|| TableDefinition {
                fields: vec![FieldDesign::for_driver(driver)],
                ..Default::default()
            });
        Self {
            driver,
            item_selection: ItemGroup::ALL
                .map(|g| (!draft.objects.items(g).is_empty()).then_some(0)),
            selected: (!draft.fields.is_empty()).then_some(0),
            draft,
            catalog,
            part: 0,
            field_scroll: ScrollHandle::new(),
            cell: None,
            picker_id: None,
        }
    }
    pub(super) fn dirty(&self) -> bool {
        match &self.catalog {
            Some(c) => self.draft != c.snapshot.definition,
            None => {
                self.draft.objects != Default::default()
                    || !self.draft.comment.is_empty()
                    || self.draft.fields.as_slice() != [FieldDesign::for_driver(self.driver)]
            }
        }
    }
    fn change(&self) -> DesignEdit {
        DesignEdit {
            before: self.catalog.as_ref().map(|c| c.snapshot.clone()),
            after: self.draft.clone(),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum EditAction {
    Save,
    Add,
    Insert,
    Remove,
    Key,
    Up,
    Down,
}

impl Workbench {
    fn design_column_width(&self, part: usize, column: usize, default: f32) -> f32 {
        let browse = &self.database.connections[self.database.index().unwrap()].browse;
        browse
            .design_column_widths
            .get(&(part, column))
            .copied()
            .unwrap_or(default)
    }

    fn resizable_design_header(
        &self,
        part: usize,
        column: usize,
        label: &'static str,
        width: f32,
        selected: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let connection = &self.database.connections[self.database.index().unwrap()];
        designer_header(
            Palette::new(self.workspace.dark),
            column,
            label,
            width,
            selected,
        )
        .relative()
        .border_r_0()
        .child(
            resize_handle(("design-column-resize", column), Axis::Horizontal)
                .inside(HandleEdge::Trailing)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, _| {
                        if let Some(index) = this.database.index() {
                            this.database.connections[index]
                                .browse
                                .design_column_resize_origin = Some(event.position.x);
                        }
                    }),
                )
                .on_drag(
                    DesignColumnDrag {
                        connection: connection.profile.id.clone(),
                        part,
                        column,
                        width,
                    },
                    |_, _, _, cx| cx.new(|_| Empty),
                ),
        )
    }

    fn resize_design_column(
        &mut self,
        part: usize,
        event: &DragMoveEvent<DesignColumnDrag>,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let drag = event.drag(cx);
        let connection = &mut self.database.connections[index];
        if drag.part != part || drag.connection != connection.profile.id {
            return;
        }
        let browse = &mut connection.browse;
        let Some(origin) = browse.design_column_resize_origin else {
            return;
        };
        let width = (drag.width + (event.event.position.x - origin).as_f32())
            .round()
            .max(MIN_DESIGN_COLUMN_WIDTH);
        let key = (part, drag.column);
        if browse
            .design_column_widths
            .get(&key)
            .copied()
            .unwrap_or(drag.width)
            != width
        {
            browse.design_column_widths.insert(key, width);
            cx.notify();
        }
    }

    fn active_sheet(&mut self) -> Option<&mut TableDesigner> {
        let i = self.database.index()?;
        let b = &mut self.database.connections[i].browse;
        match b.page {
            DatabasePage::NewTable(k) => b
                .designs
                .get_mut(&k)
                .filter(|d| !d.saving)
                .map(|d| &mut d.sheet),
            DatabasePage::Table(i) => b
                .tables
                .get_mut(i)
                .filter(|p| !p.busy && p.mode == TableMode::Structure)?
                .designer
                .as_mut(),
            _ => None,
        }
    }
    fn edit_design_cell(
        &mut self,
        row: usize,
        kind: CellKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let driver = self.database.connections[index].profile.config.kind();
        if let Some(pick) = PickKind::from_cell(kind) {
            self.open_design_picker(index, row, kind, pick, window, cx);
            return;
        }
        let Some(s) = self.active_sheet() else { return };
        match kind {
            CellKind::Object(group, _) => s.item_selection[group as usize] = Some(row),
            CellKind::Option(_) | CellKind::TableComment => {}
            _ => s.selected = Some(row),
        }
        let value = kind.value(&s.draft, row).to_owned();
        let choices = if driver == DriverKind::Sqlite
            && kind == CellKind::Type
            && s.draft.objects.options.sqlite_strict
        {
            Some(SQLITE_STRICT_FIELD_TYPES)
        } else {
            object_editor::choices(kind, driver)
        };
        let (control, sub) = if kind == CellKind::Object(ItemGroup::Trigger, ItemCell::Definition) {
            let state = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("sql")
                    .default_value(value)
            });
            let sub = cx.subscribe(&state, move |this, state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(s) = this.active_sheet()
                    && s.cell.as_ref().is_some_and(
                        |c| matches!(&c.control,Control::Sql(active) if *active==state),
                    )
                {
                    kind.set(&mut s.draft, row, state.read(cx).value().to_string());
                    cx.notify();
                }
            });
            state.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
            (Control::Sql(state), sub)
        } else if let Some(choices) = choices {
            let mut types: Vec<SharedString> = choices.iter().copied().map(Into::into).collect();
            if kind == CellKind::Type {
                let extra: &[&str] = match driver {
                    DriverKind::Mysql => &["datetime", "tinyint", "double", "blob"],
                    DriverKind::Postgres => &["uuid", "jsonb", "bytea"],
                    DriverKind::Dameng => &[
                        "varchar2",
                        "number",
                        "clob",
                        "blob",
                        "varbinary",
                        "datetime",
                        "bit",
                    ],
                    _ => &[],
                };
                types.extend(extra.iter().copied().map(SharedString::from));
            }
            let sqlite_type = driver == DriverKind::Sqlite && kind == CellKind::Type;
            let pos = types
                .iter()
                .position(|v| {
                    if sqlite_type {
                        v.eq_ignore_ascii_case(&value)
                    } else {
                        v.as_ref() == value
                    }
                })
                .unwrap_or_else(|| {
                    types.push(value.clone().into());
                    types.len() - 1
                });
            let state = cx.new(|cx| SelectState::new(types, Some(IndexPath::new(pos)), window, cx));
            let sub = cx.subscribe(
                &state,
                move |this, state, event: &SelectEvent<Vec<SharedString>>, cx| {
                    if let SelectEvent::Confirm(Some(v)) = event
                        && let Some(s) = this.active_sheet()
                        && s.cell.as_ref().is_some_and(
                            |c| matches!(&c.control,Control::Choice(active) if *active==state),
                        )
                    {
                        let current = kind.value(&s.draft, row);
                        if current != v.as_ref()
                            && !(sqlite_type && current.eq_ignore_ascii_case(v))
                        {
                            kind.set(&mut s.draft, row, v.to_string());
                            if sqlite_type {
                                let field = &mut s.draft.fields[row];
                                field.length.clear();
                                field.scale.clear();
                            }
                        }
                        s.cell = None;
                        cx.notify();
                    }
                },
            );
            (Control::Choice(state), sub)
        } else {
            let input = cx.new(|cx| {
                let state = InputState::new(window, cx).default_value(value);
                if kind == CellKind::DefaultValue {
                    state.placeholder(tr("如 0、'待处理' 或 CURRENT_TIMESTAMP"))
                } else {
                    state
                }
            });
            let sub =
                cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                    let Some(s) = this.active_sheet() else { return };
                    if !s.cell.as_ref().is_some_and(
                        |c| matches!(&c.control,Control::Text(active) if *active==input),
                    ) {
                        return;
                    }
                    match event {
                        InputEvent::Change => {
                            kind.set(&mut s.draft, row, input.read(cx).value().to_string());
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => {
                            s.cell = None;
                            cx.notify();
                        }
                        _ => {}
                    }
                });
            input.update(cx, |v, cx| {
                v.focus(window, cx);
                v.select_all(window, cx);
            });
            (Control::Text(input), sub)
        };
        s.cell = Some(InlineCell {
            row,
            kind,
            control,
            _subscription: sub,
        });
        cx.notify();
    }
    fn design_action(&mut self, action: EditAction, window: &mut Window, cx: &mut Context<Self>) {
        if action == EditAction::Save {
            self.save_design_page(false, window, cx);
            return;
        }
        let Some(s) = self.active_sheet() else { return };
        s.cell = None;
        let i = s.selected.unwrap_or(0);
        match action {
            EditAction::Add | EditAction::Insert => {
                let at = if action == EditAction::Add {
                    s.draft.fields.len()
                } else {
                    i
                };
                s.draft.fields.insert(at, FieldDesign::for_driver(s.driver));
                self.edit_design_cell(at, CellKind::Name, window, cx);
            }
            EditAction::Remove => {
                if s.removable_field() {
                    s.remove_key(i);
                    s.draft.fields.remove(i);
                    s.selected =
                        (!s.draft.fields.is_empty()).then(|| i.min(s.draft.fields.len() - 1));
                }
            }
            EditAction::Key => {
                let next = s
                    .draft
                    .fields
                    .iter()
                    .filter_map(|f| f.key)
                    .max()
                    .unwrap_or(0)
                    + 1;
                if let Some(f) = s.draft.fields.get_mut(i)
                    && (s.driver != DriverKind::Sqlite || f.generated.is_none())
                {
                    if f.key.is_some() {
                        s.remove_key(i);
                    } else {
                        f.key = Some(next);
                        f.not_null = true;
                    }
                }
            }
            EditAction::Up | EditAction::Down => {
                let dest = if action == EditAction::Up {
                    i.saturating_sub(1)
                } else {
                    i + 1
                };
                if dest < s.draft.fields.len() {
                    s.draft.fields.swap(i, dest);
                    s.selected = Some(dest);
                }
            }
            EditAction::Save => unreachable!(),
        }
        cx.notify();
    }
    pub(super) fn save_design_page(
        &mut self,
        close_after_save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.database.index() else {
            return;
        };
        let c = &self.database.connections[i];
        let (t, s, design) = match c.browse.page {
            DatabasePage::NewTable(k) => {
                let d = &c.browse.designs[&k];
                (d.table(cx), &d.sheet, Some(k))
            }
            DatabasePage::Table(i) => {
                let p = &c.browse.tables[i];
                if c.profile.config.kind() == DriverKind::Sqlite && !p.sqlite_design_writable {
                    return;
                }
                let Some(s) = &p.designer else { return };
                (p.object.clone(), s, None)
            }
            _ => return,
        };
        let edit = s.change();
        let kind = c.profile.config.kind();
        let checked = if t.name.trim().is_empty() {
            Err(anyhow::anyhow!("请输入表名"))
        } else {
            edit.sql(&t, kind)
        };
        if let Err(error) = checked {
            let error = Some(format!("{error:#}"));
            let b = &mut self.database.connections[i].browse;
            match b.page {
                DatabasePage::NewTable(k) => b.designs.get_mut(&k).unwrap().error = error,
                DatabasePage::Table(i) => b.tables[i].error = error,
                _ => {}
            }
            cx.notify();
            return;
        }
        let target = TableTarget::new(c, &t);
        let dropped = edit.removed().join("、");
        let change = TableChange::Design(Box::new(edit));
        if !dropped.is_empty() {
            if self.database.table_change_prompt {
                return;
            }
            let detail = format!(
                "{} · {}\n将永久删除字段及其中的数据：{dropped}",
                c.profile.name,
                t.label()
            );
            let answer = dialogs::confirm(
                "保存表设计并删除字段？",
                detail,
                Some("取消"),
                "保存并删除字段",
                window,
                cx,
            );
            self.database.table_change_prompt = true;
            cx.spawn_in(window, async move |v, cx| {
                let yes = answer.await.unwrap_or(false);
                let _ = v.update_in(cx, |this, w, cx| {
                    this.database.table_change_prompt = false;
                    if yes {
                        this.run_table_change(target, change, design, close_after_save, w, cx)
                    }
                });
            })
            .detach();
        } else {
            self.run_table_change(target, change, design, close_after_save, window, cx);
        }
    }

    fn field_input(
        &self,
        s: &TableDesigner,
        row: usize,
        kind: CellKind,
        id: impl Into<ElementId>,
        width: f32,
        busy: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let active = s.cell.as_ref().filter(|c| c.row == row && c.kind == kind);
        let highlight = match kind {
            CellKind::Object(group, attr) => {
                s.item_group() == Some(group)
                    && s.item_selection[group as usize].unwrap_or(0) == row
                    && (active.is_some() || (s.cell.is_none() && attr == ItemCell::Name))
            }
            _ => {
                s.part == 0
                    && s.selected == Some(row)
                    && (active.is_some() || (s.cell.is_none() && kind == CellKind::Name))
            }
        };
        let cell = div()
            .id(id)
            .test_support()
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .border_r_1()
            .border_color(p.border)
            .when(highlight && active.is_some(), |el| el.bg(p.tint))
            .when(highlight && active.is_none(), |el| {
                el.bg(rgb(0x096ac7)).text_color(rgb(0xffffff))
            });
        if let Some(c) = active {
            return match &c.control {
                Control::Sql(v) => cell
                    .child(Editor::new(v).size_full().readonly(busy))
                    .into_any_element(),
                Control::Text(v) => cell
                    .child(
                        Input::new(v)
                            .small()
                            .appearance(false)
                            .h_full()
                            .disabled(busy),
                    )
                    .into_any_element(),
                Control::Choice(v) => cell
                    .child(Select::new(v).small().appearance(false).disabled(busy))
                    .into_any_element(),
            };
        }
        let sql_body = kind == CellKind::Object(ItemGroup::Trigger, ItemCell::Definition);
        let has_picker = PickKind::from_cell(kind).is_some();
        cell.px_1()
            .when(has_picker, |d| d.gap_1().cursor_pointer())
            .when(sql_body, |d| d.items_start().py_1().font_family("Consolas"))
            .overflow_hidden()
            .child(
                div()
                    .when(!sql_body, |d| d.text_ellipsis())
                    .when(has_picker, |d| d.flex_1().min_w_0())
                    .text_size(ui_px(12.))
                    .child(kind.value(&s.draft, row).to_owned()),
            )
            .when(has_picker, |d| {
                d.child(action_icon(assets::IconName::ChevronDown, !busy).size(px(12.)))
            })
            .when(!busy, |el| {
                el.on_click(
                    cx.listener(move |this, _, w, cx| this.edit_design_cell(row, kind, w, cx)),
                )
            })
            .into_any_element()
    }
    fn design_grid(
        &self,
        s: &TableDesigner,
        kind: DriverKind,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let sqlite = kind == DriverKind::Sqlite;
        let part = s.part;
        let widths: [f32; FIELD_HEADERS.len()] = std::array::from_fn(|column| {
            self.design_column_width(part, column, FIELD_HEADERS[column].1)
        });
        let headers = FIELD_HEADERS
            .iter()
            .enumerate()
            .filter(|(i, _)| if sqlite { !matches!(i, 2 | 3) } else { *i != 8 });
        let width = headers.clone().map(|(j, _)| widths[j]).sum::<f32>() + 14.;
        let selected_column = match s.cell.as_ref().map(|cell| cell.kind) {
            Some(CellKind::Type) => 1,
            Some(CellKind::Length) => 2,
            Some(CellKind::Scale) => 3,
            Some(CellKind::Comment | CellKind::DefaultValue) => 7,
            Some(CellKind::SqliteCollation) => 8,
            _ => 0,
        };
        let header = div()
            .flex()
            .flex_none()
            .h(px(25.))
            .bg(p.background)
            .border_b_1()
            .border_color(p.border)
            .child(div().w(px(14.)).border_r_1().border_color(p.border))
            .children(headers.map(|(j, (label, _))| {
                let label = match j {
                    5 if kind != DriverKind::Mysql => "生成",
                    7 if sqlite => "默认值",
                    _ => label,
                };
                self.resizable_design_header(
                    part,
                    j,
                    label,
                    widths[j],
                    s.selected.is_some() && selected_column == j,
                    cx,
                )
            }));
        let rows = s.draft.fields.iter().enumerate().map(|(i, f)| {
            let selected = s.selected == Some(i);
            let checkbox = |j: usize, checked: bool, disabled: bool| {
                div()
                    .w(px(widths[j]))
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_r_1()
                    .border_color(p.border)
                    .child(
                        Checkbox::new((
                            if j == 4 {
                                "field-not-null"
                            } else {
                                "field-generated"
                            },
                            i,
                        ))
                        .small()
                        .checked(checked)
                        .disabled(disabled || busy)
                        .on_click(cx.listener(
                            move |this, value, _, cx| {
                                if let Some(s) = this.active_sheet() {
                                    s.selected = Some(i);
                                    s.cell = None;
                                    if j == 4 {
                                        s.draft.fields[i].not_null = *value
                                    } else {
                                        s.draft.fields[i].generated = value.then(String::new);
                                    }
                                    cx.notify();
                                }
                            },
                        )),
                    )
            };
            div()
                .id(("design-field-row", i))
                .test_support()
                .h(px(24.))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .id(("field-select", i))
                        .test_support()
                        .h_full()
                        .w(px(14.))
                        .border_r_1()
                        .border_color(p.border)
                        .when(selected, |d| d.bg(p.tint))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.active_sheet() {
                                s.selected = Some(i);
                                s.cell = None;
                                cx.notify();
                            }
                        })),
                )
                .child(self.field_input(
                    s,
                    i,
                    CellKind::Name,
                    ("new-column-name", i),
                    widths[0],
                    busy,
                    cx,
                ))
                .child(self.field_input(
                    s,
                    i,
                    CellKind::Type,
                    ("field-type", i),
                    widths[1],
                    busy,
                    cx,
                ))
                .when(!sqlite, |row| {
                    row.child(self.field_input(
                        s,
                        i,
                        CellKind::Length,
                        ("field-length", i),
                        widths[2],
                        busy,
                        cx,
                    ))
                    .child(self.field_input(
                        s,
                        i,
                        CellKind::Scale,
                        ("field-scale", i),
                        widths[3],
                        busy,
                        cx,
                    ))
                })
                .child(checkbox(
                    4,
                    f.not_null || (sqlite && f.key.is_some()),
                    f.key.is_some(),
                ))
                .child(checkbox(
                    5,
                    f.generated.is_some(),
                    f.source.is_some() || (sqlite && !f.sqlite_default.is_empty()),
                ))
                .child(
                    div()
                        .id(("new-column-primary", i))
                        .test_support()
                        .h_full()
                        .w(px(widths[6]))
                        .flex_none()
                        .flex()
                        .items_center()
                        .px_1()
                        .border_r_1()
                        .border_color(p.border)
                        .when_some(f.key, |el, key| {
                            el.child(
                                Icon::new(assets::IconName::KeyRound)
                                    .size(px(13.))
                                    .text_color(rgb(0xe8a623)),
                            )
                            .child(key.to_string())
                        })
                        .when(!busy && (!sqlite || f.generated.is_none()), |el| {
                            el.on_click(cx.listener(move |this, _, w, cx| {
                                if let Some(s) = this.active_sheet() {
                                    s.selected = Some(i);
                                }
                                this.design_action(EditAction::Key, w, cx)
                            }))
                        }),
                )
                .when(!sqlite, |row| {
                    row.child(self.field_input(
                        s,
                        i,
                        CellKind::Comment,
                        ("field-comment", i),
                        widths[7],
                        busy,
                        cx,
                    ))
                })
                .when(sqlite, |row| {
                    row.child(self.field_input(
                        s,
                        i,
                        CellKind::DefaultValue,
                        ("sqlite-field-default", i),
                        widths[7],
                        busy || f.generated.is_some(),
                        cx,
                    ))
                    .child(self.field_input(
                        s,
                        i,
                        CellKind::SqliteCollation,
                        ("sqlite-field-collation", i),
                        widths[8],
                        busy,
                        cx,
                    ))
                })
        });
        div()
            .id("designer-grid-scroll")
            .size_full()
            .overflow_x_scroll()
            .lock_scroll_axis()
            .track_scroll(&s.field_scroll)
            .on_drag_move(
                cx.listener(move |this, event, _, cx| this.resize_design_column(part, event, cx)),
            )
            .child(
                div()
                    .w(px(width))
                    .h_full()
                    .flex()
                    .flex_col()
                    .text_size(ui_px(12.))
                    .child(header)
                    .child(
                        div()
                            .id("designer-grid-rows")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .lock_scroll_axis()
                            .children(rows),
                    ),
            )
            .horizontal_scrollbar(&s.field_scroll)
            .into_any_element()
    }

    pub(super) fn table_designer_center(
        &self,
        page: DatabasePage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = &self.database.connections[self.database.index().unwrap()];
        let kind = c.profile.config.kind();
        let sqlite_table = match page {
            DatabasePage::Table(i) if kind == DriverKind::Sqlite => Some(&c.browse.tables[i]),
            _ => None,
        };
        let p = Palette::new(self.workspace.dark);
        let root = div()
            .id(("module-workspace", Module::Database as usize))
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .child(self.database_pages(cx));
        let (s, new, t, busy, error) = match page {
            DatabasePage::NewTable(k) => {
                let d = &c.browse.designs[&k];
                (&d.sheet, Some(d), d.table(cx), d.saving, &d.error)
            }
            DatabasePage::Table(i) => {
                let tab = &c.browse.tables[i];
                let Some(s) = &tab.designer else {
                    return root
                        .child(
                            div()
                                .p_2()
                                .child(
                                    tab.error
                                        .clone()
                                        .unwrap_or_else(|| "正在读取表设计…".into()),
                                )
                                .when(tab.error.is_some(), |d| {
                                    d.child(
                                        Button::new("design-retry")
                                            .small()
                                            .label(tr("重试"))
                                            .on_click(cx.listener(|this, _, w, cx| {
                                                this.refresh_database_table(0, w, cx)
                                            })),
                                    )
                                }),
                        )
                        .into_any_element();
                };
                (
                    s,
                    None,
                    tab.object.clone(),
                    tab.busy || tab.data_pending(),
                    &tab.error,
                )
            }
            _ => unreachable!(),
        };
        let selected = s.selected;
        let orderable = new.is_some() || kind == DriverKind::Mysql;
        let read_only = sqlite_table.is_some_and(|table| !table.sqlite_design_writable);
        let using_fields = s.part == 0 && !busy && !read_only;
        let mut bar = designer_toolbar(p);
        use assets::IconName as I;
        for (id, label, icon, action, enabled) in [
            (
                "new-table-save",
                "保存",
                I::Save,
                EditAction::Save,
                !busy
                    && !read_only
                    && c.browse.changing_table.is_none()
                    && (!s.saved_table() || s.dirty()),
            ),
            (
                "new-table-add-column",
                "添加字段",
                I::CirclePlus,
                EditAction::Add,
                using_fields,
            ),
            (
                "design-insert",
                "插入字段",
                I::CircleArrowLeft,
                EditAction::Insert,
                using_fields && orderable && selected.is_some(),
            ),
            (
                "table-drop-column",
                "删除字段",
                I::CircleMinus,
                EditAction::Remove,
                using_fields && s.removable_field(),
            ),
            (
                "design-key",
                "主键",
                I::KeyRound,
                EditAction::Key,
                using_fields
                    && selected.is_some_and(|i| {
                        kind != DriverKind::Sqlite || s.draft.fields[i].generated.is_none()
                    }),
            ),
            (
                "design-up",
                "上移",
                I::ArrowUp,
                EditAction::Up,
                using_fields && orderable && selected.is_some_and(|i| i > 0),
            ),
            (
                "design-down",
                "下移",
                I::ArrowDown,
                EditAction::Down,
                using_fields && orderable && selected.is_some_and(|i| i + 1 < s.draft.fields.len()),
            ),
        ] {
            if s.part != 0 && action != EditAction::Save {
                continue;
            }
            bar = bar.child(
                Button::new(id)
                    .ghost()
                    .small()
                    .icon(action_icon(icon, enabled))
                    .label(label)
                    .disabled(!enabled)
                    .on_click(cx.listener(move |this, _, w, cx| this.design_action(action, w, cx))),
            );
        }
        if let Some(group) = s.item_group() {
            bar = bar.child(self.object_toolbar(group, s, busy || read_only, cx));
        }
        let parts: &[usize] = if kind == DriverKind::Sqlite {
            &[0, 1, 8, 2, 3, 4, 5, 7]
        } else if matches!(kind, DriverKind::Oracle | DriverKind::Dameng) {
            &[0, 1, 2, 3, 4, 6, 7]
        } else {
            &[0, 1, 2, 3, 4, 5, 6, 7]
        };
        let tabs = designer_tabs(p).children(parts.iter().copied().map(|i| {
            designer_tab(p, i, PARTS[i], i == s.part).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(s) = this.active_sheet() {
                        s.part = i;
                        s.cell = None;
                        if s.sqlite_existing()
                            && let Some(table) = this.active_database_table_mut()
                        {
                            table.structure_index = i;
                            table.refresh_grid(cx);
                        }
                        cx.notify();
                    }
                },
            ))
        }));
        let root = root.child(bar).child(tabs).when_some(new, |root, d| {
            root.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .text_size(ui_px(12.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(tr("表名"))
                    .child(
                        div().id("new-table-name").test_support().w(px(210.)).child(
                            Input::new(&d.name)
                                .small()
                                .disabled(busy || s.saved_table()),
                        ),
                    )
                    .when_some(d.schema.as_ref(), |r, sch| {
                        r.child(tr("模式")).child(
                            div()
                                .id("new-table-schema")
                                .test_support()
                                .w(px(140.))
                                .child(Select::new(sch).small().disabled(busy || s.saved_table())),
                        )
                    }),
            )
        });
        let content =
            match s.part {
                0 => self.design_grid(s, kind, busy || read_only, cx),
                6 => div()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_size(ui_px(12.))
                    .child(tr("表注释"))
                    .child(div().h(px(32.)).border_1().border_color(p.border).child(
                        self.field_input(
                            s,
                            0,
                            CellKind::TableComment,
                            "designer-comment",
                            600.,
                            busy,
                            cx,
                        ),
                    ))
                    .into_any_element(),
                7 => {
                    let sql = s
                        .change()
                        .sql(&t, kind)
                        .map(|v| {
                            if v.is_empty() {
                                "没有待保存的 SQL".into()
                            } else {
                                format!("{};", v.join(";\n\n"))
                            }
                        })
                        .unwrap_or_else(|e| format!("{e:#}"));
                    let copy = sql.clone();
                    div()
                        .id("design-sql")
                        .test_support()
                        .size_full()
                        .overflow_scroll()
                        .p_2()
                        .child(
                            Button::new("copy-design-sql")
                                .ghost()
                                .small()
                                .label(tr("复制"))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                }),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(ui_px(12.))
                                .child(sql),
                        )
                        .into_any_element()
                }
                5 => self.table_options_editor(s, kind, busy || read_only, cx),
                _ => self.object_grid(s, s.item_group().unwrap(), kind, busy || read_only, cx),
            };
        root.when(read_only, |r| {
            r.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(ui_px(12.))
                    .child(tr("此表结构为只读")),
            )
        })
        .when_some(error.as_ref(), |r, e| {
            r.child(
                div()
                    .px_2()
                    .py_1()
                    .text_color(rgb(0xcd5360))
                    .child(e.clone()),
            )
        })
        .child(div().flex_1().min_h_0().min_w_0().child(content))
        .when(s.part == 0, |r| {
            r.when_some(
                selected.filter(|i| s.draft.fields[*i].generated.is_some()),
                |r, i| {
                    r.child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(32.))
                            .gap_2()
                            .px_2()
                            .text_size(ui_px(12.))
                            .border_t_1()
                            .border_color(p.border)
                            .child(tr("生成表达式"))
                            .child(self.field_input(
                                s,
                                i,
                                CellKind::Expression,
                                "design-expression",
                                if kind == DriverKind::Sqlite {
                                    340.
                                } else {
                                    590.
                                },
                                busy || (kind != DriverKind::Sqlite
                                    && s.draft.fields[i].source.is_some()),
                                cx,
                            ))
                            .when(kind == DriverKind::Sqlite, |row| {
                                row.child(
                                    Checkbox::new("sqlite-generated-virtual")
                                        .label(tr("VIRTUAL（读取时计算）"))
                                        .checked(s.draft.fields[i].sqlite_virtual)
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, value, _, cx| {
                                            if let Some(s) = this.active_sheet() {
                                                s.draft.fields[i].sqlite_virtual = *value;
                                                cx.notify();
                                            }
                                        })),
                                )
                            }),
                    )
                },
            )
        })
        .into_any_element()
    }
}
