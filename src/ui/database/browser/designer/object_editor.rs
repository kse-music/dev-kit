use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ItemCell {
    Name,
    Qualifier,
    Definition,
    Method,
    IndexComment,
    IndexCondition,
    TriggerCondition,
    TriggerFields,
    Schema,
    Table,
    DeleteAction,
    UpdateAction,
    NotEnforced,
    Timing,
    Event(&'static str),
}
impl ItemCell {
    pub(super) fn value(self, item: &DesignItem) -> &str {
        match self {
            Self::Name => &item.name,
            Self::Qualifier => &item.qualifier,
            Self::Definition => &item.definition,
            Self::Method => &item.index_method,
            Self::IndexComment => &item.index_comment,
            Self::IndexCondition | Self::TriggerCondition => &item.rules,
            Self::TriggerFields => &item.sqlite_trigger_columns,
            Self::Schema => &item.referenced_schema,
            Self::Table => &item.referenced_table,
            Self::DeleteAction => &item.on_delete,
            Self::UpdateAction => &item.on_update,
            Self::Timing => item.trigger_timing(),
            Self::NotEnforced | Self::Event(_) => unreachable!(),
        }
    }
    pub(super) fn set(self, item: &mut DesignItem, value: String) {
        match self {
            Self::Name => item.name = value,
            Self::Qualifier => {
                if matches!(value.as_str(), "FULLTEXT" | "SPATIAL" | "UNIQUE CONSTRAINT")
                    || matches!(item.qualifier.as_str(), "FULLTEXT" | "SPATIAL")
                {
                    item.index_method.clear();
                }
                item.qualifier = value;
            }
            Self::Definition => item.definition = value,
            Self::Method => item.index_method = value,
            Self::IndexComment => item.index_comment = value,
            Self::IndexCondition | Self::TriggerCondition => item.rules = value,
            Self::TriggerFields => item.sqlite_trigger_columns = value,
            Self::Schema => item.referenced_schema = value,
            Self::Table => item.referenced_table = value,
            Self::DeleteAction => item.on_delete = value,
            Self::UpdateAction => item.on_update = value,
            Self::Timing => item.set_trigger_timing(&value),
            Self::NotEnforced | Self::Event(_) => unreachable!(),
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Name => "design-object-name",
            Self::Qualifier => "design-object-qualifier",
            Self::Definition => "design-object-definition",
            Self::Method => "index-method",
            Self::IndexComment => "index-comment",
            Self::IndexCondition => "index-condition",
            Self::TriggerCondition => "trigger-condition",
            Self::TriggerFields => "trigger-fields",
            Self::Schema => "reference-schema",
            Self::Table => "reference-table",
            Self::DeleteAction => "foreign-delete",
            Self::UpdateAction => "foreign-update",
            Self::Timing => "trigger-timing",
            Self::NotEnforced => "check-not-enforced",
            Self::Event(event) => event,
        }
    }
}

fn columns(group: ItemGroup, driver: DriverKind) -> &'static [(ItemCell, &'static str, f32)] {
    use ItemCell::*;
    match group {
        ItemGroup::Index if driver == DriverKind::Sqlite => &[
            (Name, "名称", 150.),
            (Definition, "字段", 300.),
            (Qualifier, "索引类型", 125.),
            (IndexCondition, "WHERE 条件", 300.),
        ],
        ItemGroup::Index if matches!(driver, DriverKind::Oracle | DriverKind::Dameng) => &[
            (Name, "名称", 150.),
            (Definition, "字段", 300.),
            (Qualifier, "索引类型", 150.),
        ],
        ItemGroup::Index => &[
            (Name, "名称", 150.),
            (Definition, "字段", 300.),
            (Qualifier, "索引类型", 100.),
            (Method, "索引方法", 100.),
            (IndexComment, "注释", 300.),
        ],
        ItemGroup::ForeignKey if driver == DriverKind::Sqlite => &[
            (Name, "名称", 135.),
            (Qualifier, "字段", 155.),
            (Table, "被引用的表", 155.),
            (Definition, "被引用的字段", 175.),
            (DeleteAction, "删除时", 105.),
            (UpdateAction, "更新时", 105.),
        ],
        ItemGroup::ForeignKey if driver == DriverKind::Oracle => &[
            (Name, "名称", 135.),
            (Qualifier, "本表字段", 155.),
            (Schema, "被引用的模式", 155.),
            (Table, "被引用的表", 155.),
            (Definition, "被引用的字段", 175.),
            (DeleteAction, "删除时", 105.),
        ],
        ItemGroup::ForeignKey => &[
            (Name, "名称", 115.),
            (Qualifier, "字段", 135.),
            (Schema, "被引用的模式", 135.),
            (Table, "被引用的表", 120.),
            (Definition, "被引用的字段", 135.),
            (DeleteAction, "删除时", 95.),
            (UpdateAction, "更新时", 95.),
        ],
        ItemGroup::Unique => &[(Name, "名称", 155.), (Definition, "字段", 460.)],
        ItemGroup::Check
            if matches!(
                driver,
                DriverKind::Sqlite | DriverKind::Oracle | DriverKind::Dameng
            ) =>
        {
            &[(Name, "名称", 155.), (Definition, "检查表达式", 540.)]
        }
        ItemGroup::Check => &[
            (Name, "名称", 150.),
            (Definition, "检查", 400.),
            (NotEnforced, "不强制实施", 90.),
        ],
        ItemGroup::Trigger if driver == DriverKind::Sqlite => &[
            (Name, "名称", 145.),
            (Timing, "触发", 85.),
            (Event("INSERT"), "插入", 60.),
            (Event("UPDATE"), "更新", 60.),
            (Event("DELETE"), "删除", 60.),
            (TriggerFields, "更新字段", 170.),
            (TriggerCondition, "WHEN 条件", 315.),
        ],
        ItemGroup::Trigger => &[
            (Name, "名称", 140.),
            (Timing, "触发", 85.),
            (Event("INSERT"), "插入", 60.),
            (Event("UPDATE"), "更新", 60.),
            (Event("DELETE"), "删除", 60.),
        ],
    }
}

