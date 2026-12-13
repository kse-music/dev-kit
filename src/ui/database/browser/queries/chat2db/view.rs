use super::*;

impl DatabaseView<'_> {
    pub(in crate::ui::database::browser::queries) fn chat2db_sidebar(
        &self,
        connection: &DatabaseConnection,
        query: usize,
        chat: &Sidebar,
        p: Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let target = Target::new(connection, query).expect("Chat2DB belongs to a supported query");
        let ready = target.ready(connection);
        let pending = chat.pending.is_some();
        let can_execute = ready && !connection.query_tabs[&query].working();
        let top = div()
            .h(px(33.))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(p.border)
            .bg(p.background)
            .child(
                div()
                    .flex_1()
                    .text_size(ui_px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Chat2DB"),
            )
            .when(!chat.turns.is_empty(), |row| {
                let target = target.clone();
                row.child(
                    Button::new("chat2db-reset")
                        .small()
                        .ghost()
                        .disabled(pending)
                        .label(tr("新对话"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(chat) =
                                target.active_sidebar(&mut this.database, this.workspace.module)
                                && chat.pending.is_none()
                            {
                                chat.reset_conversation();
                                cx.notify();
                            }
                        })),
                )
            })
            .child(
                Button::new("chat2db-close")
                    .small()
                    .ghost()
                    .label(tr("收起"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_chat2db(query, window, cx)
                    })),
            );

        let elasticsearch = target.kind == DriverKind::Elasticsearch;
        let scope = if elasticsearch {
            connection.profile.name.clone()
        } else {
            target.schema.as_ref().map_or_else(
                || target.database.clone(),
                |schema| format!("{}.{}", target.database, schema),
            )
        };
        let context = div()
            .id("chat2db-scope")
            .test_support()
            .flex_none()
            .p_2()
            .border_b_1()
            .border_color(p.border)
            .text_size(ui_px(11.))
            .text_color(p.muted)
            .text_ellipsis()
            .child(if ready {
                scope
            } else if elasticsearch {
                tr("请先打开 Elasticsearch 连接").to_owned()
            } else {
                tr("请先连接并选择数据库").to_owned()
            });

        let action_target = target.clone();
        let action = if pending {
            Button::new("chat2db-cancel")
                .small()
                .label(tr("取消"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(chat) =
                        action_target.active_sidebar(&mut this.database, this.workspace.module)
                    {
                        chat.cancel();
                        cx.notify();
                    }
                }))
        } else {
            Button::new("chat2db-send")
                .small()
                .primary()
                .label(tr("发送"))
                .tooltip(tr("Enter 发送 · Shift+Enter 换行"))
                .disabled(!ready || !chat.send_ready())
                .on_click(cx.listener(move |this, _, window, cx| {
                    action_target.send(
                        &mut this.database,
                        this.workspace.module,
                        &this.workspace.models.remote,
                        window,
                        cx,
                    )
                }))
        };
        let footer = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_t_1()
            .border_color(p.border)
            .child(
                div().id("chat2db-question").test_support().child(
                    Textarea::new(&chat.question)
                        .aria_label(tr("查询问题"))
                        .disabled(!ready)
                        .small()
                        .w_full(),
                ),
            )
            .when_some(chat.status.as_ref(), |footer, (message, error)| {
                footer.child(
                    div()
                        .id("chat2db-status")
                        .test_support()
                        .text_size(ui_px(11.))
                        .text_color(if *error {
                            cx.global::<Theme>().colors.danger
                        } else {
                            p.muted
                        })
                        .child(tr(message).to_owned()),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(self.chat2db_model(chat, &target, cx))
                    .child(action.flex_none()),
            );
        div()
            .id("query-chat2db")
            .test_support()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(p.border)
            .bg(p.panel)
            .on_action(cx.listener({
                let target = target.clone();
                move |this, _: &RunTool, window, cx| {
                    target.send(
                        &mut this.database,
                        this.workspace.module,
                        &this.workspace.models.remote,
                        window,
                        cx,
                    )
                }
            }))
            .child(top)
            .child(context)
            .child(
                div()
                    .id("chat2db-conversation")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&chat.scroll)
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .text_size(ui_px(12.))
                    .when(chat.turns.is_empty(), |thread| {
                        thread.child(
                            div()
                                .text_color(p.muted)
                                .child(tr("选择已注册模型，然后输入查询问题。")),
                        )
                    })
                    .children(
                        chat.turns.iter().enumerate().map(|(i, turn)| {
                            self.chat2db_turn(i, turn, &target, can_execute, p, cx)
                        }),
                    ),
            )
            .child(footer)
            .into_any_element()
    }

    fn chat2db_model(
        &self,
        chat: &Sidebar,
        target: &Target,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        if !self.has_models {
            return Button::new("chat2db-manage-models")
                .small()
                .label(tr("模型管理"))
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_remote_model_settings(window, cx)),
                )
                .into_any_element();
        }
        let owner = cx.entity().downgrade();
        let target = target.clone();
        let selected = chat.model.as_ref().map(|model| model.id.clone());
        Button::new("chat2db-model")
            .small()
            .min_w_0()
            .label(
                chat.model
                    .as_ref()
                    .map_or_else(|| tr("选择模型").to_owned(), |model| model.name.clone()),
            )
            .tooltip(chat.model.as_ref().map_or_else(
                || tr("更改模型会开始新对话").to_owned(),
                |model| format!("{} · {}", model.config.base_url, tr("更改模型会开始新对话")),
            ))
            .disabled(chat.pending.is_some())
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, cx| {
                let Some(view) = owner.upgrade() else {
                    return menu;
                };
                menu = menu.min_w(px(190.)).scrollable(true);
                for model in &view.read(cx).workspace.models.remote {
                    let on_click = owner.clone();
                    let id = model.id.clone();
                    let target = target.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("{} · {}", model.name, model.config.model))
                            .checked(selected.as_ref() == Some(&id))
                            .on_click(move |_, _, cx| {
                                let _ = on_click.update(cx, |view, cx| {
                                    view.choose_chat2db_model(&target, &id, cx)
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn chat2db_turn(
        &self,
        index: usize,
        turn: &ChatTurn,
        target: &Target,
        can_execute: bool,
        p: Palette,
        cx: &mut Context<Workbench>,
    ) -> Div {
        let question = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .max_w(relative(0.84))
                    .group("chat2db-question")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("你"))),
                    )
                    .child(
                        div()
                            .id(("chat2db-sent-question", index))
                            .test_support()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(p.tint)
                            .child(turn.question.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .invisible()
                            .group_hover("chat2db-question", |style| style.visible())
                            .child(chat_copy(
                                ("chat2db-copy-question", index),
                                "复制问题",
                                &turn.question,
                            )),
                    ),
            )
            .child(chat_avatar(
                ("chat2db-user-avatar", index),
                assets::IconName::User,
                p.tint,
                p.accent,
            ));

        let target = target.clone();
        let (language, waiting, copy) = match target.kind {
            DriverKind::Mongodb => ("MongoDB", "正在生成 MongoDB 命令…", "复制命令"),
            DriverKind::Redis => ("Redis", "正在生成 Redis 命令…", "复制命令"),
            DriverKind::Elasticsearch => {
                ("Elasticsearch", "正在生成 Elasticsearch 请求…", "复制请求")
            }
            _ => ("SQL", "正在生成 SQL…", "复制 SQL"),
        };
        let answer = div().flex().flex_col().flex_1().min_w_0().gap_1().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Chat2DB"))
                .when_some(
                    match &turn.reply {
                        Reply::Answered { elapsed, .. } => Some(*elapsed),
                        _ => None,
                    },
                    |row, elapsed| {
                        let label = response_duration(elapsed);
                        row.child(
                            div()
                                .id(("chat2db-reply-duration", index))
                                .test_support()
                                .text_size(ui_px(11.))
                                .text_color(p.muted)
                                .aria_label(label.clone())
                                .child(label),
                        )
                    },
                ),
        );
        let answer = match &turn.reply {
            Reply::Waiting => answer.child(
                div()
                    .id(("chat2db-waiting", index))
                    .test_support()
                    .text_color(p.muted)
                    .child(tr(waiting)),
            ),
            Reply::Cancelled => {
                answer.child(div().text_color(p.muted).child(tr("已取消 Chat2DB 请求")))
            }
            Reply::Failed(error) => answer.child(
                div()
                    .text_color(cx.global::<Theme>().colors.danger)
                    .child(tr(error).to_owned()),
            ),
            Reply::Answered { answer: reply, .. } => answer
                .when(!reply.message.is_empty(), |answer| {
                    answer.child(div().child(reply.message.clone()))
                })
                .when_some(reply.command.as_ref(), |answer, command| {
                    answer.child(
                        div()
                            .flex()
                            .flex_col()
                            .border_1()
                            .border_color(p.border)
                            .rounded_md()
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .items_center()
                                    .px_2()
                                    .py_1()
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(language))
                                    .child(chat_copy(("chat2db-copy-sql", index), copy, command)),
                            )
                            .child(
                                div()
                                    .id(("chat2db-sql", index))
                                    .test_support()
                                    .min_w_0()
                                    .p_2()
                                    .border_y_1()
                                    .border_color(p.border)
                                    .bg(p.soft)
                                    .font_family("monospace")
                                    .child(command.clone()),
                            )
                            .child(
                                div().flex().justify_end().p_1().child(
                                    Button::new(("chat2db-execute", index))
                                        .small()
                                        .primary()
                                        .label(tr("执行"))
                                        .icon(
                                            action_icon(assets::IconName::Play, can_execute)
                                                .size(px(13.)),
                                        )
                                        .disabled(!can_execute)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.execute_chat2db_command(&target, index, window, cx)
                                        })),
                                ),
                            ),
                    )
                }),
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .child(chat_time(index, turn.sent_at, p))
            .child(question)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(chat_avatar(
                        ("chat2db-assistant-avatar", index),
                        assets::IconName::Bot,
                        p.soft,
                        p.accent,
                    ))
                    .child(answer),
            )
    }
}

