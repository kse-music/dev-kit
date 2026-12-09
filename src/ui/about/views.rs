use super::*;
use gpui_kit::component::{WindowExt, checkbox::Checkbox, progress::Progress};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};

pub(super) fn release_notes_html(source: &str) -> String {
    let source = &source[..source.floor_char_boundary(MAX_RELEASE_NOTES)];
    let events = Parser::new_ext(
        source,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    )
    .filter_map(|event| match event {
        Event::Html(text) | Event::InlineHtml(text) => Some(Event::Text(text)),
        Event::Start(Tag::Image { .. }) | Event::End(TagEnd::Image) => None,
        _ => Some(event),
    });
    let mut rendered = String::new();
    html::push_html(&mut rendered, events);
    ammonia::Builder::default()
        .url_schemes(["http", "https"].into_iter().collect())
        .clean(&rendered)
        .to_string()
}

fn beijing_time(time: chrono::DateTime<chrono::Utc>) -> String {
    time.with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

impl Workbench {
    pub(in crate::ui) fn about_settings(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        static LOGO: std::sync::LazyLock<Arc<Image>> = std::sync::LazyLock::new(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Ico,
                include_bytes!("../../../assets/devkit.ico").to_vec(),
            ))
        });
        let build_time = env!("DEVKIT_BUILD_TIMESTAMP")
            .parse()
            .ok()
            .and_then(|time| chrono::DateTime::from_timestamp(time, 0));
        settings_cards()
            .child(
                settings_card(p)
                    .child(
                        div().flex().items_center().gap_3()
                            .child(img(LOGO.clone()).size(px(48.)).flex_none())
                            .child(div().flex().flex_col().gap_1()
                                .child(settings_card_title("DevKit"))
                                .child(div().text_color(p.muted).child(tr("本地优先的开发者桌面工作台，提供数据处理、文档预览、数据库管理和 API 调试。")))),
                    )
                    .child(
                        div().flex().flex_wrap().gap_x_6().gap_y_2().border_t_1().border_color(p.border).pt_3()
                            .child(about_detail("settings-about-version", "应用版本", format!("v{APP_VERSION}"), p))
                            .when_some(build_time, |row, time| {
                                row.child(about_detail("settings-about-build-time", "构建时间（北京时间）", beijing_time(time), p))
                            }),
                    ),
            )
            .child(self.release_settings_card(p, cx))
            .into_any_element()
    }

    fn release_settings_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let installed = self.release_settings.executable.is_some();
        let preferences = &self.release_settings.preferences;
        let checking = matches!(self.release_check, ReleaseCheck::Checking { .. });
        let downloading = matches!(self.release_install, ReleaseInstall::Downloading { .. });
        let ready = matches!(self.release_install, ReleaseInstall::Ready { .. });
        let candidate = match &self.release_check {
            ReleaseCheck::Finished(ReleaseStatus::Available {
                tag,
                version,
                notes,
                installer,
            }) => Some((tag, version, notes, installed && installer.is_some())),
            _ => None,
        };
        let can_install = candidate.is_some_and(|(_, _, _, available)| available);
        let feedback = match &self.release_check {
            ReleaseCheck::Finished(ReleaseStatus::Unpublished) => {
                Some((tr("尚无公开的正式版本。").into(), false))
            }
            ReleaseCheck::Finished(ReleaseStatus::UpToDate) => {
                Some((tr("当前已是最新版本。").into(), false))
            }
            ReleaseCheck::Failed(message) => {
                Some((format!("{} ({message})", tr("检查更新失败")), true))
            }
            _ => None,
        };
        settings_card(p)
            .child(settings_card_title(tr("软件更新")))
            .when(installed, |card| {
                let last_checked = preferences
                    .last_checked_at
                    .map_or_else(|| tr("尚未检查").into(), beijing_time);
                card.child(
                    div()
                        .text_color(p.muted)
                        .child(format!("{} {last_checked}", tr("上次成功检查"))),
                )
                .child(
                    Checkbox::new("settings-about-auto-check")
                        .label(tr("自动检查更新"))
                        .checked(preferences.auto_check)
                        .disabled(checking || downloading)
                        .on_change(cx.listener(|this, enabled, _, cx| {
                            let mut preferences = this.release_settings.preferences.clone();
                            preferences.auto_check = *enabled;
                            this.save_update_preferences(preferences);
                            cx.notify();
                        })),
                )
            })
            .when(!installed, |card| {
                card.child(
                    div()
                        .text_color(p.muted)
                        .child(tr("应用内安装更新仅支持 Windows x64 安装版。")),
                )
            })
            .when_some(self.release_settings.error, |card, error| {
                card.child(div().text_color(Theme::global(cx).danger).child(tr(error)))
            })
            .when_some(candidate, |card, (_, version, notes, _)| {
                card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .rounded_md()
                        .border_1()
                        .border_color(p.border)
                        .p_3()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{} v{version}", tr("发现新版本"))),
                        )
                        .child(release_notes("settings-about-update-notes", notes, p)),
                )
            })
            .when_some(feedback, |card, (message, error)| {
                card.child(update_status(
                    "settings-about-update-status",
                    message,
                    if error {
                        Theme::global(cx).danger
                    } else {
                        p.muted
                    },
                ))
            })
            .children(self.install_feedback(false, p, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("settings-about-check")
                            .small()
                            .when(!can_install, |button| button.primary())
                            .icon(Icon::new(assets::IconName::RefreshCw))
                            .label(tr(if checking {
                                "检查中…"
                            } else {
                                "检查更新"
                            }))
                            .disabled(checking || downloading || ready)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.check_for_release(false, window, cx)
                            })),
                    )
                    .when(can_install && !downloading, |row| {
                        row.child(self.update_action("settings-about-install", cx))
                    })
                    .when(checking || downloading, |row| {
                        row.child(
                            Button::new(if checking {
                                "settings-about-cancel-check"
                            } else {
                                "settings-about-cancel-download"
                            })
                            .small()
                            .label(tr("取消"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.cancel_release(window, cx)),
                            ),
                        )
                    })
                    .child(release_link(
                        "settings-about-releases",
                        "发布记录",
                        RELEASES_PAGE.into(),
                    ))
                    .when_some(candidate, |row, (tag, _, _, _)| {
                        row.child(release_link(
                            "settings-about-latest-release",
                            "查看新版本",
                            format!("{RELEASES_PAGE}/tag/{tag}"),
                        ))
                    }),
            )
    }

    fn install_feedback(&self, notice: bool, p: Palette, cx: &App) -> Option<AnyElement> {
        let status = if notice {
            "update-notice-status"
        } else {
            "settings-about-install-status"
        };
        let accent = p.accent;
        Some(match &self.release_install {
            ReleaseInstall::Idle => return None,
            ReleaseInstall::Downloading { percent, .. } => {
                let label = format!("{} {percent}%", tr("已下载"));
                let progress_label = if *percent == 100 {
                    "正在校验更新包…"
                } else {
                    "正在下载更新…"
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        Progress::new(if notice {
                            "update-notice-progress"
                        } else {
                            "settings-about-progress"
                        })
                        .color(accent)
                        .value(f32::from(*percent))
                        .accessibility_label(tr("更新下载进度")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(update_status(status, tr(progress_label), p.muted))
                            .child(update_status(
                                if notice {
                                    "update-notice-percent"
                                } else {
                                    "settings-about-percent"
                                },
                                label,
                                accent,
                            )),
                    )
                    .into_any_element()
            }
            ReleaseInstall::Ready { feedback, .. } => if feedback.is_empty() {
                update_status(status, tr("更新包已校验，可以安装并重启。"), accent)
            } else {
                update_status(status, tr(feedback), Theme::global(cx).danger)
            }
            .into_any_element(),
            ReleaseInstall::Failed => update_status(
                status,
                tr("下载或校验安装包失败。请重试，或从发布页手动下载并安装。"),
                Theme::global(cx).danger,
            )
            .into_any_element(),
        })
    }

    fn update_action(&self, id: &'static str, cx: &mut Context<Self>) -> Button {
        let ready = matches!(self.release_install, ReleaseInstall::Ready { .. });
        let downloading = matches!(self.release_install, ReleaseInstall::Downloading { .. });
        let (label, icon) = if ready {
            ("安装并重启", assets::IconName::RotateCw)
        } else if downloading {
            ("正在下载更新…", assets::IconName::Download)
        } else {
            ("下载更新", assets::IconName::Download)
        };
        Button::new(id)
            .small()
            .primary()
            .icon(Icon::new(icon))
            .label(tr(label))
            .disabled(downloading)
            .on_click(cx.listener(move |this, _, window, cx| {
                if ready {
                    this.confirm_release_install(window, cx);
                } else {
                    this.download_release(window, cx);
                }
            }))
    }

    pub(super) fn open_update_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        dialogs::open(
            window,
            cx,
            560.,
            tr("发现新版本"),
            move |dialog, _, cx| {
                let Ok((content, footer)) = view.update(cx, |this, cx| this.update_notice(cx))
                else {
                    return dialog;
                };
                dialog
                    .overlay_closable(false)
                    .on_ok(|_, _, _| false)
                    .child(content)
                    .footer(footer)
            },
        );
    }

    fn update_notice(&self, cx: &mut Context<Self>) -> (Div, Div) {
        let p = Palette::new(self.workspace.dark);
        let mut content = dialogs::body();
        let mut footer = dialogs::footer(cx);
        if let ReleaseCheck::Finished(ReleaseStatus::Available {
            tag,
            version,
            notes,
            ..
        }) = &self.release_check
        {
            let versions = format!(
                "{} v{APP_VERSION} → {} v{version}",
                tr("当前版本"),
                tr("新版本")
            );
            content = content
                .child(
                    div()
                        .text_color(p.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(versions),
                )
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("更新内容")),
                )
                .child(release_notes("update-notice-notes", notes, p))
                .children(self.install_feedback(true, p, cx));
            footer = footer
                .when(
                    matches!(self.release_install, ReleaseInstall::Downloading { .. }),
                    |row| {
                        row.child(
                            dialogs::button("update-notice-cancel")
                                .label(tr("取消"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cancel_release(window, cx)
                                })),
                        )
                    },
                )
                .when(
                    matches!(
                        self.release_install,
                        ReleaseInstall::Idle | ReleaseInstall::Failed
                    ),
                    |row| {
                        let tag = tag.clone();
                        row.child(
                            dialogs::button("update-notice-ignore")
                                .ghost()
                                .label(tr("忽略此版本"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut preferences = this.release_settings.preferences.clone();
                                    preferences.ignored_version = Some(tag.clone());
                                    if this.save_update_preferences(preferences) {
                                        window.close_dialog(cx);
                                    } else {
                                        window.refresh();
                                        cx.notify();
                                    }
                                })),
                        )
                    },
                );
        }
        content = content.when_some(self.release_settings.error, |body, error| {
            body.child(div().text_color(Theme::global(cx).danger).child(tr(error)))
        });
        footer = footer
            .child(
                dialogs::button("update-notice-later")
                    .label(tr("稍后"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(self.update_action("update-notice-action", cx).h(px(32.)));
        (content, footer)
    }
}

fn update_status(id: &'static str, text: impl Into<SharedString>, color: Hsla) -> impl IntoElement {
    let text = text.into();
    div()
        .id(id)
        .aria_label(text.clone())
        .test_support()
        .text_color(color)
        .child(text)
}

fn release_notes(id: &'static str, notes: &str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .max_h(px(200.))
        .overflow_y_scroll()
        .text_color(p.text)
        .when(notes.trim().is_empty(), |body| {
            body.child(tr("此版本未提供更新说明。"))
        })
        .when(!notes.trim().is_empty(), |body| {
            body.child(
                TextView::html(format!("{id}-body"), notes.to_owned()).on_link_click(
                    |link, _, _, cx| {
                        if url::Url::parse(link.as_ref())
                            .is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
                        {
                            cx.open_url(link.as_ref());
                        }
                    },
                ),
            )
        })
}

fn about_detail(id: &'static str, label: &'static str, value: String, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(ui_px(12.))
                .text_color(p.muted)
                .child(tr(label)),
        )
        .child(
            div()
                .id(id)
                .aria_label(value.clone())
                .test_support()
                .font_weight(FontWeight::MEDIUM)
                .child(value),
        )
}

fn release_link(id: &'static str, label: &'static str, url: String) -> Button {
    Button::new(id)
        .small()
        .icon(Icon::new(assets::IconName::ArrowUpRight))
        .label(tr(label))
        .on_click(move |_, _, cx| cx.open_url(&url))
}
