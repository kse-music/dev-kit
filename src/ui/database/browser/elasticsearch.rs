use super::*;
use devkit::database::catalog::{ElasticsearchIndexOverview, ElasticsearchIndexRequest};
use devkit::preferences::MIN_ES_INDEX_DETAILS_WIDTH;
use gpui_kit::component::WindowExt;
use gpui_kit::component::resizable::{HandleEdge, resize_handle};

mod find;
pub(super) use find::ElasticsearchFindControls;

const ES_INDEX_DETAILS_MAX_SHARE: f32 = 0.62;
pub(super) struct IndexDetailsResize;

pub(super) fn document_fields(mut data: ResultSet) -> ResultSet {
    let mut columns = vec!["_id".to_owned()];
    let mut fields = std::collections::HashSet::new();
    let mut documents = Vec::with_capacity(data.rows.len());
    for row in std::mem::take(&mut data.rows) {
        let mut cells = row.into_iter();
        let id = cells.next().unwrap_or(Cell::Null);
        let mut document = BTreeMap::new();
        if let Some(Cell::Text(source)) = cells.next()
            && let Ok(object) = serde_json::from_str::<serde_json::Map<String, Value>>(&source)
        {
            collect_document_fields(&object, "", &mut |path, value| {
                if fields.insert(path.clone()) {
                    columns.push(path.clone());
                }
                let cell = match value {
                    Value::Null => Cell::Null,
                    Value::String(value) => Cell::Text(value.clone()),
                    value => Cell::Text(value.to_string()),
                };
                document.insert(path, cell);
            });
        }
        documents.push((id, document));
    }
    data.rows = documents
        .into_iter()
        .map(|(id, mut document)| {
            std::iter::once(id)
                .chain(columns[1..].iter().map(|field| {
                    document
                        .remove(field)
                        .unwrap_or_else(|| Cell::Text("—".into()))
                }))
                .collect()
        })
        .collect();
    data.columns = columns;
    data
}

