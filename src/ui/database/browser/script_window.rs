use super::*;
use encoding_rs::{Encoding, GBK, UTF_8, UTF_16BE, UTF_16LE};

const ENCODINGS: [(&str, &Encoding); 4] = [
    ("65001 (UTF-8)", UTF_8),
    ("936 (GBK)", GBK),
    ("1200 (UTF-16 LE)", UTF_16LE),
    ("1201 (UTF-16 BE)", UTF_16BE),
];

pub(super) fn script_title(kind: DriverKind) -> &'static str {
    match kind {
        DriverKind::Mongodb => "运行脚本文件",
        DriverKind::Redis => "运行命令文件",
        _ => "运行 SQL 文件",
    }
}

struct ScriptWindow {
    kind: DriverKind,
    stopping: bool,
    owner: WeakEntity<Workbench>,
    target: TableTarget,
    server: String,
    path: Option<PathBuf>,
    encoding: Entity<ChoiceState>,
    log: String,
    show_log: bool,
    busy: bool,
    session: Option<Rc<Session>>,
}

impl DatabaseActions<'_> {
    pub(super) fn open_sql_script(
        &mut self,
        target: TableTarget,
        _: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(connection) = target.connection(self.database) else {
            return;
        };
        let server = connection.profile.name.clone();
        let kind = connection.profile.config.kind();
        let owner = cx.entity().downgrade();
        let bounds = Bounds::centered(None, size(px(610.), px(420.)), cx);
        let result = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(440.), px(350.))),
                ..app_window_options()
            },
            cx,
            move |w, cx| {
                w.set_window_title(script_title(kind));
                cx.new(|cx: &mut Context<ScriptWindow>| {
                    let view = cx.entity().downgrade();
                    w.on_window_should_close(cx, move |_, cx| {
                        view.upgrade().is_none_or(|s| !s.read(cx).busy)
                    });
                    let encoding = cx.new(|cx| {
                        SelectState::new(
                            ENCODINGS
                                .iter()
                                .map(|(name, _)| (*name).into())
                                .collect::<Vec<SharedString>>(),
                            Some(IndexPath::new(0)),
                            w,
                            cx,
                        )
                    });
                    ScriptWindow {
                        kind,
                        stopping: false,
                        owner,
                        target,
                        server,
                        path: None,
                        encoding,
                        log: String::new(),
                        show_log: false,
                        busy: false,
                        session: None,
                    }
                })
            },
        );
        if let Err(error) = result {
            self.status.message = format!("无法打开 SQL 文件窗口：{error:#}");
            self.status.error = true;
            cx.notify();
        }
    }
}

fn read_script(path: PathBuf, encoding: &'static Encoding) -> anyhow::Result<String> {
    let bytes = std::fs::read(path).context("无法读取文件")?;
    let (encoding, offset) = Encoding::for_bom(&bytes).unwrap_or((encoding, 0));
    let text = encoding
        .decode_without_bom_handling_and_without_replacement(&bytes[offset..])
        .context("文件包含无效字符，请核对编码")?;
    anyhow::ensure!(!text.trim().is_empty(), "文件为空");
    Ok(text.into_owned())
}

impl ScriptWindow {
    fn close(&mut self, _: &ClickEvent, w: &mut Window, _: &mut Context<Self>) {
        if !self.busy {
            w.remove_window();
        }
    }

