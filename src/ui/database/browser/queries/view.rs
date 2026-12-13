use super::{completion, database_grid_horizontal_scrollbar};
use crate::ui::database::*;
use gpui_kit::component::Selectable;
use sql_dialect_fmt_formatter::{Dialect, FormatOptions};

fn snippets(kind: DriverKind) -> &'static [(&'static str, &'static str)] {
    match kind {
        DriverKind::SqlServer => &[
            ("SELECT · 测试连接", "SELECT DB_NAME() AS database_name;"),
            (
                "SELECT · 读取记录",
                "SELECT TOP (100) * FROM dbo.table_name;",
            ),
        ],
        DriverKind::Oracle => &[
            ("SELECT · 测试连接", "SELECT 1 AS N FROM DUAL;"),
            (
                "SELECT · 读取记录",
                "SELECT * FROM table_name WHERE ROWNUM <= 100;",
            ),
            ("COUNT · 统计行数", "SELECT COUNT(*) FROM table_name;"),
            ("WHERE · 条件查询", "SELECT * FROM table_name WHERE id = 1;"),
        ],
        DriverKind::Dameng => &[
            ("SELECT · 测试连接", "SELECT 1 AS N FROM DUAL;"),
            ("SELECT · 读取记录", "SELECT *\nFROM table_name\nLIMIT 100;"),
            ("COUNT · 统计行数", "SELECT COUNT(*)\nFROM table_name;"),
            (
                "WHERE · 条件查询",
                "SELECT *\nFROM table_name\nWHERE id = 1;",
            ),
            (
                "USER_TABLES · 我的表",
                "SELECT TABLE_NAME\nFROM USER_TABLES\nORDER BY TABLE_NAME;",
            ),
        ],
        DriverKind::Mysql | DriverKind::Postgres | DriverKind::Sqlite => &[
            ("SELECT · 常量", "SELECT 1 AS value;"),
            ("SELECT · 读取记录", "SELECT *\nFROM table_name\nLIMIT 100;"),
            ("COUNT · 统计行数", "SELECT COUNT(*)\nFROM table_name;"),
            (
                "WHERE · 条件查询",
                "SELECT *\nFROM table_name\nWHERE id = 1;",
            ),
        ],
        DriverKind::Mongodb => &[
            ("ping · 测试连接", r#"{"ping": 1}"#),
            (
                "find · 查询文档",
                r#"{"find": "collection_name", "filter": {}, "limit": 20}"#,
            ),
            (
                "count · 统计文档",
                r#"{"count": "collection_name", "query": {}}"#,
            ),
            (
                "find · MongoDB 脚本",
                "db.collection_name.find({}).limit(20)",
            ),
        ],
        DriverKind::Redis => &[
            ("PING · 测试连接", "PING"),
            ("GET · 读取键", "GET key"),
            ("TTL · 查询过期时间", "TTL key"),
        ],
        DriverKind::Elasticsearch => &[
            ("GET · 集群信息", "GET /"),
            ("CAT · 索引列表", "GET /_cat/indices?format=json"),
            (
                "SEARCH · 查询文档",
                "POST /index_name/_search\n{\"size\": 20, \"query\": {\"match_all\": {}}}",
            ),
        ],
    }
}

fn sql_dialect(kind: DriverKind) -> Option<Dialect> {
    match kind {
        DriverKind::Mysql => Some(Dialect::MySql),
        DriverKind::Postgres => Some(Dialect::PostgreSql),
        DriverKind::Sqlite => Some(Dialect::Sqlite),
        DriverKind::SqlServer => Some(Dialect::TransactSql),
        DriverKind::Oracle | DriverKind::Dameng => Some(Dialect::PlSql),
        DriverKind::Mongodb | DriverKind::Redis | DriverKind::Elasticsearch => None,
    }
}

fn tool_button(
    id: &'static str,
    icon: assets::IconName,
    label: &'static str,
    enabled: bool,
) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .h(px(25.))
        .flex_none()
        .icon(action_icon(icon, enabled).size(px(14.)))
        .label(tr(label))
        .disabled(!enabled)
}