fn collect_document_fields(
    object: &serde_json::Map<String, Value>,
    prefix: &str,
    add: &mut impl FnMut(String, &Value),
) {
    for (key, value) in object {
        // Escape literal dots so a source key and a nested path stay distinct.
        let key = key.replace('\\', "\\\\").replace('.', "\\.");
        let path = if prefix.is_empty() {
            if key == "_id" {
                "\\_id".to_owned()
            } else {
                key
            }
        } else {
            format!("{prefix}.{key}")
        };
        if let Value::Object(child) = value
            && !child.is_empty()
            && !path.is_empty()
        {
            collect_document_fields(child, &path, add);
        } else {
            add(path, value);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailTab {
    Overview,
    Settings,
    Mapping,
    Statistics,
}

impl DetailTab {
    const ALL: [(Self, &'static str); 4] = [
        (Self::Overview, "总览"),
        (Self::Settings, "设置"),
        (Self::Mapping, "映射"),
        (Self::Statistics, "统计信息"),
    ];

    fn request(self) -> ElasticsearchIndexRequest {
        match self {
            Self::Overview => ElasticsearchIndexRequest::Overview,
            Self::Settings => ElasticsearchIndexRequest::Settings,
            Self::Mapping => ElasticsearchIndexRequest::Mapping,
            Self::Statistics => ElasticsearchIndexRequest::Statistics,
        }
    }
}

enum DetailContent {
    Overview(ElasticsearchIndexOverview),
    Json(Entity<EditorState>),
}

pub(super) struct IndexPanel {
    table: TableRef,
    tab: DetailTab,
    token: u64,
    content: Option<Result<DetailContent, String>>,
}

impl IndexPanel {
    pub(super) fn loading(&self) -> bool {
        self.content.is_none()
    }
}

impl CatalogState {
    fn selected_index_panel(&self) -> Option<(&IndexPanel, &Node)> {
        let panel = self.index_panel.as_ref()?;
        let selected = self.list_selection.as_ref()?;
        if !matches!(selected, Object::Table(table) if *table == panel.table) {
            return None;
        }
        let node = self
            .listed_nodes()
            .iter()
            .find(|node| &node.object == selected)?;
        Some((panel, node))
    }
}

impl Workbench {
    pub(super) fn resize_index_details(
        &mut self,
        event: &DragMoveEvent<IndexDetailsResize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let max_width =
            (event.bounds.size.width.as_f32() * ES_INDEX_DETAILS_MAX_SHARE).floor() as u16;
        if max_width <= MIN_ES_INDEX_DETAILS_WIDTH {
            return;
        }
        let width = (event.bounds.right() - event.event.position.x)
            .as_f32()
            .round() as u16;
        let width = width.clamp(MIN_ES_INDEX_DETAILS_WIDTH, max_width);
        if self.workspace.es_index_details_width != width {
            self.workspace.es_index_details_width = width;
            self.schedule_save(window, cx);
            cx.notify();
        }
    }
}

impl DatabaseActions<'_> {
    pub(super) fn select_index_details(
        &mut self,
        index: usize,
        table: &TableRef,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let connection = &self.database.connections[index];
        if connection.profile.config.kind() != DriverKind::Elasticsearch
            || connection.browse.catalog.selected_index_panel().is_some()
        {
            return;
        }
        let target = TableTarget::new(connection, table);
        self.load_index_panel(target, DetailTab::Overview, window, cx);
    }

    fn load_index_panel(
        &mut self,
        target: TableTarget,
        tab: DetailTab,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(&target.connection) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if connection.generation != target.generation || !connection.main.connected {
            return;
        }
        let Some(browser) = &connection.browse.session else {
            return;
        };
        let token = rand::random();
        let response = browser.load(BrowseRequest::ElasticsearchIndex {
            table: target.table.clone(),
            request: tab.request(),
        });
        connection.browse.catalog.index_panel = Some(IndexPanel {
            table: target.table.clone(),
            tab,
            token,
            content: None,
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = async { response?.await.context("索引详情任务意外退出")? }.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(panel) = this
                    .database
                    .connection_index(&target.connection)
                    .map(|i| &mut this.database.connections[i])
                    .filter(|c| c.generation == target.generation)
                    .and_then(|c| c.browse.catalog.index_panel.as_mut())
                    .filter(|panel| panel.token == token)
                else {
                    return;
                };
                panel.content = Some(match result {
                    Ok(BrowseReply::ElasticsearchIndexOverview(overview)) => {
                        Ok(DetailContent::Overview(overview))
                    }
                    Ok(BrowseReply::ElasticsearchIndexJson(value)) => {
                        serde_json::to_string_pretty(&value)
                            .map(|json| {
                                DetailContent::Json(cx.new(|cx| {
                                    EditorState::new(window, cx)
                                        .language("json")
                                        .line_number(true)
                                        .default_value(json)
                                }))
                            })
                            .map_err(|error| error.to_string())
                    }
                    Ok(_) => Err("索引详情响应格式无效".into()),
                    Err(error) => Err(format!("{error:#}")),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl DatabaseView<'_> {
    pub(super) fn index_details_panel(
        &self,
        connection: &DatabaseConnection,
        palette: Palette,
        cx: &mut Context<Workbench>,
    ) -> Option<AnyElement> {
        let (panel, row) = connection.browse.catalog.selected_index_panel()?;
        let target = TableTarget::new(connection, &panel.table);
        let refresh = target.clone();
        let close = target.clone();
        let tab = panel.tab;
        Some(
            div()
                .id("es-index-details")
                .test_support()
                .relative()
                .w(px(f32::from(self.es_index_details_width)))
                .max_w(relative(ES_INDEX_DETAILS_MAX_SHARE))
                .flex_none()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_hidden()
                .bg(palette.background)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .bg(palette.soft)
                        .child(
                            Icon::new(assets::IconName::Layers)
                                .size(px(16.))
                                .text_color(palette.accent),
                        )
                        .child(
                            div()
                                .id("es-index-name")
                                .test_support()
                                .aria_label(panel.table.name.clone())
                                .flex_1()
                                .min_w_0()
                                .text_ellipsis()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(panel.table.name.clone()),
                        )
                        .child(
                            table_icon_button(
                                "es-index-refresh",
                                assets::IconName::RefreshCw,
                                "刷新",
                                !panel.loading() && !connection.browse.operations.index_alias_write,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.database_actions().load_index_panel(
                                        refresh.clone(),
                                        tab,
                                        window,
                                        cx,
                                    );
                                },
                            )),
                        )
                        .child(
                            table_icon_button(
                                "es-index-close",
                                assets::IconName::X,
                                "关闭索引详情",
                                true,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(index) =
                                        this.database.connection_index(&close.connection)
                                    {
                                        this.database.connections[index]
                                            .browse
                                            .catalog
                                            .index_panel = None;
                                        cx.notify();
                                    }
                                },
                            )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .border_b_1()
                        .border_color(palette.border)
                        .children(DetailTab::ALL.into_iter().enumerate().map(
                            |(i, (item, label))| {
                                let target = target.clone();
                                Button::new(("es-index-tab", i))
                                    .small()
                                    .ghost()
                                    .label(tr(label))
                                    .selected(item == tab)
                                    .disabled(connection.browse.operations.index_alias_write)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if item != tab {
                                            this.database_actions().load_index_panel(
                                                target.clone(),
                                                item,
                                                window,
                                                cx,
                                            );
                                        }
                                    }))
                            },
                        )),
                )
                .child(match &panel.content {
                    Some(Ok(DetailContent::Overview(overview))) => {
                        self.index_overview(connection, target, row, overview, palette, cx)
                    }
                    Some(Ok(DetailContent::Json(editor))) => div()
                        .id("es-index-json")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .child(Editor::new(editor).readonly(true).size_full())
                        .into_any_element(),
                    Some(Err(error)) => div()
                        .px_3()
                        .py_2()
                        .text_color(rgb(0xd06470))
                        .child(error.clone())
                        .into_any_element(),
                    None => div()
                        .px_3()
                        .py_2()
                        .text_color(palette.muted)
                        .child(tr("正在加载…"))
                        .into_any_element(),
                })
                .child(
                    resize_handle("es-index-details-resize", Axis::Horizontal)
                        .inside(HandleEdge::Leading)
                        .on_drag(IndexDetailsResize, |_, _, _, cx| cx.new(|_| Empty)),
                )
                .into_any_element(),
        )
    }

    fn index_overview(
        &self,
        connection: &DatabaseConnection,
        target: TableTarget,
        row: &Node,
        overview: &ElasticsearchIndexOverview,
        palette: Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let health = overview.health.as_ref().ok();
        let shards = health.and_then(|health| health["indices"].get(&target.table.name));
        let value = |data: Option<&Value>, key: &str| {
            data.and_then(|value| value[key].as_u64())
                .map_or("—".to_owned(), |value| value.to_string())
        };
        let health = [
            (
                "健康状态",
                row.details
                    .first()
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                "状态",
                row.details
                    .get(3)
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| "—".into()),
            ),
            ("节点数", value(health, "number_of_nodes")),
            ("数据节点数", value(health, "number_of_data_nodes")),
            ("活动主分片", value(shards, "active_primary_shards")),
            ("活动分片", value(shards, "active_shards")),
            ("迁移中分片", value(shards, "relocating_shards")),
            ("初始化分片", value(shards, "initializing_shards")),
            ("未分配分片", value(shards, "unassigned_shards")),
        ];
        let aliases_allowed =
            overview.aliases.is_ok() && connection.can_manage(cx) && target.can_change(connection);
        div()
            .id("es-index-overview")
            .test_support()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(health.into_iter().enumerate().map(|(i, (label, value))| {
                        let label = tr(label);
                        let color = match (i, value.as_str()) {
                            (0, "green") => rgb(0x268650).into(),
                            (0, "yellow") => rgb(0xb57d16).into(),
                            (0, "red") => rgb(0xd06470).into(),
                            _ => palette.text,
                        };
                        div()
                            .id(("es-index-metric", i))
                            .test_support()
                            .aria_label(format!("{label} {value}"))
                            .min_w(px(105.))
                            .flex_1()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(palette.soft)
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(palette.muted)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color)
                                    .child(value),
                            )
                    })),
            )
            .when_some(overview.health.as_ref().err().cloned(), |body, error| {
                body.child(
                    div()
                        .mt_2()
                        .text_color(rgb(0xd06470))
                        .child(format!("{} · {error}", tr("无法读取分片健康信息"))),
                )
            })
            .child(
                div()
                    .mt_4()
                    .pt_2()
                    .border_t_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("别名")))
                            .child(
                                Button::new("es-add-alias")
                                    .small()
                                    .ghost()
                                    .label(tr("新增别名"))
                                    .disabled(!aliases_allowed)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.database_actions().prompt_index_alias(
                                            target.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .child(match &overview.aliases {
                        Ok(aliases) if aliases.is_empty() => {
                            div().text_color(palette.muted).child(tr("无别名"))
                        }
                        Ok(aliases) => div().flex().flex_wrap().gap_1().children(
                            aliases.iter().enumerate().map(|(i, alias)| {
                                div()
                                    .id(("es-index-alias-value", i))
                                    .test_support()
                                    .aria_label(alias.clone())
                                    .rounded_md()
                                    .bg(palette.soft)
                                    .px_2()
                                    .child(alias.clone())
                            }),
                        ),
                        Err(error) => div().text_color(rgb(0xd06470)).child(error.clone()),
                    }),
            )
            .into_any_element()
    }
}

