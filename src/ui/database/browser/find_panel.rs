use super::*;
use devkit::database::catalog::{mongo, mysql_catalog::Operator};
use gpui_kit::component::{
    button::ButtonCustomVariant,
    checkbox::Checkbox,
    radio::{Radio, RadioGroup},
};

mod text;

const CRITERIA_HEIGHT: Pixels = px(86.);
const SORT_HEIGHT: Pixels = px(27.);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Compare {
    Value(Operator),
    IsNull,
    IsNotNull,
}

impl Compare {
    fn label(self) -> &'static str {
        match self {
            Self::Value(op) => op.label(),
            Self::IsNull => "为 NULL",
            Self::IsNotNull => "不为 NULL",
        }
    }

    fn compact_label(self) -> &'static str {
        match self {
            Self::Value(Operator::Equal) => "=",
            Self::Value(Operator::NotEqual) => "≠",
            Self::Value(Operator::Less) => "<",
            Self::Value(Operator::Greater) => ">",
            _ => self.label(),
        }
    }
}

struct Condition {
    enabled: bool,
    field: String,
    compare: Compare,
    value: Entity<InputState>,
    original: Cell,
    _input_changes: Subscription,
}

impl Condition {
    fn new(
        field: String,
        op: Operator,
        value: Cell,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let compare = match (&value, op) {
            (Cell::Null, Operator::Equal) => Compare::IsNull,
            (Cell::Null, Operator::NotEqual) => Compare::IsNotNull,
            _ => Compare::Value(op),
        };
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("输入值"))
                .default_value(if matches!(value, Cell::Null) {
                    String::new()
                } else {
                    value.text()
                })
        });
        let input_changes = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            enabled: true,
            field,
            compare,
            value: input,
            original: value,
            _input_changes: input_changes,
        }
    }

    fn criterion(&self, cx: &App) -> (String, Operator, Cell) {
        let (operator, value) = match self.compare {
            Compare::IsNull => (Operator::Equal, Cell::Null),
            Compare::IsNotNull => (Operator::NotEqual, Cell::Null),
            Compare::Value(op) => {
                let text = self.value.read(cx).value().to_string();
                let value = match &self.original {
                    Cell::Binary(_) if text == self.original.text() => self.original.clone(),
                    _ => Cell::Text(text),
                };
                (op, value)
            }
        };
        (self.field.clone(), operator, value)
    }
}

#[derive(Default)]
pub(super) struct SqlFindPanel {
    rules: Vec<Condition>,
    order: Vec<(String, bool)>,
    match_any: bool,
    editors: Option<FindEditors>,
    text_changes: Vec<Subscription>,
    criteria_scroll: ScrollHandle,
}

impl SqlFindPanel {
    fn find(&self, cx: &App) -> MysqlFind {
        let filters = self
            .rules
            .iter()
            .filter(|rule| rule.enabled)
            .map(|rule| rule.criterion(cx))
            .collect::<Vec<_>>();
        MysqlFind {
            match_any: filters.len() > 1 && self.match_any,
            filters,
            order: self.order.clone(),
        }
    }

    pub(super) fn sync(
        &mut self,
        find: &MysqlFind,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if self.find(cx) == *find {
            return;
        }
        self.rules = find
            .filters
            .iter()
            .cloned()
            .map(|(field, op, value)| Condition::new(field, op, value, window, cx))
            .collect();
        self.order = find.order.clone();
        self.match_any = find.match_any;
        if let Some(editors) = &self.editors {
            let (criteria, order) = text::write(find);
            editors.set(&criteria, &order, window, cx);
        }
    }
}

pub(super) struct FindEditors {
    pub(super) filter: Entity<EditorState>,
    pub(super) sort: Entity<EditorState>,
}

impl FindEditors {
    pub(super) fn new(language: &str, window: &mut Window, cx: &mut App) -> Self {
        Self {
            filter: cx.new(|cx| EditorState::new(window, cx).language(language)),
            sort: cx.new(|cx| EditorState::new(window, cx).language(language)),
        }
    }

