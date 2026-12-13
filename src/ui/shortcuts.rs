use super::*;
use devkit::preferences::ShortcutError;
use gpui_kit::component::kbd::Kbd;

#[cfg(test)]
mod tests;

// GPUI can clear the whole keymap. Mark our group so replacing it keeps the
// component library's input, menu and dialog bindings in their original order.
const WORKBENCH_KEYS: KeyBindingMetaIndex = KeyBindingMetaIndex(1);

pub(super) fn bind_keys(shortcuts: &Shortcuts, cx: &mut App) {
    let mut bindings: Vec<_> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|binding| binding.meta() != Some(WORKBENCH_KEYS))
        .cloned()
        .collect();
    let mut bind = |shortcut, action: &dyn Action, contexts: &[&str]| {
        for context in contexts {
            let predicate = KeyBindingContextPredicate::parse(context).expect("static key context");
            let binding = KeyBinding::load(
                shortcuts.key(shortcut),
                action.boxed_clone(),
                Some(Rc::new(predicate)),
                false,
                None,
                cx,
            )
            .expect("validated shortcut");
            bindings.push(binding.with_meta(WORKBENCH_KEYS));
        }
    };
    // Override input actions at the focused editor's depth, as for the defaults.
    let workbench = &["DevKit", "DevKit > Input"];
    bind(Shortcut::Run, &RunTool, workbench);
    bind(Shortcut::Close, &CloseOverlay, workbench);
    bind(Shortcut::Theme, &SwitchTheme, workbench);
    bind(
        Shortcut::Rename,
        &RenameDatabaseTable,
        &["DatabaseTableBrowser"],
    );
    bind(
        Shortcut::Delete,
        &DeleteDatabaseTable,
        &["DatabaseTableBrowser"],
    );
    bind(Shortcut::Rename, &RenameDatabaseGroup, &["DatabaseFolder"]);
    bind(Shortcut::Delete, &DeleteDatabaseGroup, &["DatabaseFolder"]);
    bind(
        Shortcut::Delete,
        &DeleteDatabaseConnection,
        &["DatabaseConnection"],
    );
    bind(Shortcut::Refresh, &RefreshDatabase, &["DatabaseWorkspace"]);
    bind(
        Shortcut::SaveQuery,
        &SaveDatabaseQuery,
        &[
            "DatabaseQuery",
            "DatabaseQuery > Input",
            "MongoCollectionDesigner",
            "MongoCollectionDesigner > Input",
        ],
    );
    bind(
        Shortcut::NextCell,
        &NextDatabaseInlineCell,
        &["DatabaseInlineCell > Input"],
    );
    bind(
        Shortcut::PreviousCell,
        &PreviousDatabaseInlineCell,
        &["DatabaseInlineCell > Input"],
    );
    bindings.extend(api::header_hint_bindings().map(|binding| binding.with_meta(WORKBENCH_KEYS)));
    bindings.extend(
        database::sql_completion_bindings().map(|binding| binding.with_meta(WORKBENCH_KEYS)),
    );
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
}

pub(super) struct Recorder {
    action: Shortcut,
    focus: FocusHandle,
    pressed: Option<Keystroke>,
    _capture: Subscription,
    _blur: Subscription,
}

pub(super) fn label(shortcuts: &Shortcuts, action: Shortcut) -> String {
    let stroke = Keystroke::parse_with_os(shortcuts.key(action), OperatingSystem::Unknown)
        .expect("validated shortcut");
    Kbd::format(&stroke)
}

impl Workbench {
    fn record_shortcut(&mut self, action: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.shortcut_error = None;
        if self
            .settings
            .shortcut_recorder
            .take()
            .is_some_and(|r| r.action == action)
        {
            self.focus.focus(window, cx);
            cx.notify();
            return;
        }
        let focus = cx.focus_handle();
        let capture = cx.listener(|this, event: &KeystrokeEvent, window, cx| {
            let Some(recorder) = &mut this.settings.shortcut_recorder else {
                return;
            };
            if !recorder.focus.is_focused(window) {
                return;
            }
            let stroke = &event.keystroke;
            cx.stop_propagation();
            window.prevent_default();
            if stroke.key == "tab"
                && !matches!(recorder.action, Shortcut::NextCell | Shortcut::PreviousCell)
                && !(stroke.modifiers.control || stroke.modifiers.alt || stroke.modifiers.platform)
            {
                this.settings.shortcut_recorder = None;
                this.settings.shortcut_error = None;
                if stroke.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                cx.notify();
                return;
            }
            if stroke.key == "escape"
                && !stroke.modifiers.modified()
                && recorder.action != Shortcut::Close
            {
                this.settings.shortcut_recorder = None;
                this.settings.shortcut_error = None;
                this.focus.focus(window, cx);
                cx.notify();
            } else if !stroke.is_modifier_key() && recorder.pressed.is_none() {
                recorder.pressed = Some(stroke.clone());
            }
        });
        let blur = cx.on_blur(&focus, window, |this, _, cx| {
            this.settings.shortcut_recorder = None;
            this.settings.shortcut_error = None;
            cx.notify();
        });
        focus.focus(window, cx);
        self.settings.shortcut_recorder = Some(Recorder {
            action,
            focus,
            pressed: None,
            _capture: cx.intercept_keystrokes(capture),
            _blur: blur,
        });
        cx.notify();
    }

