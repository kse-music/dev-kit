use super::*;
use crate::ui::database::explain::PlanNode;
use devkit::database::ExplainFormat;
use gpui_kit::component::scroll::ScrollableElement;

const MIN_ZOOM: u16 = 50;
const MAX_ZOOM: u16 = 200;
const ZOOM_STEP: u16 = 25;

impl DatabaseView<'_> {
    pub(super) fn query_overview(
        &self,
        report: &QueryReport,
        pane: &CommandPane,
        palette: Palette,
    ) -> impl IntoElement {
        let summary = report.page == QueryReportPage::Summary;
        let completed = report.finished.is_some();
        let successful = completed && pane.execution.error.is_none() && !pane.execution.cancelled;
        let time =
            |time: chrono::DateTime<chrono::Local>| time.format("%Y-%m-%d %H:%M:%S").to_string();
        let elapsed = format!("{} ms", pane.execution.elapsed.as_millis());
        div()
            .id(if summary {
                "database-explain-summary-body"
            } else {
                "database-execution-info"
            })
            .test_support()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .text_size(ui_px(12.))
            .when(summary, |body| {
                body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .pb_3()
                        .when(report.explain, |metrics| {
                            metrics
                                .child(metric("已提交", "1", palette))
                                .child(metric("成功", if successful { "1" } else { "0" }, palette))
                                .child(metric(
                                    "错误",
                                    if pane.execution.error.is_some() && !pane.execution.cancelled {
                                        "1"
                                    } else {
                                        "0"
                                    },
                                    palette,
                                ))
                        })
                        .when(!report.explain, |metrics| {
                            metrics
                                .child(metric("连接", &report.connection, palette))
                                .when(!report.database.is_empty(), |metrics| {
                                    metrics.child(metric("数据库", &report.database, palette))
                                })
                                .child(metric(
                                    "结果集",
                                    &pane.execution.results.len().to_string(),
                                    palette,
                                ))
                        })
                        .child(metric(
                            "耗时",
                            if completed { elapsed.as_str() } else { "—" },
                            palette,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x_4()
                        .pb_3()
                        .text_color(palette.muted)
                        .child(format!("{}  {}", tr("开始时间"), time(report.started)))
                        .when_some(report.finished, |line, finished| {
                            line.child(format!("{}  {}", tr("结束时间"), time(finished)))
                        }),
                )
            })
            .child(
                div()
                    .pb_2()
                    .text_color(if pane.error {
                        rgb(0xc24148).into()
                    } else {
                        palette.text
                    })
                    .child(pane.message.clone()),
            )
            .when_some(
                report
                    .plan
                    .as_ref()
                    .and_then(|plan| plan.document.as_ref().err()),
                |body, error| {
                    body.child(
                        div()
                            .pb_2()
                            .text_color(palette.muted)
                            .child(format!("{} · {error}", tr("无法读取 JSON 执行计划"))),
                    )
                },
            )
            .child(command_block(&report.command, palette))
    }

    pub(super) fn explain_view_tabs(
        &self,
        query: Option<usize>,
        plan: &ExplainPlan,
        palette: Palette,
        cx: &mut Context<Workbench>,
    ) -> impl IntoElement {
        let plain = plan.format == ExplainFormat::Text;
        let document = if plain {
            ("database-explain-text", "文本", PlanView::Document)
        } else {
            ("database-explain-json", "JSON", PlanView::Document)
        };
        div()
            .id("database-explain-tabs")
            .test_support()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(palette.border)
            .bg(palette.background)
            .overflow_x_scroll()
            .children(
                [
                    ("database-explain-visual", "可视化", PlanView::Visual),
                    document,
                    ("database-explain-grid", "网格", PlanView::Grid),
                    (
                        "database-explain-statistics",
                        "统计信息",
                        PlanView::Statistics,
                    ),
                    ("database-explain-info", "信息", PlanView::Info),
                ]
                .into_iter()
                .filter(|(_, _, view)| {
                    !plain || !matches!(view, PlanView::Visual | PlanView::Statistics)
                })
                .map(|(id, label, view)| {
                    Button::new(id)
                        .small()
                        .ghost()
                        .label(tr(label))
                        .selected(plan.view == view)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(plan) = this
                                .database
                                .active_command_pane(query)
                                .and_then(|pane| pane.query_report.as_mut())
                                .and_then(|report| report.plan.as_mut())
                            {
                                plan.view = view;
                                cx.notify();
                            }
                        }))
                }),
            )
    }

    pub(super) fn explain_view(
        &self,
        query: Option<usize>,
        report: &QueryReport,
        plan: &ExplainPlan,
        pane: &CommandPane,
        palette: Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        match plan.view {
            PlanView::Visual => self
                .explain_visual(query, plan, palette, cx)
                .into_any_element(),
            PlanView::Document => match &plan.document {
                Ok(document) => div()
                    .id("database-plan-document")
                    .test_support()
                    .aria_label(tr("执行计划"))
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .when(
                        plan.truncated && plan.format == ExplainFormat::Text,
                        |body| {
                            body.child(
                                div()
                                    .text_color(palette.muted)
                                    .child(tr("仅显示部分执行计划")),
                            )
                        },
                    )
                    .child(
                        Editor::new(document)
                            .readonly(true)
                            .appearance(false)
                            .bordered(false)
                            .size_full(),
                    )
                    .into_any_element(),
                Err(error) => plan_text("database-explain-json-error", error).into_any_element(),
            },
            PlanView::Statistics => explain_statistics(plan, palette).into_any_element(),
            PlanView::Info => {
                let timestamp = report.started.format("%Y-%m-%d %H:%M:%S").to_string();
                let elapsed = format!("{} ms", pane.execution.elapsed.as_millis());
                div()
                    .id("database-explain-info-body")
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
                            .pb_3()
                            .child(metric("连接", &report.connection, palette))
                            .child(metric(
                                "数据库",
                                if report.database.is_empty() {
                                    "—"
                                } else {
                                    &report.database
                                },
                                palette,
                            ))
                            .child(metric("开始时间", &timestamp, palette))
                            .child(metric("耗时", &elapsed, palette)),
                    )
                    .child(command_block(&report.command, palette))
                    .into_any_element()
            }
            PlanView::Grid => unreachable!("the shared result grid renders this view"),
        }
    }

    fn explain_visual(
        &self,
        query: Option<usize>,
        plan: &ExplainPlan,
        palette: Palette,
        cx: &mut Context<Workbench>,
    ) -> impl IntoElement {
        let selected = plan.nodes.get(plan.selected_node);
        div()
            .id("database-explain-visual-body")
            .test_support()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .when(plan.truncated, |body| {
                body.child(
                    div()
                        .flex_none()
                        .px_3()
                        .py_1()
                        .text_color(palette.muted)
                        .child(tr("仅显示部分计划节点")),
                )
            })
            .when(plan.nodes.is_empty(), |body| {
                body.child(plan_text(
                    "database-explain-empty",
                    tr("这份计划没有可展示的节点"),
                ))
            })
            .when_some(selected, |body, selected| {
                body.child(self.explain_zoom_controls(query, plan.zoom, palette, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .flex()
                            .child(self.explain_graph(query, plan, palette, cx))
                            .child(
                                div()
                                    .id("database-explain-node-details")
                                    .test_support()
                                    .w(relative(0.38))
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .border_l_1()
                                    .border_color(palette.border)
                                    .bg(palette.background)
                                    .p_3()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(ui_px(11.))
                                            .text_color(palette.muted)
                                            .child(tr("节点详情")),
                                    )
                                    .child(
                                        div()
                                            .id("database-explain-detail-operation")
                                            .test_support()
                                            .aria_label(selected.operation.clone())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(selected.operation.clone()),
                                    )
                                    .when_some(selected.object.as_deref(), |details, value| {
                                        details.child(metric("对象", value, palette))
                                    })
                                    .when_some(selected.index.as_deref(), |details, value| {
                                        details.child(metric("索引", value, palette))
                                    })
                                    .when_some(selected.rows.as_deref(), |details, value| {
                                        details.child(metric("估算行数", value, palette))
                                    })
                                    .when_some(selected.cost, |details, value| {
                                        details.child(metric(
                                            "估算成本",
                                            &value.to_string(),
                                            palette,
                                        ))
                                    }),
                            ),
                    )
            })
    }

    fn explain_zoom_controls(
        &self,
        query: Option<usize>,
        zoom: u16,
        palette: Palette,
        cx: &mut Context<Workbench>,
    ) -> impl IntoElement {
        let controls = [
            (
                "database-explain-zoom-out",
                "缩小",
                Some(assets::IconName::ZoomOut),
                zoom.saturating_sub(ZOOM_STEP).max(MIN_ZOOM),
            ),
            ("database-explain-zoom-reset", "重置缩放", None, 100),
            (
                "database-explain-zoom-in",
                "放大",
                Some(assets::IconName::ZoomIn),
                (zoom + ZOOM_STEP).min(MAX_ZOOM),
            ),
        ];
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(palette.border)
            .children(controls.map(|(id, label, icon, target)| {
                Button::new(id)
                    .small()
                    .ghost()
                    .tooltip(tr(label))
                    .when_some(icon, |button, icon| {
                        button
                            .icon(action_icon(icon, target != zoom))
                            .accessibility_label(tr(label))
                    })
                    .when(icon.is_none(), |button| button.label(format!("{zoom}%")))
                    .disabled(target == zoom)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(plan) = this
                            .database
                            .active_command_pane(query)
                            .and_then(|pane| pane.query_report.as_mut())
                            .and_then(|report| report.plan.as_mut())
                        {
                            plan.zoom = target;
                            cx.notify();
                        }
                    }))
            }))
    }

    fn explain_graph(
        &self,
        query: Option<usize>,
        plan: &ExplainPlan,
        palette: Palette,
        cx: &mut Context<Workbench>,
    ) -> impl IntoElement {
        let scale = plan.zoom as f32 / 100.;
        let scaled = |value| px(value * scale);
        let card = size(scaled(174.), scaled(44.));
        let padding = scaled(20.);
        let sibling_rows = graph_rows(&plan.nodes);
        let positions: Vec<_> = plan
            .nodes
            .iter()
            .zip(sibling_rows)
            .map(|(node, row)| {
                point(
                    padding + scaled(node.depth as f32 * 226.),
                    padding + scaled(row * 70.),
                )
            })
            .collect();
        let graph_size = positions
            .iter()
            .fold(size(px(0.), px(0.)), |extent, position| {
                size(
                    extent.width.max(position.x + card.width + padding),
                    extent.height.max(position.y + card.height + padding),
                )
            });
        let edges: Vec<_> = plan
            .nodes
            .iter()
            .zip(&positions)
            .filter_map(|(node, &position)| {
                let parent = positions[node.parent?];
                Some((
                    point(parent.x + card.width, parent.y + card.height / 2.),
                    point(position.x, position.y + card.height / 2.),
                ))
            })
            .collect();
        let connections = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                if edges.is_empty() {
                    return;
                }
                let mut path = PathBuilder::stroke(px((1.5 * scale).max(1.)));
                for (start, end) in edges {
                    let start = bounds.origin + start;
                    let end = bounds.origin + end;
                    let mid = (start.x + end.x) / 2.;
                    path.move_to(start);
                    path.line_to(point(mid, start.y));
                    path.line_to(point(mid, end.y));
                    path.line_to(end);
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, palette.accent);
                }
            },
        );
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(palette.soft)
            .child(
                div()
                    .id("database-explain-graph")
                    .test_support()
                    .flex_none()
                    .relative()
                    .w(graph_size.width)
                    .h(graph_size.height)
                    .child(connections.absolute().top_0().left_0().size_full())
                    .children(plan.nodes.iter().zip(positions).enumerate().map(
                        |(index, (node, position))| {
                            let label = node.object.as_ref().map_or_else(
                                || node.operation.clone(),
                                |object| format!("{} · {object}", node.operation),
                            );
                            let selected = plan.selected_node == index;
                            div()
                                .absolute()
                                .left(position.x)
                                .top(position.y)
                                .w(card.width)
                                .h(card.height)
                                .child(
                                    Button::new(("database-explain-node", index))
                                        .outline()
                                        .w_full()
                                        .h_full()
                                        .px(scaled(10.))
                                        .bg(if selected {
                                            palette.tint
                                        } else {
                                            palette.panel
                                        })
                                        .border_color(if selected {
                                            palette.accent
                                        } else {
                                            palette.border
                                        })
                                        .accessibility_label(label.clone())
                                        .child(
                                            div()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(scaled(12.).max(px(8.)))
                                                .child(label.clone()),
                                        )
                                        .tooltip(label)
                                        .selected(selected)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(plan) = this
                                                .database
                                                .active_command_pane(query)
                                                .and_then(|pane| pane.query_report.as_mut())
                                                .and_then(|report| report.plan.as_mut())
                                            {
                                                plan.selected_node = index;
                                                cx.notify();
                                            }
                                        })),
                                )
                        },
                    )),
            )
            .overflow_scrollbar()
            .id(("database-explain-graph-scroll", query.unwrap_or(usize::MAX)))
    }
}