    fn choose(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let prompt = dialogs::open_file(
            match self.kind {
                DriverKind::Mongodb => "选择 MongoDB 脚本或 JSON 文件",
                DriverKind::Redis => "选择 Redis 命令文件",
                _ => "选择 SQL 文件",
            },
            cx,
        );
        cx.spawn_in(w, async move |view, cx| {
            let response = prompt.await;
            let _ = view.update(cx, |s, cx| {
                if s.busy {
                    return;
                }
                match response {
                    Ok(Some(path)) => s.path = Some(path),
                    Ok(None) => return,
                    Err(e) => {
                        s.show_log = true;
                        s.log = format!("{e:#}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone().filter(|_| !self.busy) else {
            return;
        };
        self.show_log = true;
        let selected = self.encoding.read(cx).selected_value();
        let encoding = ENCODINGS
            .iter()
            .find(|(label, _)| selected.is_some_and(|s| s.as_ref() == *label))
            .map_or(UTF_8, |(_, encoding)| *encoding);
        let owner = self.owner.clone();
        let target = self.target.clone();
        let kind = self.kind;
        self.stopping = false;
        self.busy = true;
        self.log = "正在读取文件…".into();
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let run = async {
                let sql = cx
                    .background_executor()
                    .spawn(async move { read_script(path, encoding) })
                    .await?;
                let (session, ready) = owner.update(cx, |wb, _| {
                    let c = target
                        .connection(&wb.database)
                        .context("连接已关闭或重新打开，请从目标连接重新运行")?;
                    Session::connect_in_schema(
                        c.profile.config.for_query(&target.table.database)?,
                        c.password.clone(),
                        target.table.schema.clone(),
                    )
                })??;
                ready.await.context("连接后台线程退出")??;
                let session = Rc::new(session);
                view.update(cx, |s, cx| {
                    s.session = Some(session.clone());
                    s.log = "正在运行…".into();
                    cx.notify();
                })?;
                let commands: Box<dyn Iterator<Item = &str>> = if kind == DriverKind::Redis {
                    Box::new(
                        sql.lines()
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && !s.starts_with('#')),
                    )
                } else {
                    Box::new(std::iter::once(sql.as_str()))
                };
                let started = std::time::Instant::now();
                let mut count = 0;
                let mut status = "运行完成";
                let mut detail = String::new();
                for (i, command) in commands.enumerate() {
                    if view.update(cx, |s, _| s.stopping)? {
                        status = "已停止";
                        break;
                    }
                    let reply = owner.update(cx, |wb, _| {
                        target.connection(&wb.database).context("目标连接已关闭")?;
                        session.execute(command.to_owned())
                    })??;
                    let done = reply
                        .await
                        .context("执行连接中断，请核对数据库中的执行结果")?;
                    count += done.results.len();
                    if done.cancelled {
                        status = "已停止";
                        break;
                    }
                    if let Some(error) = done.error {
                        status = "运行失败";
                        detail = if kind == DriverKind::Redis {
                            format!("\n第 {} 条命令：{error}", i + 1)
                        } else {
                            format!("\n{error}")
                        };
                        break;
                    }
                }
                Ok::<_, anyhow::Error>(format!(
                    "{status}　已返回 {count} 个结果，耗时 {:.3} 秒{detail}",
                    started.elapsed().as_secs_f64()
                ))
            }
            .await;
            let _ = view.update(cx, |s, cx| {
                s.session = None;
                s.busy = false;
                s.log = run.unwrap_or_else(|e| format!("运行失败\n{e:#}"));
                cx.notify();
            });
        })
        .detach();
    }

    fn stop(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone().filter(|_| !self.stopping) else {
            return;
        };
        self.stopping = true;
        let reply = session.cancel();
        self.log = "正在请求停止…".into();
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let result = async { reply?.await.context("取消后台线程退出")? }.await;
            if let Err(error) = result {
                let _ = view.update(cx, |s, cx| {
                    if s.session
                        .as_ref()
                        .is_some_and(|active| Rc::ptr_eq(active, &session))
                    {
                        s.log = format!("请求停止失败：{error:#}");
                        s.stopping = false;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}

impl Render for ScriptWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.global::<Theme>().mode.is_dark());
        let row = |label: &'static str, value: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().w(px(72.)).text_color(p.muted).child(label))
                .child(value)
        };
        let field = |s: String| {
            div()
                .flex_1()
                .min_w_0()
                .text_ellipsis()
                .child(s)
                .into_any_element()
        };
        let form = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(row("连接", field(self.server.clone())))
            .child(row(
                "数据库",
                field(if self.target.table.database.is_empty() {
                    "未指定".into()
                } else {
                    self.target.table.database.clone()
                }),
            ))
            .when_some(self.target.table.schema.clone(), |d, s| {
                d.child(row("模式", field(s)))
            })
            .child(row(
                "文件",
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .border_1()
                            .border_color(p.border)
                            .px_2()
                            .py_1()
                            .text_ellipsis()
                            .child(
                                self.path
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_default(),
                            ),
                    )
                    .child(
                        Button::new("script-browse")
                            .label("…")
                            .disabled(self.busy)
                            .on_click(cx.listener(|s, _, w, cx| s.choose(w, cx))),
                    )
                    .into_any_element(),
            ))
            .child(row(
                "编码",
                Select::new(&self.encoding)
                    .disabled(self.busy)
                    .into_any_element(),
            ));
        let form = form.when(
            matches!(self.kind, DriverKind::Mongodb | DriverKind::Redis),
            |d| {
                d.child(row(
                    "格式",
                    field(if self.kind == DriverKind::Redis {
                        "每行一条 Redis 命令，按顺序执行".into()
                    } else {
                        "单个 MongoDB 扩展 JSON 命令对象".into()
                    }),
                ))
            },
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.background)
            .text_color(p.text)
            .when(show_app_titlebar(window.window_decorations()), |body| {
                body.child(
                    TitleBar::new()
                        .on_close_window(cx.listener(Self::close))
                        .child(script_title(self.kind)),
                )
            })
            .child(
                div()
                    .px_4()
                    .py_2()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("script-general")
                            .label(tr("常规"))
                            .selected(!self.show_log)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.show_log = false;
                                cx.notify()
                            })),
                    )
                    .child(
                        Button::new("script-messages")
                            .label(tr("消息日志"))
                            .selected(self.show_log)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.show_log = true;
                                cx.notify()
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mx_4()
                    .p_4()
                    .bg(p.panel)
                    .border_1()
                    .border_color(p.border)
                    .when_else(
                        self.show_log,
                        |d| {
                            d.child(
                                div()
                                    .id("script-log")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .aria_label(self.log.clone())
                                    .test_support()
                                    .child(self.log.clone()),
                            )
                        },
                        |d| d.child(form),
                    ),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .when_else(
                        self.busy,
                        |d| {
                            d.child(
                                Button::new("script-stop")
                                    .label(tr("停止"))
                                    .disabled(self.session.is_none() || self.stopping)
                                    .on_click(cx.listener(|s, _, w, cx| s.stop(w, cx))),
                            )
                        },
                        |d| {
                            d.child(
                                Button::new("script-start")
                                    .primary()
                                    .label(tr("开始"))
                                    .disabled(self.path.is_none())
                                    .on_click(cx.listener(|s, _, w, cx| s.start(w, cx))),
                            )
                        },
                    )
                    .child(
                        Button::new("script-close")
                            .label(tr("关闭"))
                            .disabled(self.busy)
                            .on_click(cx.listener(Self::close)),
                    ),
            )
    }
}