    fn finish_shortcut(&mut self, event: &KeyUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(recorder) = &mut self.settings.shortcut_recorder else {
            return;
        };
        if event.keystroke.is_modifier_key() || !recorder.focus.is_focused(window) {
            return;
        }
        // Use the modifiers from key-down and consume repeats until release.
        let Some(stroke) = recorder.pressed.take() else {
            return;
        };
        window.prevent_default();
        cx.stop_propagation();
        let mut shortcuts = self.workspace.shortcuts.clone();
        match shortcuts.set(recorder.action, &stroke) {
            Ok(()) => self.save_shortcuts(shortcuts, window, cx),
            Err(error) => {
                let message = match error {
                    ShortcutError::Conflict(other) => {
                        tr("该按键已用于「{action}」。").replace("{action}", tr(other.label()))
                    }
                    ShortcutError::Invalid => tr(
                        "请使用 F1–F24 或带 Ctrl、Alt、Command／Win 的组合，并避开常用文本编辑键。",
                    )
                    .into(),
                };
                self.settings.shortcut_error = Some(message);
                cx.notify();
            }
        }
    }

    pub(super) fn save_shortcuts(
        &mut self,
        shortcuts: Shortcuts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.shortcut_error = None;
        if shortcuts != self.workspace.shortcuts {
            let mut snapshot = self.workspace_snapshot();
            snapshot.shortcuts = shortcuts;
            self.save_workspace(
                snapshot,
                WorkspaceWrite::Modal,
                window,
                cx,
                |this, result, window, cx| {
                    match result {
                        Ok(saved) => this.workspace.shortcuts = saved.shortcuts,
                        Err(error) => {
                            this.settings.shortcut_error =
                                Some(format!("{} · {error:#}", tr("保存快捷键失败")));
                            return;
                        }
                    }
                    bind_keys(&this.workspace.shortcuts, cx);
                    this.finish_shortcut_recording(window, cx);
                },
            );
            return;
        }
        self.finish_shortcut_recording(window, cx);
    }

    fn finish_shortcut_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.shortcut_recorder.take().is_some() {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }
}

impl settings::SettingsState {
    pub(super) fn shortcut_settings(
        &self,
        shortcuts: &Shortcuts,
        p: Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let feedback = || {
            self.shortcut_error.as_ref().map(|message| {
                div()
                    .id("shortcut-feedback")
                    .test_support()
                    .aria_label(message.clone())
                    .text_size(ui_px(12.))
                    .text_color(cx.global::<Theme>().colors.danger)
                    .child(message.clone())
            })
        };
        let field = |action: Shortcut| {
            let recording = self
                .shortcut_recorder
                .as_ref()
                .filter(|r| r.action == action);
            let key = label(shortcuts, action);
            let label = tr(action.label());
            div()
                .flex_1()
                .flex_basis(ui_px(318.))
                .min_w_0()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(label)
                        .when(recording.is_some(), |field| field.children(feedback())),
                )
                .child(
                    Button::new(("settings-shortcut", action as usize))
                        .small()
                        .flex_none()
                        .w(ui_px(180.))
                        .h(ui_px(36.))
                        .font_family(cx.global::<Theme>().mono_font_family.clone())
                        .selected(recording.is_some())
                        .accessibility_label(format!("{label} · {key}"))
                        .tooltip(key.clone())
                        .when_some(recording, |button, r| button.track_focus(&r.focus))
                        .label(if recording.is_some() {
                            tr("请按新快捷键…").to_owned()
                        } else {
                            key
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.record_shortcut(action, window, cx)
                        })),
                )
        };
        let section = |card: Div, id: &'static str, actions: &[Shortcut]| {
            card.id(id)
                .test_support()
                .children(actions.chunks(2).map(|pair| {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x_6()
                        .gap_y_4()
                        .children(pair.iter().copied().map(&field))
                }))
        };
        let workbench = settings_card(p)
            .child(settings_card_title(tr("工作台快捷键")))
            .child(div().text_color(p.muted).child(tr(
                "点击按键后按下新组合，修改会自动保存。再次点击可取消录入。",
            )))
            .when(self.shortcut_recorder.is_none(), |panel| {
                panel.children(feedback())
            });
        settings_cards()
            .capture_key_up(cx.listener(Workbench::finish_shortcut))
            .child(section(
                workbench,
                "settings-workbench-shortcuts",
                &[Shortcut::Run, Shortcut::Theme, Shortcut::Close],
            ))
            .child(section(
                settings_card(p).child(settings_card_title(tr("数据库快捷键"))),
                "settings-database-shortcuts",
                &[
                    Shortcut::SaveQuery,
                    Shortcut::Rename,
                    Shortcut::Refresh,
                    Shortcut::Delete,
                    Shortcut::NextCell,
                    Shortcut::PreviousCell,
                ],
            ))
            .into_any_element()
    }
}