fn graph_rows(nodes: &[PlanNode]) -> Vec<f32> {
    let mut children = vec![false; nodes.len()];
    for parent in nodes.iter().filter_map(|node| node.parent) {
        children[parent] = true;
    }
    let mut next_leaf = 0;
    let mut rows: Vec<_> = children
        .into_iter()
        .map(|has_children| {
            if has_children {
                None
            } else {
                let row = next_leaf;
                next_leaf += 1;
                Some((row, row))
            }
        })
        .collect();
    // Parents precede their children in the plan. Center each parent over its leaves.
    for (index, node) in nodes.iter().enumerate().rev() {
        if let Some(parent) = node.parent {
            let (first, last) = rows[index].expect("children are laid out before their parent");
            rows[parent] = Some(rows[parent].map_or((first, last), |(start, end)| {
                (start.min(first), end.max(last))
            }));
        }
    }
    rows.into_iter()
        .map(|range| range.map_or(0., |(first, last)| (first + last) as f32 / 2.))
        .collect()
}

fn explain_statistics(plan: &ExplainPlan, palette: Palette) -> impl IntoElement {
    let mut statistics: BTreeMap<&str, (usize, Option<f64>, Option<f64>)> = BTreeMap::new();
    let total = plan
        .nodes
        .iter()
        .filter_map(|node| node.local_cost)
        .sum::<f64>();
    let has_shares = total.is_finite() && total > 0.;
    for node in &plan.nodes {
        let (count, maximum, local) = statistics.entry(&node.operation).or_default();
        *count += 1;
        if let Some(cost) = node.cost {
            *maximum = Some(maximum.map_or(cost, |old| old.max(cost)));
        }
        if let Some(cost) = node.local_cost {
            *local = Some(local.unwrap_or(0.) + cost);
        }
    }
    let row = |operation: String, count: String, cost: String, share: String| {
        div()
            .flex()
            .gap_2()
            .px_2()
            .py_1()
            .text_size(ui_px(12.))
            .child(div().flex_1().min_w_0().text_ellipsis().child(operation))
            .child(div().w(px(64.)).flex_none().child(count))
            .child(div().w(px(110.)).flex_none().child(cost))
            .when(has_shares, |row| {
                row.child(div().w(px(110.)).flex_none().child(share))
            })
    };
    div()
        .id("database-explain-statistics-body")
        .test_support()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p_3()
        .when(plan.truncated, |body| {
            body.child(
                div()
                    .pb_2()
                    .text_color(palette.muted)
                    .child(tr("仅显示部分计划节点")),
            )
        })
        .child(
            row(
                tr("节点类型").into(),
                tr("计数").into(),
                tr("最大估算成本").into(),
                tr("已知成本占比").into(),
            )
            .bg(palette.soft)
            .font_weight(FontWeight::SEMIBOLD),
        )
        .children(
            statistics
                .into_iter()
                .map(|(operation, (count, cost, local))| {
                    row(
                        operation.into(),
                        count.to_string(),
                        cost.map_or_else(|| "—".into(), |cost| cost.to_string()),
                        local.filter(|_| has_shares).map_or_else(
                            || "—".into(),
                            |cost| format!("{:.1}%", cost / total * 100.),
                        ),
                    )
                    .border_b_1()
                    .border_color(palette.border)
                }),
        )
        .when(plan.nodes.is_empty(), |body| {
            body.child(plan_text(
                "database-explain-empty",
                tr("这份计划没有可展示的节点"),
            ))
        })
}

fn command_block(command: &str, palette: Palette) -> Div {
    div()
        .p_2()
        .rounded_md()
        .bg(palette.background)
        .border_1()
        .border_color(palette.border)
        .font_family("Consolas")
        .text_size(ui_px(12.))
        .children(
            command
                .lines()
                .map(|line| div().min_h(px(17.)).child(line.to_owned())),
        )
}

fn metric(label: &'static str, value: &str, palette: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1()
        .px_2()
        .py_1()
        .border_1()
        .border_color(palette.border)
        .rounded_md()
        .child(
            div()
                .text_size(ui_px(11.))
                .text_color(palette.muted)
                .child(tr(label)),
        )
        .child(div().text_size(ui_px(12.)).child(value.to_owned()))
}

fn plan_text(id: &'static str, message: &str) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .p_3()
        .text_size(ui_px(12.))
        .child(message.to_owned())
}