fn chat_copy(id: (&'static str, usize), label: &'static str, text: &str) -> Button {
    let text = text.to_owned();
    Button::new(id)
        .small()
        .ghost()
        .icon(action_icon(assets::IconName::Copy, true).size(px(13.)))
        .tooltip(tr(label))
        .accessibility_label(tr(label))
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

fn chat_avatar(
    id: (&'static str, usize),
    icon: assets::IconName,
    bg: Hsla,
    color: Hsla,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .flex_none()
        .size(px(25.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(bg)
        .child(Icon::new(icon).size(px(15.)).text_color(color))
}

fn chat_time(index: usize, at: DateTime<Utc>, p: Palette) -> impl IntoElement {
    let text = at
        .with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    div().flex().justify_center().child(
        div()
            .id(("chat2db-sent-at", index))
            .test_support()
            .text_size(ui_px(11.))
            .text_color(p.muted)
            .aria_label(text.clone())
            .child(text),
    )
}

fn response_duration(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    match seconds {
        0 => tr("用时不到 1 秒").to_owned(),
        1..=59 => tr("用时 {seconds}秒").replace("{seconds}", &seconds.to_string()),
        _ => tr("用时 {minutes}分钟 {seconds}秒")
            .replace("{minutes}", &(seconds / 60).to_string())
            .replace("{seconds}", &(seconds % 60).to_string()),
    }
}
