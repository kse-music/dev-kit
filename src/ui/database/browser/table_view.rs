use super::*;

impl DatabaseView<'_> {
    pub(in crate::ui::database) fn database_table_center(
        &self,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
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
        let palette = Palette::new(self.dark);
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
                                            this.database_actions().set_table_find_visible(token, !show, cx);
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
                    this.database_actions()
                        .move_inline_database_cell(true, window, cx);
                }))
                .on_action(
                    cx.listener(|this, _: &PreviousDatabaseInlineCell, window, cx| {
                        this.database_actions()
                            .move_inline_database_cell(false, window, cx);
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
                                        this.database_actions()
                                            .browse_database_table_page(None, window, cx)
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
                                        this.database_actions()
                                            .refresh_database_table(-1, window, cx)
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
                                        this.database_actions()
                                            .refresh_database_table(1, window, cx)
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
        cx: &mut Context<Workbench>,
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
                shortcuts::label(self.shortcuts, Shortcut::Refresh)
            ))
        })
        .on_click(cx.listener(|this, _, window, cx| {
            this.database_actions()
                .refresh_database_table(0, window, cx);
        }))
    }

    fn database_structure_actions(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Workbench>,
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
}

impl Workbench {
    pub(super) fn remember_table_widths(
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
                let source = delegate.source_column(visible);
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
}

impl DatabaseView<'_> {
    fn database_column_button(&self, table: &TablePage, cx: &mut Context<Workbench>) -> Button {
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
                    .database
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
        cx: &Context<Workbench>,
    ) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let token = table.token;
        let delegate = table.grid.read(cx).delegate();
        let can_hide = delegate.columns_count(cx) > 1;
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
                                this.database_actions().toggle_table_column(
                                    token,
                                    Some(&choice),
                                    cx,
                                );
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
                                    this.database.locate_table_column(token, &column_name, cx)
                                },
                            )
                            .disabled(!can_locate),
                        )
                        .item(
                            tree_menu_item(
                                &view,
                                "显示全部列",
                                assets::IconName::Columns2,
                                move |this, _, cx| {
                                    this.database_actions().toggle_table_column(token, None, cx)
                                },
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
}

impl DatabaseState {
    fn locate_table_column(&self, token: u64, name: &str, cx: &mut App) {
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
}

impl DatabaseActions<'_> {
    fn toggle_table_column(&mut self, token: u64, name: Option<&str>, cx: &mut Context<Workbench>) {
        let Some(table) = self
            .database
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
            if !table.hidden_columns.remove(name) && delegate.columns_count(cx) > 1 {
                table.hidden_columns.insert(name.to_owned());
            }
        } else {
            table.hidden_columns.clear();
        }
        table.refresh_grid(cx);
        cx.notify();
    }
}