pub(super) fn server_version(description: &str) -> Option<(&str, (u32, u32, u32))> {
    let (vendor, version) = description.split_once(' ')?;
    let mut numbers = version.split('.').map(|s| {
        s.split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap_or("")
            .parse::<u32>()
            .unwrap_or(0)
    });
    let version = (
        numbers.next().unwrap_or(0),
        numbers.next().unwrap_or(0),
        numbers.next().unwrap_or(0),
    );
    Some((vendor, version))
}
fn supports_not_enforced(description: &str) -> bool {
    match server_version(description) {
        Some(("MySQL", v)) => v >= (8, 0, 16),
        Some(("PostgreSQL", v)) => v.0 >= 18,
        _ => false,
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OptionCell {
    Engine,
    Collation,
    RowFormat,
    Method,
    Owner,
    Storage,
}
impl OptionCell {
    pub(super) fn value(self, o: &TableOptions) -> &str {
        match self {
            Self::Engine => &o.engine,
            Self::Collation => &o.collation,
            Self::RowFormat => &o.row_format,
            Self::Method => &o.access_method,
            Self::Owner => &o.owner,
            Self::Storage => &o.storage,
        }
    }
    pub(super) fn value_mut(self, o: &mut TableOptions) -> &mut String {
        match self {
            Self::Engine => &mut o.engine,
            Self::Collation => &mut o.collation,
            Self::RowFormat => &mut o.row_format,
            Self::Method => &mut o.access_method,
            Self::Owner => &mut o.owner,
            Self::Storage => &mut o.storage,
        }
    }
}

pub(super) fn choices(kind: CellKind, driver: DriverKind) -> Option<&'static [&'static str]> {
    match kind {
        CellKind::SqliteCollation => Some(&["", "BINARY", "NOCASE", "RTRIM"]),
        CellKind::Type if driver == DriverKind::Sqlite => Some(SQLITE_FIELD_TYPES),
        CellKind::Type if driver == DriverKind::Oracle => {
            Some(devkit::database::catalog::design::ORACLE_FIELD_TYPES)
        }
        CellKind::Type => Some(FIELD_TYPES),
        CellKind::Object(ItemGroup::Index, ItemCell::Qualifier) => Some(match driver {
            DriverKind::Sqlite => &["INDEX", "UNIQUE"],
            DriverKind::Oracle | DriverKind::Dameng => &["INDEX", "UNIQUE", "UNIQUE CONSTRAINT"],
            DriverKind::Mysql => &["INDEX", "UNIQUE", "FULLTEXT", "SPATIAL"],
            _ => &["INDEX", "UNIQUE", "UNIQUE CONSTRAINT", "EXCLUDE CONSTRAINT"],
        }),
        CellKind::Object(ItemGroup::Index, ItemCell::Method) => {
            Some(if driver == DriverKind::Mysql {
                &["", "BTREE", "HASH"]
            } else {
                &["", "btree", "hash", "gist", "spgist", "gin", "brin"]
            })
        }
        CellKind::Object(ItemGroup::ForeignKey, ItemCell::DeleteAction)
            if driver == DriverKind::Oracle =>
        {
            Some(&["", "CASCADE", "SET NULL"])
        }
        CellKind::Object(
            ItemGroup::ForeignKey,
            ItemCell::DeleteAction | ItemCell::UpdateAction,
        ) => Some(&[
            "",
            "NO ACTION",
            "RESTRICT",
            "CASCADE",
            "SET NULL",
            "SET DEFAULT",
        ]),
        CellKind::Object(ItemGroup::Trigger, ItemCell::Timing) => Some(&["BEFORE", "AFTER"]),
        _ => None,
    }
}
impl TableDesigner {
    pub(super) fn item_group(&self) -> Option<ItemGroup> {
        match self.part {
            1..=4 => Some(ItemGroup::ALL[self.part - 1]),
            8 if self.driver == DriverKind::Sqlite => Some(ItemGroup::Unique),
            _ => None,
        }
    }
}

impl Workbench {
    pub(super) fn object_toolbar(
        &self,
        g: ItemGroup,
        s: &TableDesigner,
        busy: bool,
        cx: &Context<Self>,
    ) -> Div {
        let bar = div().flex().child(
            Button::new("design-object-add")
                .small()
                .ghost()
                .icon(action_icon(assets::IconName::CirclePlus, !busy))
                .label(format!("添加{}", g.title()))
                .disabled(busy)
                .on_click(cx.listener(move |this, _, w, cx| {
                    let Some(s) = this.active_sheet() else { return };
                    let rows = s.draft.objects.items_mut(g);
                    let row = rows.len();
                    rows.push(DesignItem::new(g));
                    this.edit_design_cell(row, CellKind::Object(g, ItemCell::Name), w, cx);
                })),
        );
        let can_remove = !busy
            && s.item_selection[g as usize]
                .and_then(|i| s.draft.objects.items(g).get(i))
                .is_some_and(|item| {
                    g != ItemGroup::Index
                        || s.driver != DriverKind::Sqlite
                        || item.sqlite_index_editable()
                });
        bar.child(
            Button::new("design-object-delete")
                .small()
                .ghost()
                .icon(action_icon(assets::IconName::CircleMinus, can_remove))
                .label(format!("删除{}", g.title()))
                .disabled(!can_remove)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(s) = this.active_sheet() else { return };
                    let Some(i) = s.item_selection[g as usize] else {
                        return;
                    };
                    let rows = s.draft.objects.items_mut(g);
                    rows.remove(i);
                    s.item_selection[g as usize] =
                        (!rows.is_empty()).then(|| i.min(rows.len() - 1));
                    s.cell = None;
                    cx.notify();
                })),
        )
    }
    pub(super) fn table_options_editor(
        &self,
        s: &TableDesigner,
        kind: DriverKind,
        busy: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        use OptionCell::*;
        if kind == DriverKind::Sqlite {
            let options = &s.draft.objects.options;
            let checkbox = |id, label, checked, option: fn(&mut TableOptions) -> &mut bool| {
                Checkbox::new(id)
                    .label(label)
                    .checked(checked)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, value, _, cx| {
                        if let Some(s) = this.active_sheet() {
                            *option(&mut s.draft.objects.options) = *value;
                            cx.notify();
                        }
                    }))
            };
            return div()
                .id("design-metadata")
                .test_support()
                .flex()
                .flex_col()
                .gap_3()
                .p_3()
                .child(checkbox(
                    "sqlite-option-strict",
                    "STRICT 类型检查",
                    options.sqlite_strict,
                    |o| &mut o.sqlite_strict,
                ))
                .child(checkbox(
                    "sqlite-option-without-rowid",
                    "WITHOUT ROWID",
                    options.sqlite_without_rowid,
                    |o| &mut o.sqlite_without_rowid,
                ))
                .child(checkbox(
                    "sqlite-option-autoincrement",
                    "AUTOINCREMENT（不复用已使用的主键值）",
                    options.sqlite_autoincrement,
                    |o| &mut o.sqlite_autoincrement,
                ))
                .into_any_element();
        }
        let options = if kind == DriverKind::Mysql {
            [
                (Engine, "存储引擎", "InnoDB"),
                (Collation, "默认排序规则", "utf8mb4_unicode_ci"),
                (RowFormat, "行格式", "DYNAMIC"),
            ]
        } else {
            [
                (Method, "表访问方法", "heap"),
                (Owner, "所有者", "角色名称"),
                (
                    Storage,
                    "存储参数",
                    "fillfactor=90, autovacuum_enabled=true",
                ),
            ]
        };
        let p = Palette::new(self.workspace.dark);
        div()
            .id("design-metadata")
            .test_support()
            .size_full()
            .overflow_scroll()
            .children(
                options
                    .into_iter()
                    .enumerate()
                    .map(|(i, (key, label, hint))| {
                        div()
                            .flex()
                            .items_center()
                            .h(px(32.))
                            .border_b_1()
                            .border_color(p.border)
                            .child(div().w(px(132.)).px_2().text_size(ui_px(12.)).child(label))
                            .child(self.field_input(
                                s,
                                0,
                                CellKind::Option(key),
                                ("design-option", i),
                                350.,
                                busy,
                                cx,
                            ))
                            .child(
                                div()
                                    .px_2()
                                    .text_size(ui_px(11.))
                                    .text_color(p.muted)
                                    .child(hint),
                            )
                    }),
            )
            .into_any_element()
    }
    pub(super) fn object_grid(
        &self,
        s: &TableDesigner,
        g: ItemGroup,
        driver: DriverKind,
        busy: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        use ItemCell::*;
        let p = Palette::new(self.workspace.dark);
        let part = s.part;
        let cols: Vec<_> = columns(g, driver)
            .iter()
            .enumerate()
            .map(|(j, &(attr, label, width))| {
                (attr, label, self.design_column_width(part, j, width))
            })
            .collect();
        let items = s.draft.objects.items(g);
        let selected = s.item_selection[g as usize].unwrap_or(0);
        let active = s
            .cell
            .as_ref()
            .and_then(|cell| match cell.kind {
                CellKind::Object(group, attr) if group == g => Some(attr),
                _ => None,
            })
            .unwrap_or(Name);
        let width = cols.iter().map(|c| c.2).sum::<f32>() + 14.;
        let check_supported = self
            .database
            .index()
            .is_some_and(|i| supports_not_enforced(&self.database.connections[i].description));
        let head = div()
            .h(px(26.))
            .flex()
            .bg(p.background)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .w(px(14.))
                    .flex_none()
                    .border_r_1()
                    .border_color(p.border),
            )
            .children(cols.iter().enumerate().map(|(j, (attr, label, w))| {
                self.resizable_design_header(part, j, label, *w, active == *attr, cx)
            }));
        let rows = (0..items.len().max(1)).map(|i| {
            let item = items.get(i);
            let busy = busy
                || (g == ItemGroup::Index
                    && driver == DriverKind::Sqlite
                    && item.is_some_and(|index| !index.sqlite_index_editable()));
            div()
                .flex()
                .h(px(24.))
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .id(("design-object-row", i))
                        .test_support()
                        .w(px(14.))
                        .flex_none()
                        .h_full()
                        .cursor_pointer()
                        .border_r_1()
                        .border_color(p.border)
                        .when(selected == i, |d| d.bg(p.tint))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.active_sheet() {
                                s.item_selection[g as usize] = Some(i);
                                s.cell = None;
                                cx.notify();
                            }
                        })),
                )
                .children(cols.iter().map(|&(attr, _, w)| {
                    if matches!(attr, NotEnforced | Event(_)) {
                        let checked = item.is_some_and(|data| match attr {
                            NotEnforced => data.not_enforced,
                            Event(event) => data.trigger_has_event(event),
                            _ => unreachable!(),
                        });
                        let disabled = busy || (attr == NotEnforced && !check_supported);
                        return div()
                            .w(px(w))
                            .h_full()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_r_1()
                            .border_color(p.border)
                            .child(
                                Checkbox::new((attr.id(), i))
                                    .small()
                                    .checked(checked)
                                    .disabled(disabled)
                                    .on_click(cx.listener(move |this, value, _, cx| {
                                        if let Some(s) = this.active_sheet() {
                                            s.item_selection[g as usize] = Some(i);
                                            s.cell = None;
                                            let rows = s.draft.objects.items_mut(g);
                                            if i == rows.len() {
                                                let mut row = DesignItem::new(g);
                                                if g == ItemGroup::Trigger {
                                                    row.qualifier = "BEFORE".into();
                                                }
                                                rows.push(row);
                                            }
                                            match attr {
                                                NotEnforced => rows[i].not_enforced = *value,
                                                Event(event) => rows[i].set_trigger_event(
                                                    event,
                                                    *value,
                                                    matches!(
                                                        driver,
                                                        DriverKind::Oracle
                                                            | DriverKind::Postgres
                                                            | DriverKind::Dameng
                                                    ),
                                                ),
                                                _ => unreachable!(),
                                            }
                                            if driver == DriverKind::Sqlite
                                                && g == ItemGroup::Trigger
                                                && !rows[i].trigger_has_event("UPDATE")
                                            {
                                                rows[i].sqlite_trigger_columns.clear();
                                            }
                                            cx.notify();
                                        }
                                    })),
                            )
                            .into_any_element();
                    }
                    let fixed_method = attr == Method
                        && item.is_some_and(|row| {
                            matches!(
                                row.qualifier.as_str(),
                                "FULLTEXT" | "SPATIAL" | "UNIQUE CONSTRAINT"
                            )
                        });
                    self.field_input(
                        s,
                        i,
                        CellKind::Object(g, attr),
                        (attr.id(), i),
                        w,
                        busy || fixed_method
                            || (attr == TriggerFields
                                && !item.is_some_and(|item| item.trigger_has_event("UPDATE"))),
                        cx,
                    )
                }))
        });
        let mut grid = div()
            .id("design-metadata")
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .text_size(ui_px(12.))
            .child(
                div()
                    .id("design-object-scroll")
                    .flex_1()
                    .min_h_0()
                    .on_drag_move(cx.listener(move |this, event, _, cx| {
                        this.resize_design_column(part, event, cx)
                    }))
                    .child(div().w(px(width)).child(head).children(rows))
                    .overflow_scrollbar(),
            );
        if g == ItemGroup::Check && driver != DriverKind::Sqlite && !check_supported {
            grid = grid.child(
                div()
                    .px_2()
                    .py_1()
                    .text_color(p.muted)
                    .child(tr("当前服务器不支持为单个检查约束设置“不强制实施”。")),
            );
        }
        if g == ItemGroup::Trigger
            && let Some(i) = s.item_selection[g as usize].filter(|&i| i < items.len())
        {
            grid = grid
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .border_t_1()
                        .border_color(p.border)
                        .child(tr("执行定义")),
                )
                .child(div().h(px(145.)).child(self.field_input(
                    s,
                    i,
                    CellKind::Object(g, Definition),
                    ("design-object-definition", i),
                    680.,
                    busy,
                    cx,
                )));
        }
        grid.into_any_element()
    }
}