    pub(super) fn sync(&self, find: &mongo::Find, window: &mut Window, cx: &mut App) {
        self.set(&find.filter, &find.sort, window, cx);
    }
    fn set(&self, criteria: &str, order: &str, window: &mut Window, cx: &mut App) {
        self.filter
            .update(cx, |input, cx| input.set_value(criteria, window, cx));
        self.sort
            .update(cx, |input, cx| input.set_value(order, window, cx));
    }

    pub(super) fn read(&self, cx: &App) -> mongo::Find {
        mongo::Find {
            filter: self.filter.read(cx).value().to_string(),
            sort: self.sort.read(cx).value().to_string(),
        }
    }
}

pub(super) fn find_section(label: &'static str, palette: &Palette) -> Div {
    div().w_full().flex().flex_col().gap_1().child(
        div()
            .text_size(ui_px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.text)
            .child(label),
    )
}

pub(super) fn find_surface(palette: &Palette) -> Div {
    div()
        .w_full()
        .flex_none()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(palette.border)
        .bg(palette.background)
}

impl DatabaseActions<'_> {
    fn change_sql_panel(
        &mut self,
        token: u64,
        cx: &mut Context<Workbench>,
        update: impl FnOnce(&mut SqlFindPanel, &mut Context<Workbench>),
    ) {
        if let Some(table) = self
            .database
            .active_database_table_mut()
            .filter(|table| table.token == token && !table.busy() && !table.data_pending())
        {
            update(&mut table.sql_find_panel, cx);
            cx.notify();
        }
    }

    fn set_filter_text_mode(
        &mut self,
        token: u64,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some((_, table)) = self.database.mysql_active_page(token) else {
            return;
        };
        if table.busy() || table.data_pending() || table.sql_find_panel.editors.is_some() == enabled
        {
            return;
        }
        let columns = table.grid.read(cx).delegate().data.columns.clone();
        let table = self.database.active_database_table_mut().unwrap();
        let panel = &mut table.sql_find_panel;
        if enabled {
            let editors = FindEditors::new("sql", window, cx);
            let (criteria, order) = text::write(&panel.find(cx));
            editors.set(&criteria, &order, window, cx);
            panel.text_changes = [&editors.filter, &editors.sort]
                .into_iter()
                .map(|editor| {
                    cx.subscribe(editor, |_, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    })
                })
                .collect();
            panel.editors = Some(editors);
            table.error = None;
        } else if let Some(editors) = &panel.editors {
            let values = editors.read(cx);
            match text::read(&values.filter, &values.sort, &columns) {
                Ok(find) => {
                    panel.editors = None;
                    panel.text_changes.clear();
                    panel.sync(&find, window, cx);
                    table.error = None;
                }
                Err(error) => table.error = Some(format!("{error:#}")),
            }
        }
        cx.notify();
    }
}

