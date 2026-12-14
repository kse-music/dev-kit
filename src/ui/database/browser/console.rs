use super::*;

struct Console {
    owner: WeakEntity<Workbench>,
    target: TableTarget,
    title: String,
    input: Entity<InputState>,
    session: Option<Session>,
    busy: bool,
    output: String,
    _enter: Subscription,
}

impl DatabaseConnection {
    pub(super) fn console_item(
        &self,
        view: &WeakEntity<Workbench>,
        scope: Option<&str>,
    ) -> PopupMenuItem {
        let enabled = self.catalog_scope_ready(scope);
        let db = scope.map(str::to_owned).unwrap_or_else(|| {
            if self.profile.config.kind() == DriverKind::Mysql {
                String::new()
            } else {
                self.profile.config.database()
            }
        });
        let target = TableTarget::new(
            self,
            &TableRef {
                database: db,
                schema: None,
                name: String::new(),
            },
        );
        tree_menu_item(
            view,
            "命令列界面…",
            assets::IconName::FileCode,
            move |wb, _, cx| {
                if target.connection(&wb.database).is_some() {
                    wb.database_actions().open_console(target.clone(), cx);
                }
            },
        )
        .disabled(!enabled)
    }
}

impl DatabaseActions<'_> {
    fn open_console(&mut self, target: TableTarget, cx: &mut Context<Workbench>) {
        let Some(c) = target.connection(self.database) else {
            return;
        };
        let owner = cx.entity().downgrade();
        let title = if target.table.database.is_empty() {
            c.profile.name.clone()
        } else {
            format!("{} / {}", c.profile.name, target.table.database)
        };
        let connection = c
            .profile
            .config
            .for_query(&target.table.database)
            .and_then(|config| Session::connect(config, c.password.clone()));
        let bounds = Bounds::centered(None, size(px(680.), px(400.)), cx);
        let result = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..app_window_options()
            },
            cx,
            move |w, cx| {
                let title = format!("命令列界面　{title}");
                w.set_window_title(if cfg!(target_os = "linux") {
                    &title
                } else {
                    "命令列界面"
                });
                cx.new(|cx: &mut Context<Console>| {
                    let input = cx.new(|cx| InputState::new(w, cx));
                    input.focus_handle(cx).focus(w, cx);
                    let enter = cx.subscribe_in(&input, w, |s, _, event, w, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            s.run(w, cx)
                        }
                    });
                    let view = cx.entity().downgrade();
                    w.on_window_should_close(cx, move |_, cx| {
                        view.upgrade().is_none_or(|v| !v.read(cx).busy)
                    });
                    let mut state = Console {
                        owner,
                        target,
                        title,
                        input,
                        session: None,
                        busy: false,
                        output: String::new(),
                        _enter: enter,
                    };
                    match connection {
                        Ok((session, ready)) => {
                            state.busy = true;
                            state.output = "正在连接…".into();
                            cx.spawn_in(w, async move |v, cx| {
                                let result = ready.await.context("连接线程退出").and_then(|r| r);
                                let _ = v.update(cx, |s, cx| {
                                    s.busy = false;
                                    match result {
                                        Ok(description) => {
                                            s.output = description;
                                            s.session = Some(session)
                                        }
                                        Err(e) => s.output = format!("{e:#}"),
                                    };
                                    cx.notify();
                                });
                            })
                            .detach();
                        }
                        Err(e) => state.output = format!("{e:#}"),
                    }
                    state
                })
            },
        );
        if let Err(e) = result {
            self.status.error = true;
            self.status.message = format!("无法打开命令列界面：{e:#}");
            cx.notify()
        }
    }
}

impl Console {
    fn run(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(session) = &self.session else { return };
        if self
            .owner
            .upgrade()
            .and_then(|v| self.target.connection(&v.read(cx).database).map(|_| ()))
            .is_none()
        {
            self.output = "目标连接已关闭，请重新打开命令列界面".into();
            self.session = None;
            cx.notify();
            return;
        }
        let sql = self.input.read(cx).value().to_string();
        if sql.trim().is_empty() {
            return;
        }
        let reply = match session.execute(sql.clone()) {
            Ok(reply) => reply,
            Err(e) => {
                self.output = format!("{e:#}");
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.input.update(cx, |s, cx| s.set_value("", w, cx));
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let result = reply.await;
            let _ = view.update(cx, |s, cx| {
                s.busy = false;
                let mut lines = vec![format!("> {sql}")];
                match result {
                    Ok(r) => {
                        for grid in r.results {
                            if let Some(n) = grid.affected_rows {
                                lines.push(format!("影响 {n} 行"))
                            } else {
                                lines.push(grid.tsv())
                            }
                        }
                        if let Some(e) = r.error {
                            lines.push(e)
                        }
                        if r.disconnected {
                            s.session = None
                        }
                    }
                    Err(e) => {
                        lines.push(format!("连接中断：{e}"));
                        s.session = None
                    }
                }
                s.output.push('\n');
                s.output.push_str(&lines.join("\n"));
                if s.output.len() > 131072 {
                    let tail = s.output.ceil_char_boundary(s.output.len() - 98304);
                    s.output.drain(..tail);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
impl Render for Console {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.global::<Theme>().mode.is_dark());
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.background)
            .text_color(p.text)
            .when(show_app_titlebar(window.window_decorations()), |body| {
                body.child(
                    TitleBar::new()
                        .on_close_window(cx.listener(|s, _, w, _| {
                            if !s.busy {
                                w.remove_window();
                            }
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(self.title.clone()),
                        ),
                )
            })
            .child(
                div()
                    .id("console-output")
                    .mx_3()
                    .p_3()
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .bg(p.panel)
                    .font_family("Consolas")
                    .aria_label(self.output.clone())
                    .test_support()
                    .child(self.output.clone()),
            )
            .child(
                div()
                    .flex()
                    .p_3()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input)))
                    .child(
                        Button::new("console-run")
                            .label(tr("运行"))
                            .disabled(self.busy || self.session.is_none())
                            .on_click(cx.listener(|s, _, w, cx| s.run(w, cx))),
                    ),
            )
    }
}
