use super::*;

fn row() -> Div {
    div().flex().items_center().gap_2().min_w_0()
}
fn column() -> Div {
    div().flex().flex_col().min_w_0().gap_2()
}
fn field(label: &'static str, control: impl IntoElement, p: Palette) -> Div {
    column()
        .gap_1()
        .child(div().text_color(p.muted).child(tr(label)))
        .child(control)
}
fn cell(text: String) -> Div {
    div().flex_1().min_w_0().text_ellipsis().child(text)
}
fn action_label(action: Action, file: bool) -> &'static str {
    match action {
        Action::Create if file => "写入脚本",
        Action::Create => "新建",
        Action::Skip => "跳过",
        Action::Replace => "删除后重建",
    }
}
fn danger() -> Hsla {
    rgb(0xd55252).into()
}

impl TransferWindow {
    fn picker(
        &self,
        id: usize,
        placeholder: &'static str,
        enabled: bool,
    ) -> impl IntoElement + use<> {
        Select::new(&self.pickers[id].input)
            .id(("dt-picker", id))
            .accessibility_label(format!(
                "{}{}",
                if id < 3 { "源" } else { "目标" },
                placeholder
            ))
            .placeholder(format!("选择{placeholder}"))
            .disabled(!enabled || self.busy())
            .w_full()
    }
    fn panel(&self, i: usize, p: Palette, cx: &mut Context<Self>) -> Div {
        let side = &self.sides[i];
        let to = i == 1;
        let base = i * 3;
        let file = to && self.file_mode;
        let mut header = row()
            .h(px(48.))
            .px_3()
            .bg(p.soft)
            .border_b_1()
            .border_color(p.border)
            .child(action_icon(
                if file {
                    assets::IconName::FileCode
                } else {
                    assets::IconName::Database
                },
                true,
            ))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(if to {
                "目标"
            } else {
                "源"
            })))
            .child(div().flex_1());
        if to {
            for (id, label, mode) in [("dt-db", "连接", false), ("dt-file", "SQL 文件", true)] {
                header = header.child(
                    Button::new(id)
                        .small()
                        .label(tr(label))
                        .selected(file == mode)
                        .disabled(self.waiting)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.file_mode = mode;
                            s.replace = false;
                            s.error = None;
                            s.dirty = true;
                            cx.notify()
                        })),
                );
            }
        } else if let Some(profile) = &side.scope.profile {
            header = header.child(div().text_color(p.muted).child(profile.product.name()))
        }
        let mut body = column().p_4().gap_3().flex_1();
        let info;
        if file {
            let path = self
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "请选择文件…".to_owned());
            body = body
                .child(field(
                    "保存位置",
                    row().child(cell(path)).child(
                        Button::new("dt-browse")
                            .label("…")
                            .disabled(self.waiting)
                            .on_click(cx.listener(|s, _, w, cx| s.select_file(w, cx))),
                    ),
                    p,
                ))
                .child(field(
                    "SQL 格式",
                    div().py_1().child(format!(
                        "{}（与源相同）",
                        self.sides[0].scope.profile.as_ref().unwrap().product.name()
                    )),
                    p,
                ))
                .child(field(
                    "文件编码",
                    row().flex_wrap().children(
                        [
                            ("dt-utf8", "UTF-8", Encoding::Utf8),
                            ("dt-gbk", "GBK", Encoding::Gbk),
                            ("dt-utf16", "UTF-16 LE", Encoding::Utf16Le),
                        ]
                        .map(|(id, name, value)| {
                            Button::new(id)
                                .small()
                                .label(name)
                                .selected(self.encoding == value)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.encoding = value;
                                    s.dirty = true;
                                    cx.notify()
                                }))
                        }),
                    ),
                    p,
                ));
            info = "生成 SQL 文件，不执行脚本".into();
        } else {
            let kind = self.kind();
            let db_label = match kind {
                DriverKind::Dameng => "模式",
                DriverKind::Oracle => "服务",
                _ => "数据库",
            };
            body = body
                .child(field("连接", self.picker(base, "连接", true), p))
                .child(field(
                    db_label,
                    self.picker(
                        base + 1,
                        db_label,
                        side.loading.is_none() && !side.databases.is_empty(),
                    ),
                    p,
                ));
            if kind.has_schema_catalog() {
                body = body.child(field(
                    "模式",
                    self.picker(
                        base + 2,
                        "模式",
                        side.loading.is_none() && !side.schemas.is_empty(),
                    ),
                    p,
                ))
            }
            info = if let Some(e) = &side.error {
                e.clone()
            } else if side.loading.is_some() {
                "正在读取目录…".into()
            } else if side.scope.profile.is_none() {
                "请选择同类型的目标连接".into()
            } else if !side.ready() {
                "请选择完整的数据库范围".into()
            } else if to {
                format!("目标已有 {} 张表", side.tables.len())
            } else {
                let selected = self.items.iter().filter(|t| t.selected).collect::<Vec<_>>();
                match selected.as_slice() {
                    [] => format!("共 {} 张表，下一步选择", side.tables.len()),
                    [item] => format!("已选表 {}", item.name),
                    _ => format!("已选 {} 张表", selected.len()),
                }
            };
        }
        column()
            .gap_0()
            .flex_1()
            .border_1()
            .border_color(p.border)
            .rounded_md()
            .bg(p.panel)
            .overflow_hidden()
            .child(header)
            .child(
                body.id(if to {
                    "dt-target-scope"
                } else {
                    "dt-source-scope"
                })
                .test_support()
                .aria_label(side.scope.label()),
            )
            .child(
                row()
                    .px_3()
                    .h(px(42.))
                    .border_t_1()
                    .border_color(p.border)
                    .text_color(if !file && side.error.is_some() {
                        danger()
                    } else {
                        p.muted
                    })
                    .child(
                        div()
                            .id(if to {
                                "dt-target-info"
                            } else {
                                "dt-source-info"
                            })
                            .test_support()
                            .aria_label(info.clone())
                            .flex_1()
                            .min_w_0()
                            .text_ellipsis()
                            .child(info),
                    )
                    .when(!file && side.scope.profile.is_some(), |d| {
                        d.child(
                            table_icon_button(
                                if to {
                                    "dt-refresh-target"
                                } else {
                                    "dt-refresh-source"
                                },
                                assets::IconName::RefreshCw,
                                "刷新目录",
                                side.loading.is_none(),
                            )
                            .on_click(cx.listener(move |s, _, w, cx| s.load(i, w, cx))),
                        )
                    }),
            )
    }
    fn policy(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        row()
            .child(div().text_color(p.muted).child("同名表"))
            .children(
                [
                    ("dt-skip", "跳过同名表", false),
                    ("dt-replace", "删除后重建", true),
                ]
                .map(|(id, label, replace)| {
                    Button::new(id)
                        .small()
                        .selected(self.replace == replace)
                        .label(tr(label))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.replace = replace;
                            s.dirty = true;
                            s.error = None;
                            cx.notify()
                        }))
                }),
            )
            .when(self.replace, |d| {
                d.child(
                    div()
                        .text_color(danger())
                        .child("重建会删除目标表及原有数据"),
                )
            })
    }
    fn locations(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let swap = table_icon_button(
            "dt-swap",
            assets::IconName::ArrowRightLeft,
            "交换源和目标",
            self.sides.iter().all(Side::ready) && !self.file_mode,
        )
        .on_click(cx.listener(|s, _, w, cx| s.swap(w, cx)));
        column()
            .gap_4()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(self.panel(0, p, cx))
                    .child(row().when_else(self.file_mode, |d| d.child("→"), |d| d.child(swap)))
                    .child(self.panel(1, p, cx)),
            )
            .when(!self.file_mode, |d| d.child(self.policy(p, cx)))
    }
    fn route(&self, p: Palette) -> Div {
        let target = if self.file_mode {
            self.path
                .as_ref()
                .map(|v| v.display().to_string())
                .unwrap_or_default()
        } else {
            self.sides[1].scope.label()
        };
        row()
            .bg(p.soft)
            .rounded_md()
            .px_3()
            .py_2()
            .child(cell(self.sides[0].scope.label()))
            .child(div().text_color(p.accent).child("→"))
            .child(cell(target))
    }
    fn objects(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let search = self.search.read(cx).value().to_lowercase();
        let shown = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| it.name.to_lowercase().contains(&search))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let all = !shown.is_empty() && shown.iter().all(|&i| self.items[i].selected);
        let count = self.items.iter().filter(|it| it.selected).count();
        let rows = shown
            .iter()
            .map(|&i| {
                let item = &self.items[i];
                let mapping = self.mapped(item, cx);
                row()
                    .h(px(43.))
                    .flex_none()
                    .px_2()
                    .border_b_1()
                    .border_color(p.border)
                    .when(item.selected, |d| d.bg(p.tint))
                    .child(
                        Checkbox::new(("dt-table", i))
                            .checked(item.selected)
                            .on_click(cx.listener(move |s, on, _, cx| {
                                s.items[i].selected = *on;
                                s.error = None;
                                s.dirty = true;
                                cx.notify();
                            })),
                    )
                    .child(cell(item.name.clone()))
                    .child(
                        row()
                            .flex_1()
                            .when_some(item.rename.as_ref(), |d, (input, _)| {
                                d.child(Input::new(input).small().disabled(!item.selected))
                            })
                            .when(item.rename.is_none(), |d| {
                                d.child(cell(mapping.target)).child(
                                    table_icon_button(
                                        "dt-edit-name",
                                        assets::IconName::SquarePen,
                                        "修改目标表名",
                                        item.selected,
                                    )
                                    .on_click(cx.listener(move |s, _, w, cx| s.rename(i, w, cx))),
                                )
                            })
                            .id(("dt-rename", i)),
                    )
                    .child(
                        div()
                            .w(px(114.))
                            .text_color(if mapping.action == Action::Replace && item.selected {
                                danger()
                            } else {
                                p.muted
                            })
                            .child(if item.selected {
                                action_label(mapping.action, self.file_mode)
                            } else {
                                "—"
                            }),
                    )
            })
            .collect::<Vec<_>>();
        let active = self
            .mappings(cx)
            .iter()
            .filter(|m| m.action != Action::Skip)
            .count();
        column()
            .flex_1()
            .min_h_0()
            .child(self.route(p))
            .child(
                row()
                    .child(format!(
                        "已选 {count} / {} 张表 · 待传输 {active} 张",
                        self.items.len()
                    ))
                    .child(div().flex_1())
                    .child(div().w(px(220.)).child(Input::new(&self.search).small())),
            )
            .child(
                column()
                    .gap_0()
                    .flex_1()
                    .min_h_0()
                    .rounded_md()
                    .border_1()
                    .border_color(p.border)
                    .child(
                        row()
                            .bg(p.soft)
                            .px_2()
                            .py_2()
                            .child(
                                Checkbox::new("dt-all")
                                    .checked(all)
                                    .disabled(shown.is_empty())
                                    .on_click(cx.listener(move |s, value, _, cx| {
                                        for &i in &shown {
                                            s.items[i].selected = *value
                                        }
                                        s.error = None;
                                        s.dirty = true;
                                        cx.notify()
                                    })),
                            )
                            .child(cell("源表名".into()))
                            .child(cell("目标表名".into()))
                            .child(div().w(px(114.)).child("处理方式")),
                    )
                    .child(
                        column()
                            .id("dt-tables")
                            .gap_0()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .when(rows.is_empty(), |d| {
                                d.child(div().p_3().text_color(p.muted).child("没有匹配的表"))
                            })
                            .children(rows),
                    ),
            )
            .when(!self.file_mode, |d| d.child(self.policy(p, cx)))
            .when(count > 0 && active == 0, |d| {
                d.child(
                    div()
                        .text_color(p.muted)
                        .child("所选表将全部跳过，请修改目标表名或调整同名表处理方式。"),
                )
            })
    }
    fn review(&self, p: Palette, cx: &App) -> Div {
        let maps = self.mappings(cx);
        let total = maps.iter().filter(|m| m.action != Action::Skip).count();
        let confirm = self.step == Step::Confirm;
        let mut body = column().flex_1().min_h_0().child(self.route(p));
        if confirm {
            let mut options = vec!["结构和数据".to_string()];
            if self.options.indexes {
                options.push("索引".into())
            }
            if self.options.triggers {
                options.push("触发器".into())
            }
            if self.options.transaction {
                options.push("使用事务".into())
            }
            if self.file_mode {
                options.push(
                    match self.encoding {
                        Encoding::Utf8 => "UTF-8",
                        Encoding::Gbk => "GBK",
                        Encoding::Utf16Le => "UTF-16 LE",
                    }
                    .into(),
                )
            }
            body = body
                .child(format!(
                    "待传输 {total} 张表 · 跳过 {} 张",
                    maps.len() - total
                ))
                .child(div().text_color(p.muted).child(options.join(" · ")));
            if maps.iter().any(|m| m.action == Action::Replace) {
                body = body.child(
                    div()
                        .text_color(danger())
                        .child("请确认目标位置。删除后重建将丢失原表数据。"),
                );
            }
        } else {
            body = body.child(
                div()
                    .id("dt-result")
                    .test_support()
                    .aria_label(self.summary.clone())
                    .child(self.summary.clone()),
            );
        }
        body.child(
            row()
                .bg(p.soft)
                .px_3()
                .py_2()
                .child(cell("源表".into()))
                .child(cell("目标表".into()))
                .child(
                    div()
                        .w(px(160.))
                        .child(if confirm { "处理方式" } else { "状态" }),
                ),
        )
        .child(
            column()
                .id("dt-summary-list")
                .gap_0()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(maps.into_iter().enumerate().map(|(i, m)| {
                    row()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(p.border)
                        .child(cell(m.source))
                        .child(cell(m.target))
                        .child(div().w(px(160.)).child(if confirm {
                            action_label(m.action, self.file_mode).to_owned()
                        } else {
                            self.status[i].clone()
                        }))
                })),
        )
    }
    fn options_view(&self, options: Options, p: Palette, cx: &mut Context<Self>) -> Div {
        let kind = self.kind();
        let mut body = column()
            .gap_4()
            .p_4()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("高级选项"));
        let entries: [(&str, &str, bool, fn(&mut Options) -> &mut bool); 5] = [
            ("dt-indexes", "包含索引", true, |o| &mut o.indexes),
            (
                "dt-fk",
                "包含外键",
                matches!(
                    kind,
                    DriverKind::Postgres | DriverKind::Mysql | DriverKind::SqlServer
                ),
                |o| &mut o.foreign_keys,
            ),
            (
                "dt-triggers",
                "包含触发器",
                !matches!(kind, DriverKind::SqlServer | DriverKind::Dameng),
                |o| &mut o.triggers,
            ),
            (
                "dt-transaction",
                "使用事务",
                kind != DriverKind::Oracle && (kind != DriverKind::Sqlite || self.file_mode),
                |o| &mut o.transaction,
            ),
            (
                "dt-stop-on-error",
                "源表读取失败时停止传输",
                !self.file_mode,
                |o| &mut o.stop_on_error,
            ),
        ];
        for (id, label, visible, access) in entries {
            if !visible {
                continue;
            }
            let mut copy = options;
            body = body.child(
                Checkbox::new(id)
                    .label(tr(label))
                    .checked(*access(&mut copy))
                    .on_click(cx.listener(move |s, value, _, cx| {
                        if let Some(o) = &mut s.editing {
                            *access(o) = *value
                        }
                        cx.notify()
                    })),
            );
        }
        if !matches!(kind, DriverKind::Dameng | DriverKind::Oracle) {
            body = body.child(
                row().child(tr("每批行数")).children(
                    [100, 500, 1000, 5000]
                        .into_iter()
                        .filter(|&n| n <= 1000 || kind != DriverKind::SqlServer)
                        .map(|n| {
                            Button::new(("dt-batch", n))
                                .label(n.to_string())
                                .small()
                                .selected(options.batch == n)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some(o) = &mut s.editing {
                                        o.batch = n
                                    }
                                    cx.notify()
                                }))
                        }),
                ),
            );
        }
        body.child(
            div()
                .text_color(p.muted)
                .child("写入目标失败时停止，不自动重试。部分数据库的建表、删表操作无法回滚。"),
        )
    }
}
impl Render for TransferWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.global::<Theme>().mode.is_dark());
        let mut shell = column()
            .size_full()
            .gap_0()
            .bg(p.panel)
            .text_color(p.text)
            .text_size(ui_px(14.))
            .when(show_app_titlebar(window.window_decorations()), |body| {
                body.child(
                    TitleBar::new()
                        .on_close_window(cx.listener(|s, _, w, cx| s.close(w, cx)))
                        .child(tr("数据传输")),
                )
            });
        let mut footer = row()
            .p_4()
            .border_t_1()
            .border_color(p.border)
            .bg(p.background)
            .flex_none();
        if let Some(options) = self.editing {
            return shell
                .child(
                    div()
                        .id("dt-options-view")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(self.options_view(options, p, cx)),
                )
                .child(
                    footer
                        .justify_end()
                        .child(Button::new("dt-cancel-options").label(tr("取消")).on_click(
                            cx.listener(|s, _, _, cx| {
                                s.editing = None;
                                cx.notify()
                            }),
                        ))
                        .child(
                            Button::new("dt-apply-options")
                                .primary()
                                .label(tr("应用"))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.options = options;
                                    s.editing = None;
                                    s.dirty = true;
                                    cx.notify()
                                })),
                        ),
                );
        }
        let current = match self.step {
            Step::Location => 0,
            Step::Objects => 1,
            _ => 2,
        };
        let mut steps = row().justify_center().gap_4().py_4().flex_none();
        for (i, label) in ["源与目标", "选择对象", "确认传输"].iter().enumerate() {
            if i > 0 {
                steps = steps.child(div().w(px(64.)).h(px(1.)).bg(if i <= current {
                    p.accent
                } else {
                    p.border
                }))
            }
            steps = steps.child(
                row()
                    .text_color(if i == current { p.accent } else { p.muted })
                    .child(
                        div()
                            .size(px(24.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if i == current { p.accent } else { p.soft })
                            .text_color(if i == current { p.panel } else { p.muted })
                            .child(if i < current {
                                "✓".into()
                            } else {
                                (i + 1).to_string()
                            }),
                    )
                    .child(tr(label)),
            );
        }
        let body = match self.step {
            Step::Location => div()
                .id("dt-location")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(self.locations(p, cx))
                .into_any_element(),
            Step::Objects => self.objects(p, cx).into_any_element(),
            _ => self.review(p, cx).into_any_element(),
        };
        shell = shell.child(steps).child(
            column()
                .flex_1()
                .min_h_0()
                .px_5()
                .pb_3()
                .child(body)
                .when_some(self.error.as_ref(), |d, e| {
                    d.child(
                        div()
                            .id("dt-error")
                            .test_support()
                            .aria_label(e.clone())
                            .text_color(danger())
                            .child(e.clone()),
                    )
                }),
        );
        if matches!(self.step, Step::Location | Step::Objects) {
            footer = footer.child(
                Button::new("dt-options")
                    .label(tr("高级选项"))
                    .disabled(self.busy())
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.editing = Some(s.options);
                        cx.notify()
                    })),
            );
        }
        footer = footer.child(div().flex_1());
        if self.step == Step::Running {
            let stop = self.cancel.load(Ordering::Relaxed);
            footer = footer.child(
                Button::new("dt-stop")
                    .label(if stop { "正在停止…" } else { "停止" })
                    .disabled(stop)
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.cancel.store(true, Ordering::Relaxed);
                        cx.notify()
                    })),
            );
        } else {
            if self.step == Step::Finished {
                footer = footer.child(Button::new("dt-reset").label(tr("返回设置")).on_click(
                    cx.listener(|s, _, w, cx| {
                        s.step = Step::Location;
                        s.replace = false;
                        s.path = None;
                        s.load(0, w, cx);
                        if !s.file_mode {
                            s.load(1, w, cx)
                        }
                    }),
                ));
            }
            footer = footer.child(
                Button::new("dt-close")
                    .label(tr(if self.step == Step::Finished {
                        "完成"
                    } else {
                        "取消"
                    }))
                    .disabled(self.waiting)
                    .on_click(cx.listener(|s, _, w, cx| s.close(w, cx))),
            );
            if matches!(self.step, Step::Objects | Step::Confirm) {
                footer = footer.child(
                    Button::new("dt-back")
                        .label(tr("上一步"))
                        .disabled(self.waiting)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.step = if s.step == Step::Objects {
                                Step::Location
                            } else {
                                Step::Objects
                            };
                            s.error = None;
                            cx.notify()
                        })),
                )
            }
            if self.step != Step::Finished {
                let confirm = self.step == Step::Confirm;
                let disabled = self.waiting
                    || match self.step {
                        Step::Location => !self.location_ready(),
                        Step::Objects => {
                            !self.mappings(cx).iter().any(|m| m.action != Action::Skip)
                        }
                        _ => false,
                    };
                footer = footer.child(
                    Button::new(if confirm { "dt-run" } else { "dt-next" })
                        .primary()
                        .label(tr(if confirm {
                            if self.file_mode {
                                "开始导出"
                            } else {
                                "开始传输"
                            }
                        } else {
                            "下一步"
                        }))
                        .disabled(disabled)
                        .on_click(cx.listener(|s, _, w, cx| s.next(w, cx))),
                );
            }
        }
        shell.child(footer)
    }
}