impl DatabaseView<'_> {
    pub(super) fn sql_find_panel(
        &self,
        table: &TablePage,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let palette = Palette::new(self.dark);
        let view = cx.entity().downgrade();
        let token = table.token;
        let panel = &table.sql_find_panel;
        let grid = table.grid.read(cx);
        let columns = grid.delegate().data.columns.clone();
        let chosen = ResultGrid::selected_cell(grid).map_or(0, |(_, column)| column);
        let default_field = columns.get(chosen).cloned().unwrap_or_default();
        let default_sort = if !panel.order.iter().any(|(field, _)| field == &default_field) {
            Some(default_field.clone()).filter(|field| !field.is_empty())
        } else {
            columns
                .iter()
                .find(|field| !panel.order.iter().any(|(name, _)| name == *field))
                .cloned()
        };
        let disabled = table.busy() || table.data_pending();
        let add_disabled = disabled || default_field.is_empty();
        let mut add_rule = Some(
            Button::new("mysql-add-filter")
                .with_size(px(22.))
                .ghost()
                .border_1()
                .border_color(palette.border)
                .icon(action_icon(assets::IconName::Plus, !add_disabled).size(px(13.)))
                .tooltip(tr("添加筛选条件"))
                .accessibility_label(tr("添加筛选条件"))
                .disabled(add_disabled)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.database_actions()
                        .change_sql_panel(token, cx, |panel, cx| {
                            panel.rules.push(Condition::new(
                                default_field.clone(),
                                Operator::Equal,
                                Cell::Text(String::new()),
                                window,
                                cx,
                            ));
                            panel.criteria_scroll.scroll_to_item(panel.rules.len() - 1);
                        });
                })),
        );
        let mut filters = div()
            .id("table-filter-criteria")
            .test_support()
            .h(CRITERIA_HEIGHT)
            .overflow_y_scroll()
            .track_scroll(&panel.criteria_scroll);
        for (index, rule) in panel.rules.iter().enumerate() {
            let choices = columns.clone();
            let field_owner = view.clone();
            let op_owner = view.clone();
            filters = filters.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_h(px(25.))
                    .child(
                        Checkbox::new(("table-filter-enabled", index))
                            .small()
                            .checked(rule.enabled)
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, enabled, _, cx| {
                                this.database_actions()
                                    .change_sql_panel(token, cx, |panel, _| {
                                        panel.rules[index].enabled = *enabled
                                    });
                            })),
                    )
                    .child(
                        Button::new(("mysql-filter-column", index))
                            .with_size(px(23.))
                            .ghost()
                            .max_w(px(160.))
                            .text_ellipsis()
                            .label(rule.field.clone())
                            .tooltip(rule.field.clone())
                            .disabled(disabled || !rule.enabled)
                            .dropdown_menu(move |mut menu, _, _| {
                                for column in &choices {
                                    let field = column.clone();
                                    menu = menu.item(tree_menu_item(
                                        &field_owner,
                                        column,
                                        assets::IconName::Table,
                                        move |this, _, cx| {
                                            this.database_actions().change_sql_panel(
                                                token,
                                                cx,
                                                |panel, _| panel.rules[index].field = field.clone(),
                                            )
                                        },
                                    ));
                                }
                                menu.scrollable(true)
                            }),
                    )
                    .child(
                        Button::new(("mysql-filter-op", index))
                            .with_size(px(23.))
                            .ghost()
                            .label(rule.compare.compact_label())
                            .accessibility_label(rule.compare.label())
                            .disabled(disabled || !rule.enabled)
                            .dropdown_menu(move |mut menu, _, _| {
                                let operators = Operator::ALL
                                    .map(Compare::Value)
                                    .into_iter()
                                    .chain([Compare::IsNull, Compare::IsNotNull]);
                                for compare in operators {
                                    menu = menu.item(tree_menu_item(
                                        &op_owner,
                                        compare.label(),
                                        assets::IconName::Search,
                                        move |this, _, cx| {
                                            this.database_actions().change_sql_panel(
                                                token,
                                                cx,
                                                |panel, _| panel.rules[index].compare = compare,
                                            )
                                        },
                                    ));
                                }
                                menu
                            }),
                    )
                    .child(
                        div()
                            .id(("mysql-filter-value", index))
                            .test_support()
                            .w(px(94.))
                            .rounded_sm()
                            .bg(palette.background)
                            .child(
                                Input::new(&rule.value)
                                    .with_size(px(23.))
                                    .appearance(false)
                                    .disabled(
                                        disabled
                                            || !rule.enabled
                                            || !matches!(rule.compare, Compare::Value(_)),
                                    ),
                            ),
                    )
                    .when(index + 1 == panel.rules.len(), |row| {
                        row.children(add_rule.take())
                    })
                    .when(
                        index + 1 == panel.rules.len() && panel.rules.len() > 1,
                        |row| {
                            row.child(
                                Button::new("table-filter-join")
                                    .with_size(px(22.))
                                    .ghost()
                                    .label(if panel.match_any { "OR" } else { "AND" })
                                    .tooltip(if panel.match_any {
                                        "满足任一条件 · 切换为 AND"
                                    } else {
                                        "满足全部条件 · 切换为 OR"
                                    })
                                    .disabled(disabled)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.database_actions().change_sql_panel(
                                            token,
                                            cx,
                                            |panel, _| panel.match_any = !panel.match_any,
                                        );
                                    })),
                            )
                        },
                    )
                    .child(
                        Button::new(("table-filter-remove", index))
                            .with_size(px(22.))
                            .ghost()
                            .ml_auto()
                            .icon(action_icon(assets::IconName::X, !disabled).size(px(14.)))
                            .tooltip(tr("移除条件"))
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.database_actions()
                                    .change_sql_panel(token, cx, |panel, _| {
                                        panel.rules.remove(index);
                                    });
                            })),
                    ),
            );
        }
        if let Some(add) = add_rule {
            filters = filters.child(
                div().flex().items_center().gap_2().child(add).child(
                    div()
                        .text_color(palette.muted)
                        .text_size(ui_px(12.))
                        .child(tr("点击 + 添加筛选条件")),
                ),
            );
        }

        let mut sorts = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .gap_1()
            .items_center();
        for (index, (field, descending)) in panel.order.iter().enumerate() {
            let options: Vec<_> = columns
                .iter()
                .filter(|name| {
                    panel
                        .order
                        .iter()
                        .enumerate()
                        .all(|(i, (used, _))| i == index || used != *name)
                })
                .cloned()
                .collect();
            let owner = view.clone();
            let descending = *descending;
            sorts = sorts.child(
                div()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .border_1()
                    .border_color(palette.border)
                    .child(
                        Button::new(("table-sort-column", index))
                            .with_size(px(23.))
                            .ghost()
                            .label(field.clone())
                            .disabled(disabled)
                            .dropdown_menu(move |mut menu, _, _| {
                                for option in &options {
                                    let field = option.clone();
                                    menu = menu.item(tree_menu_item(
                                        &owner,
                                        option,
                                        assets::IconName::Table,
                                        move |this, _, cx| {
                                            this.database_actions().change_sql_panel(
                                                token,
                                                cx,
                                                |panel, _| panel.order[index].0 = field.clone(),
                                            )
                                        },
                                    ));
                                }
                                menu.scrollable(true)
                            }),
                    )
                    .child(
                        Button::new(("table-sort-direction", index))
                            .with_size(px(23.))
                            .ghost()
                            .label(if descending { "降序" } else { "升序" })
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.database_actions()
                                    .change_sql_panel(token, cx, |panel, _| {
                                        panel.order[index].1 = !descending
                                    })
                            })),
                    )
                    .child(
                        Button::new(("table-sort-remove", index))
                            .with_size(px(23.))
                            .ghost()
                            .icon(action_icon(assets::IconName::X, !disabled).size(px(14.)))
                            .tooltip(tr("移除排序"))
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.database_actions()
                                    .change_sql_panel(token, cx, |panel, _| {
                                        panel.order.remove(index);
                                    });
                            })),
                    ),
            );
        }
        let text_mode = panel.editors.is_some();
        let dirty = if let Some(editors) = &panel.editors {
            let values = editors.read(cx);
            text::read(&values.filter, &values.sort, &columns)
                .ok()
                .as_ref()
                != Some(&table.mysql_find)
        } else {
            panel.find(cx) != table.mysql_find
        };
        let criteria = if let Some(editors) = &panel.editors {
            div()
                .id("table-sql-filter-text")
                .test_support()
                .h(CRITERIA_HEIGHT)
                .rounded_sm()
                .border_1()
                .border_color(palette.border)
                .child(
                    Editor::new(&editors.filter)
                        .size_full()
                        .appearance(false)
                        .readonly(disabled),
                )
                .into_any_element()
        } else {
            filters.into_any_element()
        };
        let sorting = div()
            .id("table-filter-sort-row")
            .test_support()
            .w_full()
            .min_h(px(40.))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .border_t_1()
            .border_color(palette.border)
            .child(
                div()
                    .id("table-filter-sort-title")
                    .test_support()
                    .flex_none()
                    .text_size(ui_px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("排序方式")),
            )
            .when_some(panel.editors.as_ref(), |row, editors| {
                row.child(
                    div()
                        .id("table-sql-sort-text")
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .h(SORT_HEIGHT)
                        .rounded_sm()
                        .border_1()
                        .border_color(palette.border)
                        .child(
                            Editor::new(&editors.sort)
                                .size_full()
                                .appearance(false)
                                .readonly(disabled),
                        ),
                )
            })
            .when(!text_mode, |row| {
                row.child(
                    Button::new("table-sort-add")
                        .with_size(px(22.))
                        .ghost()
                        .border_1()
                        .border_color(palette.border)
                        .icon(
                            action_icon(
                                assets::IconName::Plus,
                                !disabled && default_sort.is_some(),
                            )
                            .size(px(13.)),
                        )
                        .tooltip(tr("添加排序规则"))
                        .accessibility_label(tr("添加排序规则"))
                        .disabled(disabled || default_sort.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(field) = &default_sort {
                                this.database_actions()
                                    .change_sql_panel(token, cx, |panel, _| {
                                        panel.order.push((field.clone(), false))
                                    });
                            }
                        })),
                )
                .child(sorts.when(panel.order.is_empty(), |row| {
                    row.child(
                        div()
                            .text_size(ui_px(12.))
                            .text_color(palette.muted)
                            .child(tr("点击 + 添加排序规则")),
                    )
                }))
            });
        let source_columns = columns.clone();
        let can_clear =
            dirty || !panel.rules.is_empty() || table.mysql_find != MysqlFind::default();
        let action_color = if self.dark {
            palette.background
        } else {
            palette.panel
        };
        let apply_style = ButtonCustomVariant::new(cx)
            .color(palette.accent)
            .foreground(action_color)
            .hover(palette.accent.opacity(0.90))
            .active(palette.accent.opacity(0.82));
        find_surface(&palette)
            .p_0()
            .gap_0()
            .bg(palette.panel)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .child(
                        div()
                            .id("table-filter-heading")
                            .test_support()
                            .flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .h(px(24.))
                            .child(
                                div()
                                    .id("table-filter-title")
                                    .test_support()
                                    .text_size(ui_px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text)
                                    .child(tr("筛选")),
                            )
                            .child(
                                RadioGroup::horizontal("table-filter-mode")
                                    .w_auto()
                                    .flex_none()
                                    .child(Radio::from("条件构建").small())
                                    .child(Radio::from("文本").small())
                                    .selected_index(Some(usize::from(text_mode)))
                                    .disabled(disabled)
                                    .on_change(cx.listener(move |this, selected, window, cx| {
                                        this.database_actions().set_filter_text_mode(
                                            token,
                                            *selected == 1,
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .child(criteria),
            )
            .child(sorting)
            .child(
                div()
                    .id("table-filter-actions")
                    .test_support()
                    .flex()
                    .px_3()
                    .pb_2()
                    .pt_1()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("table-filter-apply")
                            .small()
                            .custom(apply_style)
                            .label(tr("应用筛选 & 排序"))
                            .disabled(disabled || columns.is_empty())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some((_, table)) = this.database.mysql_active_page(token) {
                                    let panel = &table.sql_find_panel;
                                    let find = if let Some(editors) = &panel.editors {
                                        let values = editors.read(cx);
                                        text::read(&values.filter, &values.sort, &source_columns)
                                    } else {
                                        Ok(panel.find(cx))
                                    };
                                    match find {
                                        Ok(find) => this
                                            .database_actions()
                                            .apply_mysql_find(token, find, window, cx),
                                        Err(error) => {
                                            if let Some(table) =
                                                this.database.active_database_table_mut()
                                            {
                                                table.error = Some(format!("{error:#}"));
                                                cx.notify();
                                            }
                                        }
                                    }
                                }
                            })),
                    )
                    .when(dirty, |row| {
                        row.child(
                            div()
                                .id("table-filter-edited")
                                .test_support()
                                .text_size(ui_px(12.))
                                .text_color(palette.muted)
                                .child(tr("有未应用的更改")),
                        )
                    })
                    .when(can_clear, |row| {
                        row.child(
                            Button::new("mysql-reset-find")
                                .small()
                                .ghost()
                                .label(tr("清除"))
                                .disabled(disabled)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.database_actions().change_sql_panel(
                                        token,
                                        cx,
                                        |panel, cx| {
                                            panel.rules.clear();
                                            panel.order.clear();
                                            panel.match_any = false;
                                            if let Some(editors) = &panel.editors {
                                                editors.set("", "", window, cx);
                                            }
                                        },
                                    );
                                    this.database_actions().apply_mysql_find(
                                        token,
                                        MysqlFind::default(),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}