fn context_field(
    id: &'static str,
    icon: assets::IconName,
    value: String,
    detail: String,
    palette: Palette,
) -> impl IntoElement {
    div()
        .id(id)
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
        })
        .min_w_0()
        .w(px(150.))
        .h(px(23.))
        .px_2()
        .flex()
        .items_center()
        .gap_1()
        .bg(palette.panel)
        .border_1()
        .border_color(palette.border)
        .child(Icon::new(icon).size(px(13.)).text_color(palette.accent))
        .child(
            div()
                .min_w_0()
                .text_ellipsis()
                .text_size(ui_px(12.))
                .child(value),
        )
}

impl DatabaseState {
    pub(super) fn active_command_pane(&mut self, query: Option<usize>) -> Option<&mut CommandPane> {
        let index = self.index()?;
        self.connections[index].pane_mut(query)
    }
}

impl DatabaseView<'_> {
    fn query_snippets(
        &self,
        pane: &CommandPane,
        kind: DriverKind,
        palette: Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let editor = &pane.editor;
        div()
            .id("query-snippets")
            .test_support()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(palette.panel)
            .border_l_1()
            .border_color(palette.border)
            .child(
                div()
                    .h(px(30.))
                    .flex_none()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        Icon::new(assets::IconName::Braces)
                            .size(px(14.))
                            .text_color(palette.accent),
                    )
                    .child(div().text_size(ui_px(12.)).child(tr("代码段"))),
            )
            .child(
                div()
                    .id("query-snippet-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(
                        snippets(kind)
                            .iter()
                            .enumerate()
                            .map(|(index, &(label, code))| {
                                let editor = editor.clone();
                                div()
                                    .id(("query-snippet", index))
                                    .test_support()
                                    .cursor_pointer()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .px_3()
                                    .py_2()
                                    .border_b_1()
                                    .border_color(palette.border)
                                    .hover(|row| row.bg(palette.tint))
                                    .child(
                                        div()
                                            .text_size(ui_px(12.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(tr(label)),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(11.))
                                            .text_color(palette.muted)
                                            .text_ellipsis()
                                            .child(code.replace('\n', " ")),
                                    )
                                    .on_click(cx.listener(move |_, _, window, cx| {
                                        editor.update(cx, |state, cx| {
                                            state.insert(code, window, cx);
                                            state.focus_handle(cx).focus(window, cx);
                                        });
                                    }))
                            }),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::ui::database) fn database_query_center(
        &self,
        query: Option<usize>,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let p = Palette::new(self.dark);
        let body = div()
            .id(("module-workspace", Module::Database as usize))
            .test_support()
            .size_full()
            .min_w_0()
            .key_context("DatabaseQuery")
            .on_action(
                cx.listener(|this, _: &SaveDatabaseQuery, w, cx| this.save_active_query(w, cx)),
            )
            .flex()
            .flex_col()
            .bg(p.panel);
        let Some(index) = self.database.index() else {
            return body.into_any_element();
        };
        let connection = &self.database.connections[index];
        let Some(pane) = connection.pane(query) else {
            return body.into_any_element();
        };
        let config = &connection.profile.config;
        let kind = config.kind();
        let draft = query.map(|i| &connection.queries.current[&i]);
        let database = draft
            .map(|d| d.database.clone())
            .unwrap_or_else(|| config.database());
        let waiting_for_database = kind.query_waits_for_database(&database);
        let chat = pane.chat2db.as_ref().filter(|chat| chat.open);
        let row = || {
            div()
                .h(px(30.))
                .flex_none()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .bg(p.background)
                .border_b_1()
                .border_color(p.border)
        };
        let actions = row()
            .id("query-edit-toolbar")
            .test_support()
            .child(
                tool_button(
                    "query-save",
                    assets::IconName::Save,
                    "保存",
                    query.is_some() && !pane.working(),
                )
                .tooltip(format!(
                    "{} · {}",
                    tr("保存查询"),
                    shortcuts::label(self.shortcuts, Shortcut::SaveQuery)
                ))
                .on_click(cx.listener(|this, _, w, cx| this.save_active_query(w, cx))),
            )
            .when_some(
                query.filter(|_| devkit::models::chat2db::supports(kind)),
                |row, query| {
                    row.child(
                        tool_button(
                            "query-toggle-chat2db",
                            assets::IconName::PanelRightOpen,
                            "Chat2DB",
                            true,
                        )
                        .selected(chat.is_some())
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.toggle_chat2db(query, window, cx),
                        )),
                    )
                },
            )
            .when_some(sql_dialect(kind), |row, dialect| {
                row.child(
                    tool_button(
                        "query-format-sql",
                        assets::IconName::WandSparkles,
                        "美化 SQL",
                        true,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(pane) = this.database.active_command_pane(query) else {
                            return;
                        };
                        let editor = pane.editor.clone();
                        editor.update(cx, |state, cx| {
                            let sql = state.value();
                            if !sql.trim().is_empty() {
                                let options = FormatOptions::default().with_dialect(dialect);
                                let formatted = sql_dialect_fmt_formatter::format(&sql, &options);
                                if formatted != sql.as_ref() {
                                    state.replace_all(formatted, window, cx);
                                }
                            }
                            state.focus_handle(cx).focus(window, cx);
                        });
                    })),
                )
            })
            .when(kind == DriverKind::Mongodb, |row| {
                row.child(
                    tool_button(
                        "query-format-mongo",
                        assets::IconName::WandSparkles,
                        "美化脚本",
                        true,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(pane) = this.database.active_command_pane(query) else {
                            return;
                        };
                        let formatted = pane.editor.update(cx, |state, cx| {
                            let source = state.value();
                            let result = devkit::database::mongo_script::format(&source);
                            if let Ok(formatted) = &result
                                && formatted != source.as_ref()
                            {
                                state.replace_all(formatted.clone(), window, cx);
                            }
                            state.focus_handle(cx).focus(window, cx);
                            result
                        });
                        if let Err(error) = formatted {
                            this.query_error(tr("美化脚本失败"), error, cx);
                        }
                    })),
                )
            })
            .child(
                tool_button(
                    "query-toggle-snippets",
                    assets::IconName::Braces,
                    "代码段",
                    true,
                )
                .selected(pane.show_snippets && chat.is_none())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(query) = query
                        && let Some(pane) = this.database.active_command_pane(Some(query))
                        && pane.chat2db.as_ref().is_some_and(|chat| chat.open)
                    {
                        pane.show_snippets = true;
                        this.toggle_chat2db(query, window, cx);
                    } else if let Some(pane) = this.database.active_command_pane(query) {
                        pane.show_snippets = !pane.show_snippets;
                        cx.notify();
                    }
                })),
            )
            .child(div().flex_1())
            .children(
                [
                    (false, assets::IconName::Rows2, "上下排列"),
                    (true, assets::IconName::Columns2, "左右排列"),
                ]
                .into_iter()
                .map(|(side, icon, label)| {
                    Button::new(("query-orientation", side as usize))
                        .small()
                        .ghost()
                        .icon(action_icon(icon, true).size(px(14.)))
                        .tooltip(label)
                        .accessibility_label(label)
                        .selected(pane.side_by_side == side)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(pane) = this.database.active_command_pane(query) {
                                pane.side_by_side = side;
                                cx.notify();
                            }
                        }))
                }),
            );
        let can_run = pane.connected && !pane.working();
        let can_stop = pane.busy && pane.connected && !pane.cancel_pending;
        let execute = tool_button("database-execute", assets::IconName::Play, "运行", can_run)
            .tooltip(format!(
                "{} · {}",
                shortcuts::label(self.shortcuts, Shortcut::Run),
                kind.command_hint()
            ))
            .on_click(cx.listener(|this, _, window, cx| this.run_database(window, cx)));
        let stop = tool_button(
            "database-cancel",
            assets::IconName::Square,
            "停止",
            can_stop,
        )
        .on_click(
            cx.listener(|this, _, window, cx| this.database_actions().cancel_database(window, cx)),
        );
        let explain = kind.supports_explain().then(|| {
            tool_button("database-explain", assets::IconName::List, "解释", can_run)
                .tooltip(tr("查看执行计划"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.run_database_command(QueryAction::Explain, window, cx);
                }))
        });
        let run = row()
            .id("query-execution-toolbar")
            .test_support()
            .child(context_field(
                "query-connection",
                assets::IconName::Plug,
                connection.profile.name.clone(),
                match config {
                    ConnectionConfig::Sqlite(file) => file.path.display().to_string(),
                    _ => {
                        let (host, port, _, _) = config.endpoint();
                        format!("{host}:{port}")
                    }
                },
                p,
            ))
            .when(kind != DriverKind::Elasticsearch, |row| {
                let scope = match (kind, draft.and_then(|d| d.schema.as_deref())) {
                    (DriverKind::Redis, _) => format!("库 {database}"),
                    (DriverKind::Sqlite, _) => "main".into(),
                    (DriverKind::Dameng, _) if database.is_empty() => {
                        let initial = config.database();
                        if initial.is_empty() {
                            "默认模式".into()
                        } else {
                            initial
                        }
                    }
                    (_, Some(schema)) => format!("{database}.{schema}"),
                    _ if database.is_empty() => "未指定数据库".into(),
                    _ => database,
                };
                if let Some(picker) = &pane.database_picker {
                    let placeholder = if kind == DriverKind::Redis {
                        "选择逻辑库"
                    } else if kind == DriverKind::Dameng {
                        "选择模式"
                    } else {
                        "选择数据库"
                    };
                    return row
                        .child(
                            div()
                                .id("query-database-picker")
                                .test_support()
                                .w(px(150.))
                                .min_w_0()
                                .child(
                                    Select::new(picker)
                                        .menu_width(px(240.))
                                        .small()
                                        .h(px(24.))
                                        .placeholder(
                                            if config.system_objects_visibility().is_some() {
                                                draft
                                                    .map(|d| d.database.as_str())
                                                    .filter(|db| !db.is_empty())
                                                    .unwrap_or(placeholder)
                                                    .to_owned()
                                            } else {
                                                placeholder.to_owned()
                                            },
                                        )
                                        .search_placeholder(tr(if kind == DriverKind::Dameng {
                                            "搜索模式"
                                        } else {
                                            "搜索数据库"
                                        }))
                                        .disabled(
                                            pane.working()
                                                || (!pane.connected && !waiting_for_database),
                                        ),
                                ),
                        )
                        .map(|row| {
                            let schema = draft.and_then(|d| d.schema.as_deref());
                            if let (Some(picker), Some(query)) = (&pane.schema_picker, query) {
                                return row.child(picker.control(query, schema, can_run, kind, cx));
                            }
                            row.when_some(schema, |row, schema| {
                                row.child(context_field(
                                    "query-schema",
                                    assets::IconName::Database,
                                    schema.to_owned(),
                                    schema.to_owned(),
                                    p,
                                ))
                            })
                        });
                }
                if let (Some(picker), Some(query)) = (&pane.schema_picker, query) {
                    return row
                        .child(context_field(
                            "query-database",
                            assets::IconName::Database,
                            config.database(),
                            config.database(),
                            p,
                        ))
                        .child(picker.control(
                            query,
                            draft.and_then(|d| d.schema.as_deref()),
                            can_run,
                            kind,
                            cx,
                        ));
                }
                row.child(context_field(
                    "query-database",
                    assets::IconName::Database,
                    scope.clone(),
                    scope,
                    p,
                ))
            })
            .when_some(
                query.filter(|_| !waiting_for_database && !pane.connected && !pane.working()),
                |row, i| {
                    row.child(
                        Button::new("sql-reconnect")
                            .small()
                            .label(tr("连接查询"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(index) = this.database.index() {
                                    this.database_actions()
                                        .connect_sql_query(index, i, window, cx);
                                }
                            })),
                    )
                },
            )
            .child(execute)
            .child(stop)
            .children(explain);
        let editor = div()
            .id("query-editor")
            .size_full()
            .when(query.is_some() && completion::supports(kind), |editor| {
                completion::with_keys(editor, &pane.editor)
            })
            .test_support()
            .child(
                Editor::new(&pane.editor)
                    .appearance(false)
                    .bordered(false)
                    .size_full(),
            );
        let content = if pane.show_output {
            let split = if pane.side_by_side {
                h_resizable("query-result-columns")
            } else {
                v_resizable("query-result-rows")
            };
            split
                .child(resizable_panel().child(editor))
                .child(resizable_panel().child(self.query_results(query, pane, p, cx)))
                .into_any_element()
        } else {
            editor.into_any_element()
        };
        let content = if let Some((query, chat)) = query.zip(chat) {
            let range = devkit::preferences::CHAT2DB_WIDTH;
            let (min, max) = (*range.start(), *range.end());
            h_resizable("query-with-chat2db")
                .on_resize(
                    cx.listener(move |view, layout: &Entity<ResizableState>, _, cx| {
                        if let Some(width) = layout.read(cx).sizes().get(1) {
                            let width = (width.as_f32().round() as u16).clamp(min, max);
                            if view.workspace.chat2db_width != width {
                                view.workspace.chat2db_width = width;
                                view.persist(cx);
                            }
                        }
                    }),
                )
                .child(resizable_panel().child(content))
                .child(
                    resizable_panel()
                        .size(px(f32::from(self.chat2db_width)))
                        .size_range(px(f32::from(min))..px(f32::from(max)))
                        .fixed()
                        .child(self.chat2db_sidebar(connection, query, chat, p, cx)),
                )
                .into_any_element()
        } else {
            content
        };
        let center = div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(actions)
            .child(run)
            .child(div().flex_1().min_h_0().child(content));
        let center = if pane.show_snippets && chat.is_none() {
            h_resizable("query-with-snippets")
                .child(resizable_panel().child(center))
                .child(
                    resizable_panel()
                        .size(px(224.))
                        .size_range(px(155.)..px(360.))
                        .fixed()
                        .child(self.query_snippets(pane, kind, p, cx)),
                )
                .into_any_element()
        } else {
            center.into_any_element()
        };
        let position = pane.editor.read(cx).cursor_position();
        body.child(self.database_pages(cx))
            .child(div().flex_1().min_h_0().child(center))
            .child(
                div()
                    .id("database-status")
                    .flex_none()
                    .min_h(px(24.))
                    .max_h(px(90.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .bg(p.background)
                    .border_t_1()
                    .border_color(p.border)
                    .text_size(ui_px(11.))
                    .text_color(p.muted)
                    .child(
                        div()
                            .id("query-status-message")
                            .flex_1()
                            .min_w_0()
                            .max_h(px(86.))
                            .overflow_y_scroll()
                            .when(pane.error, |status| {
                                status.text_color(if self.dark {
                                    rgb(0xf299a7)
                                } else {
                                    rgb(0xab3446)
                                })
                            })
                            .child(pane.message.clone()),
                    )
                    .child(div().flex_none().child(format!(
                        "行 {}，列 {}",
                        position.line + 1,
                        position.character + 1
                    ))),
            )
            .into_any_element()
    }

    fn query_results(
        &self,
        query: Option<usize>,
        pane: &CommandPane,
        palette: Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let report = pane.query_report.as_ref();
        let explaining = report.is_some_and(|report| report.explain);
        let mut results = div().size_full().min_h_0().min_w_0().flex().flex_col();
        let tabs = div()
            .id("database-result-tabs")
            .test_support()
            .flex()
            .flex_none()
            .overflow_x_scroll()
            .gap_1()
            .px_1()
            .min_h(px(29.))
            .items_center()
            .border_b_1()
            .border_color(palette.border)
            .child(
                Button::new("database-result-info")
                    .small()
                    .ghost()
                    .label(tr(if report.is_some() { "消息" } else { "信息" }))
                    .selected(report.map_or(pane.selected_result.is_none(), |report| {
                        report.page == QueryReportPage::Messages
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(pane) = this.database.active_command_pane(query) {
                            pane.selected_result = None;
                            if let Some(report) = &mut pane.query_report {
                                report.page = QueryReportPage::Messages;
                            }
                            cx.notify();
                        }
                    })),
            )
            .when_some(report, |tabs, report| {
                tabs.child(
                    Button::new("database-explain-summary")
                        .small()
                        .ghost()
                        .label(tr("摘要"))
                        .selected(report.page == QueryReportPage::Summary)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(pane) = this.database.active_command_pane(query)
                                && let Some(report) = &mut pane.query_report
                            {
                                report.page = QueryReportPage::Summary;
                                pane.selected_result = None;
                                cx.notify();
                            }
                        })),
                )
            })
            .when_some(
                report.filter(|report| report.preview_rows.is_some()),
                |tabs, report| {
                    tabs.child(
                        Button::new("database-result-preview")
                            .small()
                            .ghost()
                            .label(tr("查询预览"))
                            .selected(report.page == QueryReportPage::Preview)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(pane) = this.database.active_command_pane(query)
                                    && let Some(report) = &mut pane.query_report
                                    && report.preview_rows.is_some()
                                {
                                    report.page = QueryReportPage::Preview;
                                    cx.notify();
                                }
                            })),
                    )
                },
            )
            .children(
                pane.execution
                    .results
                    .iter()
                    .enumerate()
                    .filter(|_| !explaining || report.is_some_and(|report| report.plan.is_some()))
                    .take(if explaining { 1 } else { usize::MAX })
                    .map(|(result_index, result)| {
                        Button::new(("database-result", result_index))
                            .small()
                            .ghost()
                            .when(pane.selected_result == Some(result_index), |button| {
                                button.selected(true)
                            })
                            .label(if explaining {
                                format!("{} {}", tr("解释"), result_index + 1)
                            } else {
                                format!(
                                    "结果 {} · {}",
                                    result_index + 1,
                                    if result.columns.is_empty() {
                                        format!("影响 {} 行", result.affected_rows.unwrap_or(0))
                                    } else {
                                        format!("{} 行", result.row_count)
                                    }
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(index) = this.database.index() {
                                    let Some(pane) =
                                        this.database.connections[index].pane_mut(query)
                                    else {
                                        return;
                                    };
                                    pane.selected_result = Some(result_index);
                                    if let Some(report) = &mut pane.query_report {
                                        report.page = QueryReportPage::Results;
                                    }
                                    if !explaining {
                                        let data = pane.execution.results[result_index].clone();
                                        pane.grid.update(cx, |grid, cx| {
                                            grid.delegate_mut().data = data;
                                            grid.refresh(cx);
                                        });
                                    }
                                    cx.notify();
                                }
                            }))
                            .into_any_element()
                    }),
            );
        results = results.child(tabs);
        if let Some(report) = report {
            if report.page == QueryReportPage::Preview
                && let Some(rows) = report.preview_rows
            {
                return results
                    .child(
                        div()
                            .id("database-query-preview-status")
                            .test_support()
                            .flex_none()
                            .px_3()
                            .py_2()
                            .text_size(ui_px(11.))
                            .text_color(palette.muted)
                            .child(
                                tr("已显示前 {rows} 行 · 正在继续读取…")
                                    .replace("{rows}", &rows.to_string()),
                            ),
                    )
                    .child(Self::query_result_grid(pane, false, palette, cx))
                    .into_any_element();
            }
            if report.page != QueryReportPage::Results {
                return results
                    .child(self.query_overview(report, pane, palette))
                    .into_any_element();
            }
            if let Some(plan) = &report.plan {
                results = results.child(self.explain_view_tabs(query, plan, palette, cx));
                if plan.view != PlanView::Grid {
                    return results
                        .child(self.explain_view(query, report, plan, pane, palette, cx))
                        .into_any_element();
                }
            }
        }
        let result = if explaining {
            report
                .and_then(|report| report.plan.as_ref())
                .map(|plan| &plan.grid)
        } else {
            pane.selected_result
                .map(|index| &pane.execution.results[index])
        };
        if let Some(result) = result {
            results = results.when(!explaining, |results| {
                let status = if result.columns.is_empty() {
                    format!(
                        "影响 {} 行{}",
                        result.affected_rows.unwrap_or(0),
                        result
                            .last_insert_id
                            .map(|id| format!(" · 插入 ID {id}"))
                            .unwrap_or_default()
                    )
                } else if result.truncated() {
                    format!(
                        "已读取 {} 行 · 仅展示和复制前 {} 行，请缩小查询范围或设置 limit",
                        result.row_count,
                        result.rows.len()
                    )
                } else {
                    format!("{} 行 · {} 列", result.row_count, result.columns.len())
                };
                results.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .child(
                            div()
                                .flex_1()
                                .text_size(ui_px(11.))
                                .text_color(palette.muted)
                                .child(status),
                        )
                        .child(
                            Button::new("database-copy-cell")
                                .label(tr("复制单元格"))
                                .small()
                                .disabled(pane.grid.read(cx).selected_cell().is_none())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(index) = this.database.index() {
                                        let Some(pane) =
                                            this.database.connections[index].pane(query)
                                        else {
                                            return;
                                        };
                                        let grid = pane.grid.read(cx);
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
                                    }
                                })),
                        )
                        .child(
                            Button::new("database-copy-result")
                                .label(tr("复制结果"))
                                .small()
                                .disabled(result.columns.is_empty())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(index) = this.database.index() {
                                        let Some(pane) =
                                            this.database.connections[index].pane(query)
                                        else {
                                            return;
                                        };
                                        let data = &pane.grid.read(cx).delegate().data;
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            data.tsv(),
                                        ));
                                    }
                                })),
                        ),
                )
            });
            if result.columns.is_empty() {
                results = results.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(palette.muted)
                        .child(tr("语句执行成功")),
                );
            } else {
                results = results.child(Self::query_result_grid(pane, explaining, palette, cx));
            }
        } else {
            results = results.child(
                div()
                    .id("database-execution-info")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .text_size(ui_px(12.))
                    .child(pane.message.clone()),
            );
        }
        results.into_any_element()
    }

    fn query_result_grid(pane: &CommandPane, explaining: bool, palette: Palette, cx: &App) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .id("database-query-grid")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        DataTable::new(&pane.grid)
                            .stripe(true)
                            .small()
                            .scrollbar_visible(true, false)
                            .accessibility_label(tr(if explaining {
                                "执行计划"
                            } else {
                                "查询结果"
                            })),
                    ),
            )
            .child(database_grid_horizontal_scrollbar(
                "database-query-horizontal-scroll",
                pane.grid.read(cx),
                palette,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{DriverKind, FormatOptions, sql_dialect};

    #[test]
    fn format_mysql_query_without_final_semicolon() {
        let sql = "select `user name` from t_user where id=1";
        let options =
            FormatOptions::default().with_dialect(sql_dialect(DriverKind::Mysql).unwrap());
        let formatted = sql_dialect_fmt_formatter::format(sql, &options);
        assert!(formatted.starts_with("SELECT\n"), "{formatted}");
        assert!(formatted.contains("`user name`"), "{formatted}");
        assert!(formatted.contains("\nFROM t_user"), "{formatted}");
    }
}
