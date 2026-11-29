use super::*;
use devkit::database::catalog::{mongo, mysql_catalog::Operator};
use gpui_kit::component::checkbox::Checkbox;

mod text;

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
}

struct Condition {
    enabled: bool,
    field: String,
    compare: Compare,
    value: Entity<InputState>,
    original: Cell,
}

impl Condition {
    fn new(field: String, op: Operator, value: Cell, window: &mut Window, cx: &mut App) -> Self {
        let compare = match (&value, op) {
            (Cell::Null, Operator::Equal) => Compare::IsNull,
            (Cell::Null, Operator::NotEqual) => Compare::IsNotNull,
            _ => Compare::Value(op),
        };
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("比较值")
                .default_value(if matches!(value, Cell::Null) {
                    String::new()
                } else {
                    value.text()
                })
        });
        Self {
            enabled: true,
            field,
            compare,
            value: input,
            original: value,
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

    pub(super) fn sync(&mut self, find: &MysqlFind, window: &mut Window, cx: &mut App) {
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
            .text_size(px(12.))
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

impl Workbench {
    fn change_sql_panel(
        &mut self,
        token: u64,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut SqlFindPanel, &mut Context<Self>),
    ) {
        if let Some(table) = self
            .active_database_table_mut()
            .filter(|table| table.token == token && !table.busy && !table.data_pending())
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
        cx: &mut Context<Self>,
    ) {
        let Some((_, table)) = self.mysql_active_page(token) else {
            return;
        };
        if table.busy || table.data_pending() || table.sql_find_panel.editors.is_some() == enabled {
            return;
        }
        let columns = table.grid.read(cx).delegate().data.columns.clone();
        let table = self.active_database_table_mut().unwrap();
        let panel = &mut table.sql_find_panel;
        if enabled {
            let editors = FindEditors::new("sql", window, cx);
            let (criteria, order) = text::write(&panel.find(cx));
            editors.set(&criteria, &order, window, cx);
            panel.editors = Some(editors);
            table.error = None;
        } else if let Some(editors) = &panel.editors {
            let values = editors.read(cx);
            match text::read(&values.filter, &values.sort, &columns) {
                Ok(find) => {
                    panel.editors = None;
                    panel.sync(&find, window, cx);
                    table.error = None;
                }
                Err(error) => table.error = Some(format!("{error:#}")),
            }
        }
        cx.notify();
    }

    pub(super) fn sql_find_panel(&self, table: &TablePage, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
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
        let disabled = table.busy || table.data_pending();
        let mut filters = find_section("筛选条件", &palette);
        for (index, rule) in panel.rules.iter().enumerate() {
            let choices = columns.clone();
            let field_owner = view.clone();
            let op_owner = view.clone();
            filters = filters.child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        Checkbox::new(("table-filter-enabled", index))
                            .checked(rule.enabled)
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, enabled, _, cx| {
                                this.change_sql_panel(token, cx, |panel, _| {
                                    panel.rules[index].enabled = *enabled
                                });
                            })),
                    )
                    .child(
                        Button::new(("mysql-filter-column", index))
                            .small()
                            .min_w(px(115.))
                            .label(rule.field.clone())
                            .disabled(disabled || !rule.enabled)
                            .dropdown_menu(move |mut menu, _, _| {
                                for column in &choices {
                                    let field = column.clone();
                                    menu = menu.item(tree_menu_item(
                                        &field_owner,
                                        column,
                                        assets::IconName::Table,
                                        move |this, _, cx| {
                                            this.change_sql_panel(token, cx, |panel, _| {
                                                panel.rules[index].field = field.clone()
                                            })
                                        },
                                    ));
                                }
                                menu.scrollable(true)
                            }),
                    )
                    .child(
                        Button::new(("mysql-filter-op", index))
                            .small()
                            .min_w(px(94.))
                            .label(rule.compare.label())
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
                                            this.change_sql_panel(token, cx, |panel, _| {
                                                panel.rules[index].compare = compare
                                            })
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
                            .w(px(222.))
                            .child(Input::new(&rule.value).small().disabled(
                                disabled
                                    || !rule.enabled
                                    || !matches!(rule.compare, Compare::Value(_)),
                            )),
                    )
                    .child(
                        Button::new(("table-filter-remove", index))
                            .small()
                            .ghost()
                            .icon(Icon::new(assets::IconName::X).size(px(14.)))
                            .tooltip("移除条件")
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_sql_panel(token, cx, |panel, _| {
                                    panel.rules.remove(index);
                                });
                            })),
                    ),
            );
        }
        filters = filters.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("mysql-add-filter")
                        .small()
                        .ghost()
                        .icon(Icon::new(assets::IconName::Plus).size(px(14.)))
                        .label("添加条件")
                        .disabled(disabled || default_field.is_empty())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.change_sql_panel(token, cx, |panel, cx| {
                                panel.rules.push(Condition::new(
                                    default_field.clone(),
                                    Operator::Equal,
                                    Cell::Text(String::new()),
                                    window,
                                    cx,
                                ));
                            });
                        })),
                )
                .when(panel.rules.len() > 1, |row| {
                    row.child(
                        Button::new("table-filter-join")
                            .small()
                            .ghost()
                            .label(if panel.match_any {
                                "满足任一条件（OR）"
                            } else {
                                "满足全部条件（AND）"
                            })
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_sql_panel(token, cx, |panel, _| {
                                    panel.match_any = !panel.match_any
                                });
                            })),
                    )
                }),
        );

        let mut sorting = find_section("排序规则", &palette);
        let mut sorts = div().flex().flex_wrap().gap_2().items_center();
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
                            .small()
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
                                            this.change_sql_panel(token, cx, |panel, _| {
                                                panel.order[index].0 = field.clone()
                                            })
                                        },
                                    ));
                                }
                                menu.scrollable(true)
                            }),
                    )
                    .child(
                        Button::new(("table-sort-direction", index))
                            .small()
                            .ghost()
                            .label(if descending { "降序" } else { "升序" })
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_sql_panel(token, cx, |panel, _| {
                                    panel.order[index].1 = !descending
                                })
                            })),
                    )
                    .child(
                        Button::new(("table-sort-remove", index))
                            .small()
                            .ghost()
                            .icon(Icon::new(assets::IconName::X).size(px(14.)))
                            .tooltip("移除排序")
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_sql_panel(token, cx, |panel, _| {
                                    panel.order.remove(index);
                                });
                            })),
                    ),
            );
        }
        sorting = sorting.child(
            sorts.child(
                Button::new("table-sort-add")
                    .small()
                    .ghost()
                    .icon(Icon::new(assets::IconName::Plus).size(px(14.)))
                    .label("添加排序")
                    .disabled(disabled || default_sort.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(field) = &default_sort {
                            this.change_sql_panel(token, cx, |panel, _| {
                                panel.order.push((field.clone(), false))
                            });
                        }
                    })),
            ),
        );
        let text_mode = panel.editors.is_some();
        let body = if let Some(editors) = &panel.editors {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    find_section("筛选条件", &palette).child(
                        div()
                            .id("table-sql-filter-text")
                            .test_support()
                            .h(px(72.))
                            .border_1()
                            .border_color(palette.border)
                            .rounded_md()
                            .child(Editor::new(&editors.filter).size_full().readonly(disabled)),
                    ),
                )
                .child(
                    find_section("排序规则", &palette).child(
                        div()
                            .id("table-sql-sort-text")
                            .test_support()
                            .h(px(40.))
                            .border_1()
                            .border_color(palette.border)
                            .rounded_md()
                            .child(Editor::new(&editors.sort).size_full().readonly(disabled)),
                    ),
                )
        } else {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .id("table-filter-criteria")
                        .test_support()
                        .max_h(px(175.))
                        .overflow_y_scroll()
                        .child(filters),
                )
                .child(sorting)
        };
        let source_columns = columns.clone();
        find_surface(&palette)
            .child(
                div().flex().justify_end().items_center().gap_1().children(
                    [
                        (false, "table-filter-builder-mode", "条件构建"),
                        (true, "table-filter-text-mode", "文本"),
                    ]
                    .map(|(enabled, id, label)| {
                        Button::new(id)
                            .small()
                            .ghost()
                            .label(label)
                            .when(enabled == text_mode, |button| button.primary())
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_filter_text_mode(token, enabled, window, cx);
                            }))
                    }),
                ),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("table-filter-apply")
                            .small()
                            .primary()
                            .label("应用筛选和排序")
                            .disabled(disabled || columns.is_empty())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some((_, table)) = this.mysql_active_page(token) {
                                    let panel = &table.sql_find_panel;
                                    let find = if let Some(editors) = &panel.editors {
                                        let values = editors.read(cx);
                                        text::read(&values.filter, &values.sort, &source_columns)
                                    } else {
                                        Ok(panel.find(cx))
                                    };
                                    match find {
                                        Ok(find) => this.apply_mysql_find(token, find, window, cx),
                                        Err(error) => {
                                            if let Some(table) = this.active_database_table_mut() {
                                                table.error = Some(format!("{error:#}"));
                                                cx.notify();
                                            }
                                        }
                                    }
                                }
                            })),
                    )
                    .child(
                        Button::new("mysql-reset-find")
                            .small()
                            .ghost()
                            .label("清除")
                            .disabled(
                                disabled
                                    || (panel.rules.is_empty()
                                        && panel.order.is_empty()
                                        && !text_mode
                                        && table.mysql_find == MysqlFind::default()),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.change_sql_panel(token, cx, |panel, cx| {
                                    panel.rules.clear();
                                    panel.order.clear();
                                    panel.match_any = false;
                                    if let Some(editors) = &panel.editors {
                                        editors.set("", "", window, cx);
                                    }
                                });
                                this.apply_mysql_find(token, MysqlFind::default(), window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}