impl DatabaseActions<'_> {
    fn prompt_index_alias(
        &mut self,
        target: TableTarget,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx));
        let view = cx.entity().downgrade();
        let focus = std::cell::Cell::new(true);
        dialogs::open(
            window,
            cx,
            dialogs::COMPACT,
            tr("新增别名"),
            move |dialog, window, cx| {
                if focus.replace(false) {
                    input.read(cx).focus_handle(cx).focus(window, cx);
                }
                let input = input.clone();
                let empty = input.read(cx).value().trim().is_empty();
                let view = view.clone();
                let target = target.clone();
                dialog
                    .overlay_closable(false)
                    .on_ok(|_, _, _| false)
                    .child(
                        dialogs::body()
                            .id("es-index-alias")
                            .test_support()
                            .child(Input::new(&input)),
                    )
                    .footer(
                        dialogs::footer(cx)
                            .child(
                                dialogs::button("es-alias-cancel")
                                    .ghost()
                                    .label(tr("取消"))
                                    .on_click(|_, w, cx| w.close_dialog(cx)),
                            )
                            .child(
                                dialogs::button("es-alias-confirm")
                                    .label(tr("新增"))
                                    .primary()
                                    .disabled(empty)
                                    .on_click(move |_, w, cx| {
                                        let alias = input.read(cx).value().trim().to_owned();
                                        if !alias.is_empty() {
                                            w.close_dialog(cx);
                                            let _ = view.update(cx, |this, cx| {
                                                this.database_actions().add_index_alias(
                                                    target.clone(),
                                                    alias,
                                                    w,
                                                    cx,
                                                )
                                            });
                                        }
                                    }),
                            ),
                    )
            },
        );
    }

    fn add_index_alias(
        &mut self,
        target: TableTarget,
        alias: String,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(connection) = target
            .connection(self.database)
            .filter(|c| c.can_manage(cx) && target.can_change(c))
        else {
            return;
        };
        let Some((panel, _)) = connection
            .browse
            .catalog
            .selected_index_panel()
            .filter(|(panel, _)| panel.table == target.table)
        else {
            return;
        };
        let token = panel.token;
        let Some(browser) = &connection.browse.session else {
            return;
        };
        let response = browser.load(BrowseRequest::ElasticsearchIndex {
            table: target.table.clone(),
            request: ElasticsearchIndexRequest::AddAlias(alias),
        });
        let index = self.database.connection_index(&target.connection).unwrap();
        self.database.connections[index]
            .browse
            .operations
            .index_alias_write = true;
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                response?
                    .await
                    .context("新增别名任务意外退出，请刷新核对结果")?
            }
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(connection) = this
                    .database
                    .current_connection_mut(&target.connection, target.generation)
                else {
                    return;
                };
                connection.browse.operations.index_alias_write = false;
                let refresh = connection
                    .browse
                    .catalog
                    .selected_index_panel()
                    .is_some_and(|(panel, _)| panel.token == token);
                let status = result.and_then(|reply| {
                    anyhow::ensure!(
                        matches!(reply, BrowseReply::ElasticsearchAliasAdded),
                        "别名响应格式无效"
                    );
                    Ok(())
                });
                this.status.error = status.is_err();
                this.status.message = match status {
                    Ok(()) => {
                        if refresh {
                            this.database_actions().load_index_panel(
                                target,
                                DetailTab::Overview,
                                window,
                                cx,
                            );
                        }
                        tr("已新增别名").into()
                    }
                    Err(error) => format!("{} · {error:#}", tr("新增别名失败")),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
