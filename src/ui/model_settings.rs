use super::*;
use anyhow::{Context as _, Result};
use devkit::models::{
    ModelCatalog, RemoteConfig, RemoteEdit, RemoteModel, TestReceipt,
    local::{Authorization, Source, Status},
};
use std::{cmp::Reverse, future::Future};
use zeroize::Zeroizing;

type Feedback = (String, bool);

pub(super) struct ModelSettings {
    local_tab: bool,
    search: Entity<InputState>,
    _search_subscription: Subscription,
    form: Option<ModelForm>,
    feedback: Option<Feedback>,
    local_statuses: [Option<Result<Status, String>>; 2],
    refreshing: bool,
    installing: Option<Source>,
    install_cancel: Option<oneshot::Sender<()>>,
}

#[cfg(test)]
mod tests {
    use crate::ui::{Module, SettingsCategory, Workspace, test_support::Harness};
    use gpui_kit::{TestAppContext, test::TestWindowExt};

    #[gpui_kit::test]
    fn model_registration_keeps_credentials_masked_and_requires_a_test(cx: &mut TestAppContext) {
        let h = Harness::with_workspace(cx, Workspace::default());
        h.click(cx, ("module", Module::Settings as usize));
        h.click(cx, ("settings-category", SettingsCategory::Models as usize));
        h.click(cx, "models-register");
        h.update(cx, |view, window, cx| {
            let form = view.settings.models.form.as_ref().unwrap();
            assert_eq!(form.context.read(cx).value(), "256000");
            assert_eq!(form.output.read(cx).value(), "8192");
            assert!(form.key.read(cx).presentation().is_masked());
            assert!(window.try_find("model-allow-http").is_none());
            assert_eq!(window.find("model-save").disabled(), Some(true));
            assert!(view.store.load().unwrap().models.remote.is_empty());
        });
        h.click(cx, "model-cancel");
        h.click(cx, ("models-tab", 1usize));
        h.update(cx, |view, window, _| {
            assert!(view.settings.models.form.is_none());
            assert!(view.settings.models.local_tab);
            assert!(window.find(("cli-setup", 0usize)).visible());
            assert!(window.find(("cli-setup", 1usize)).visible());
        });
    }
}

struct ModelForm {
    ticket: uuid::Uuid,
    previous: Option<RemoteModel>,
    name: Entity<InputState>,
    url: Entity<InputState>,
    identifier: Entity<InputState>,
    key: Entity<InputState>,
    context: Entity<InputState>,
    output: Entity<InputState>,
    clear_key: bool,
    feedback: Option<Feedback>,
    receipt: Option<TestReceipt>,
    testing: Option<oneshot::Sender<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ModelSettings {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索模型 ID、名称或连接地址")));
        let subscription = cx.observe(&search, |_, _, cx| cx.notify());
        Self {
            local_tab: false,
            search,
            _search_subscription: subscription,
            form: None,
            feedback: None,
            local_statuses: [None, None],
            refreshing: false,
            installing: None,
            install_cancel: None,
        }
    }
}

fn input(value: String, window: &mut Window, cx: &mut Context<Workbench>) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).default_value(value))
}

impl ModelForm {
    fn new(
        previous: Option<RemoteModel>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let name = previous
            .as_ref()
            .map(|model| model.name.clone())
            .unwrap_or_default();
        let config = previous
            .as_ref()
            .map(|model| model.config.clone())
            .unwrap_or_default();
        let key = input(String::new(), window, cx);
        key.update(cx, |state, cx| state.set_masked(true, window, cx));
        let mut form = Self {
            ticket: uuid::Uuid::new_v4(),
            previous,
            name: input(name, window, cx),
            url: input(config.base_url, window, cx),
            identifier: input(config.model, window, cx),
            key,
            context: input(config.context_tokens.to_string(), window, cx),
            output: input(config.output_tokens.to_string(), window, cx),
            clear_key: false,
            feedback: None,
            receipt: None,
            testing: None,
            _subscriptions: Vec::new(),
        };
        let ticket = form.ticket;
        for field in [
            &form.url,
            &form.identifier,
            &form.key,
            &form.context,
            &form.output,
        ] {
            form._subscriptions.push(cx.subscribe_in(
                field,
                window,
                move |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change)
                        && let Some(form) = this
                            .settings
                            .models
                            .form
                            .as_mut()
                            .filter(|form| form.ticket == ticket)
                    {
                        form.receipt = None;
                        form.feedback = None;
                        cx.notify();
                    }
                },
            ));
        }
        form
    }

    fn values(&self, cx: &App) -> Result<RemoteEdit> {
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        Ok(RemoteEdit {
            name: read(&self.name),
            config: RemoteConfig {
                base_url: read(&self.url),
                model: read(&self.identifier),
                context_tokens: read(&self.context)
                    .parse()
                    .context("上下文窗口必须是整数")?,
                output_tokens: read(&self.output)
                    .parse()
                    .context("最大输出 Token 必须是整数")?,
            },
            api_key: Zeroizing::new(read(&self.key)),
            clear_key: self.clear_key,
        })
    }
}

fn run_task<T: Send + 'static>(
    task: impl Future<Output = Result<T>> + Send + 'static,
    cx: &App,
) -> Task<Result<T>> {
    cx.background_executor().spawn(async move {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("无法启动模型后台任务")?
            .block_on(task)
    })
}

fn feedback(message: Option<&Feedback>, p: Palette) -> Option<Div> {
    message.map(|(text, error)| {
        div()
            .text_size(ui_px(12.))
            .text_color(if *error {
                rgb(if p.background.l > 0.4 {
                    0x982f36
                } else {
                    0xf39599
                })
                .into()
            } else {
                p.muted
            })
            .child(text.clone())
    })
}

fn field(label: &str, id: &'static str, input: &Entity<InputState>, disabled: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(tr(label).to_owned())
        .child(Input::new(input).id(id).disabled(disabled).w_full())
}

impl Workbench {
    pub(super) fn open_remote_model_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_module(Module::Settings, window, cx);
        self.settings.category = SettingsCategory::Models;
        self.settings.models.local_tab = false;
    }
}

impl ModelSettings {
    pub(super) fn refresh_localization(&mut self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |input, cx| {
            input.set_placeholder(tr("搜索模型 ID、名称或连接地址"), window, cx)
        });
    }
}

impl Workbench {
    fn reload_models(&mut self, cx: &mut Context<Self>) {
        match self.store.load() {
            Ok(workspace) => {
                self.workspace.models = workspace.models;
                self.database
                    .reconcile_chat2db_models(&self.workspace.models.remote);
                self.settings.models.feedback = None;
            }
            Err(error) => self.settings.models.feedback = Some((error.to_string(), true)),
        }
        cx.notify();
    }

    fn change_catalog(
        &mut self,
        change: impl FnOnce(&mut ModelCatalog),
        window: &mut Window,
        cx: &mut Context<Self>,
        finish: impl FnOnce(&mut Self, Result<()>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let mut snapshot = self.workspace_snapshot();
        change(&mut snapshot.models);
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            window,
            cx,
            move |this, result, window, cx| {
                let result = result.map(|saved| {
                    this.workspace.models = saved.models;
                    this.database
                        .reconcile_chat2db_models(&this.workspace.models.remote);
                });
                finish(this, result.context("保存模型配置失败"), window, cx);
            },
        );
    }
}

impl ModelSettings {
    pub(super) fn render(
        &self,
        models: &ModelCatalog,
        saving: bool,
        p: Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        if let Some(form) = &self.form {
            return self.model_form(form, p, cx);
        }
        let controls = settings_card(p)
            .child(
                div().flex().flex_wrap().gap_2().children(
                    [(false, "远程模型"), (true, "本地 CLI")]
                        .into_iter()
                        .map(|(local, name)| {
                            Button::new(("models-tab", usize::from(local)))
                                .label(tr(name))
                                .selected(self.local_tab == local)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.settings.models.local_tab = local;
                                    this.settings.models.feedback = None;
                                    if local
                                        && this
                                            .settings
                                            .models
                                            .local_statuses
                                            .iter()
                                            .all(Option::is_none)
                                    {
                                        this.settings.models.refresh_cli(
                                            this.store.local_tools_directory(),
                                            this.workspace.models.local,
                                            window,
                                            cx,
                                        );
                                    }
                                    cx.notify();
                                }))
                        }),
                ),
            )
            .children(feedback(self.feedback.as_ref(), p));
        if self.local_tab {
            self.local_models(controls, models.local, p, cx)
        } else {
            self.remote_models(controls, &models.remote, saving, p, cx)
        }
    }

    fn remote_models(
        &self,
        controls: Div,
        catalog: &[RemoteModel],
        saving: bool,
        p: Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let search = self.search.read(cx).value().trim().to_lowercase();
        let mut models: Vec<_> = catalog
            .iter()
            .filter(|model| {
                [&model.config.model, &model.name, &model.config.base_url]
                    .into_iter()
                    .any(|field| field.to_lowercase().contains(&search))
            })
            .collect();
        models.sort_by_key(|model| Reverse(model.registered_at));
        let controls = controls
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        Input::new(&self.search)
                            .id("models-search")
                            .flex_1()
                            .min_w(px(140.)),
                    )
                    .child(
                        Button::new("models-refresh")
                            .disabled(saving)
                            .small()
                            .label(tr("刷新"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reload_models(cx);
                            })),
                    )
                    .child(
                        Button::new("models-register")
                            .small()
                            .primary()
                            .label(tr("注册模型"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settings.models.open_model_form(
                                    &this.workspace.models,
                                    None,
                                    window,
                                    cx,
                                )
                            })),
                    ),
            )
            .when(models.is_empty(), |list| {
                list.child(div().text_color(p.muted).child(tr(if catalog.is_empty() {
                    "尚未注册模型"
                } else {
                    "没有匹配的模型"
                })))
            });
        settings_cards()
            .child(controls)
            .children(models.into_iter().enumerate().map(|(index, model)| {
                let id = model.id.clone();
                let delete_id = id.clone();
                let registered = model
                    .registered_at
                    .with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string();
                settings_card(p)
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(settings_card_title(model.name.clone()).text_ellipsis())
                                    .child(
                                        div()
                                            .text_ellipsis()
                                            .text_color(p.muted)
                                            .child(model.config.model.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .gap_2()
                                    .child(
                                        Button::new(("model-edit", index))
                                            .small()
                                            .label(tr("编辑"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.settings.models.open_model_form(
                                                    &this.workspace.models,
                                                    Some(&id),
                                                    window,
                                                    cx,
                                                )
                                            })),
                                    )
                                    .child(
                                        Button::new(("model-delete", index))
                                            .small()
                                            .label(tr("删除"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.delete_model(delete_id.clone(), window, cx)
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_color(p.muted)
                            .text_ellipsis()
                            .child(model.config.base_url.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_x_4()
                            .gap_y_1()
                            .text_size(ui_px(12.))
                            .text_color(p.muted)
                            .child(format!(
                                "{} {}",
                                tr("上下文窗口"),
                                model.config.context_tokens
                            ))
                            .child(format!(
                                "{} {}",
                                tr("最大输出 Token"),
                                model.config.output_tokens
                            ))
                            .child(tr(if model.has_key() {
                                "已配置 Key"
                            } else {
                                "未设置 Key"
                            }))
                            .child(format!("{} {}", tr("注册时间"), registered)),
                    )
            }))
            .into_any_element()
    }

    fn open_model_form(
        &mut self,
        catalog: &ModelCatalog,
        id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let previous = id
            .and_then(|id| catalog.remote.iter().find(|model| model.id == id))
            .cloned();
        if id.is_some() && previous.is_none() {
            return;
        }
        let form = ModelForm::new(previous, window, cx);
        form.name.read(cx).focus_handle(cx).focus(window, cx);
        self.form = Some(form);
        self.feedback = None;
        cx.notify();
    }

    fn model_form(&self, form: &ModelForm, p: Palette, cx: &mut Context<Workbench>) -> AnyElement {
        let testing = form.testing.is_some();
        let has_key = form.previous.as_ref().is_some_and(RemoteModel::has_key);
        let test_valid = form.receipt.as_ref().is_some_and(TestReceipt::valid);
        let needs_test = form
            .values(cx)
            .map(|edit| edit.requires_test(form.previous.as_ref()))
            .unwrap_or(true);
        settings_card(p)
            .id("model-form")
            .test_support()
            .child(settings_card_title(tr(if form.previous.is_some() {
                "编辑模型"
            } else {
                "注册模型"
            })))
            .child(
                div()
                    .text_color(p.muted)
                    .child("OpenAI Chat Completions API"),
            )
            .child(field("模型名称", "model-name", &form.name, testing))
            .child(field(
                "Base URL（含服务要求的 /v1）",
                "model-url",
                &form.url,
                testing,
            ))
            .child(field(
                "模型 ID",
                "model-identifier",
                &form.identifier,
                testing,
            ))
            .child(field(
                if has_key {
                    "API Key（留空保留已有 Key）"
                } else {
                    "API Key"
                },
                "model-key",
                &form.key,
                testing || form.clear_key,
            ))
            .child(div().text_size(ui_px(12.)).text_color(p.muted).child(tr(
                "Key 以明文保存在本地工作区。更换地址时需重新填写或清除。",
            )))
            .when(has_key, |body| {
                body.child(
                    div().flex().child(
                        Button::new("model-clear-key")
                            .small()
                            .disabled(testing)
                            .label(tr("清除已保存的 Key"))
                            .selected(form.clear_key)
                            .toggled(form.clear_key)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(form) = &mut this.settings.models.form {
                                    form.clear_key = !form.clear_key;
                                    form.receipt = None;
                                    form.key
                                        .update(cx, |state, cx| state.set_value("", window, cx));
                                }
                                cx.notify();
                            })),
                    ),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(field("上下文窗口", "model-context", &form.context, testing).flex_1())
                    .child(field("最大输出 Token", "model-output", &form.output, testing).flex_1()),
            )
            .children(feedback(form.feedback.as_ref(), p))
            .when(
                needs_test && !test_valid && !testing && form.feedback.is_none(),
                |form| {
                    form.child(
                        div()
                            .text_color(p.muted)
                            .child(tr("请先测试当前连接配置。")),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("model-test")
                            .small()
                            .label(tr(if testing {
                                "测试中…"
                            } else {
                                "测试连接"
                            }))
                            .disabled(testing)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settings.models.test_model(window, cx)
                            })),
                    )
                    .child(
                        Button::new("model-cancel")
                            .small()
                            .label(tr("取消"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.models.form = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("model-save")
                            .small()
                            .primary()
                            .label(tr("保存模型"))
                            .disabled(testing || (needs_test && !test_valid))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_model(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn test_model(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        if form.testing.is_some() {
            return;
        }
        let edit = match form.values(cx) {
            Ok(value) => value,
            Err(error) => {
                form.feedback = Some((tr(&error.to_string()).into(), true));
                cx.notify();
                return;
            }
        };
        let previous = form.previous.clone();
        let ticket = form.ticket;
        let (cancel, cancelled) = oneshot::channel();
        form.testing = Some(cancel);
        form.receipt = None;
        form.feedback = None;
        let task = run_task(
            async move {
                tokio::select! {
                    result = edit.test(previous.as_ref()) => result,
                    _ = cancelled => anyhow::bail!("模型测试已取消"),
                }
            },
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(form) = this
                    .settings
                    .models
                    .form
                    .as_mut()
                    .filter(|form| form.ticket == ticket)
                {
                    form.testing = None;
                    match result {
                        Ok(receipt) => {
                            form.feedback = Some((
                                format!(
                                    "{} · {} ms",
                                    tr("连接测试通过"),
                                    receipt.elapsed.as_millis()
                                ),
                                false,
                            ));
                            form.receipt = Some(receipt);
                        }
                        Err(error) => form.feedback = Some((tr(&error.to_string()).into(), true)),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Workbench {
    fn save_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saves.moving() {
            return;
        }
        let Some(form) = self.settings.models.form.as_mut() else {
            return;
        };
        if form.testing.is_some() {
            return;
        }
        let result = form
            .values(cx)
            .and_then(|edit| edit.into_model(form.previous.as_ref(), form.receipt.as_ref()));
        let model = match result {
            Ok(model) => model,
            Err(error) => {
                form.feedback = Some((tr(&error.to_string()).into(), true));
                cx.notify();
                return;
            }
        };
        self.change_catalog(
            |catalog| {
                if let Some(previous) = catalog
                    .remote
                    .iter_mut()
                    .find(|previous| previous.id == model.id)
                {
                    *previous = model;
                } else {
                    catalog.remote.push(model);
                }
            },
            window,
            cx,
            |this, result, _, _| match result {
                Ok(()) => {
                    this.settings.models.form = None;
                    this.settings.models.feedback = Some((tr("模型已保存").into(), false));
                }
                Err(error) => {
                    if let Some(form) = &mut this.settings.models.form {
                        form.feedback = Some((tr(&error.to_string()).into(), true));
                    }
                }
            },
        );
    }

    fn delete_model(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self
            .workspace
            .models
            .remote
            .iter()
            .find(|model| model.id == id)
        else {
            return;
        };
        let answer = dialogs::confirm(
            tr("删除模型"),
            format!("{} {}", tr("将删除模型及其保存的 Key"), model.name),
            Some(tr("取消")),
            tr("删除"),
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update_in(cx, |this, window, cx| {
                    this.change_catalog(
                        |catalog| catalog.remote.retain(|model| model.id != id),
                        window,
                        cx,
                        |this, result, _, _| {
                            this.settings.models.feedback = Some(match result {
                                Ok(()) => (tr("模型已删除").into(), false),
                                Err(error) => (tr(&error.to_string()).into(), true),
                            });
                        },
                    );
                });
            }
        })
        .detach();
    }
}

impl ModelSettings {
    fn local_models(
        &self,
        controls: Div,
        authorization: Authorization,
        p: Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let controls = controls.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_color(p.muted)
                        .child(tr("本地 CLI 使用各自已有的登录。授权后才检测登录状态。")),
                )
                .child(
                    Button::new("models-refresh-cli")
                        .small()
                        .label(tr(if self.refreshing {
                            "正在检测本地工具…"
                        } else {
                            "刷新"
                        }))
                        .disabled(self.refreshing || self.installing.is_some())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.settings.models.refresh_cli(
                                this.store.local_tools_directory(),
                                this.workspace.models.local,
                                window,
                                cx,
                            )
                        })),
                ),
        );
        settings_cards()
            .child(controls)
            .children(Source::ALL.into_iter().enumerate().map(|(index, source)| {
                let status = self.local_statuses[index].as_ref();
                let model_status = match status {
                    Some(Ok(Status::Missing)) => "未安装",
                    Some(Ok(Status::Unauthorized)) => "未授权",
                    Some(Ok(Status::NeedsLogin)) => "需要登录",
                    Some(Ok(Status::Ready)) => "已就绪",
                    Some(Err(_)) => "检测失败",
                    None => "等待状态检测",
                };
                let installing = self.installing == Some(source);
                let missing = matches!(status, Some(Ok(Status::Missing)));
                let authorized = authorization.allows(source);
                settings_card(p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Icon::new(assets::IconName::Terminal))
                            .child(settings_card_title(source.name()))
                            .child(div().text_color(p.muted).child(tr(if installing {
                                "正在下载…"
                            } else {
                                model_status
                            }))),
                    )
                    .when_some(
                        status.and_then(|result| result.as_ref().err()),
                        |card, error| card.child(div().text_color(p.muted).child(error.clone())),
                    )
                    .when(matches!(status, Some(Ok(Status::NeedsLogin))), |card| {
                        card.child(
                            div()
                                .text_color(p.muted)
                                .child(tr("在终端运行以下命令，登录后刷新。")),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .when(matches!(status, Some(Ok(Status::NeedsLogin))), |row| {
                                row.child(
                                    Button::new(("cli-copy-login", index))
                                        .small()
                                        .label(tr("复制登录命令"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            match source
                                                .login_command(&this.store.local_tools_directory())
                                            {
                                                Ok(command) => cx.write_to_clipboard(
                                                    ClipboardItem::new_string(command),
                                                ),
                                                Err(error) => {
                                                    this.settings.models.feedback =
                                                        Some((tr(&error.to_string()).into(), true))
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                Button::new(("cli-setup", index))
                                    .small()
                                    .label(tr("官方安装说明"))
                                    .on_click(move |_, _, cx| {
                                        cx.open_url(source.manual_setup_url())
                                    }),
                            )
                            .when(
                                missing && source.install_supported() && !installing,
                                |row| {
                                    row.child(
                                        Button::new(("cli-install", index))
                                            .small()
                                            .primary()
                                            .label(tr("下载安装"))
                                            .disabled(self.refreshing || self.installing.is_some())
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.settings.models.install_cli(
                                                    source,
                                                    this.store.local_tools_directory(),
                                                    window,
                                                    cx,
                                                )
                                            })),
                                    )
                                },
                            )
                            .when(installing, |row| {
                                row.child(
                                    Button::new("cli-cancel-download")
                                        .small()
                                        .label(tr("取消下载"))
                                        .disabled(self.install_cancel.is_none())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.settings.models.install_cancel = None;
                                            cx.notify();
                                        })),
                                )
                            })
                            .when((!missing && status.is_some()) || authorized, |row| {
                                row.child(
                                    Button::new(("cli-authorize", index))
                                        .small()
                                        .label(tr(if authorized {
                                            "撤销授权"
                                        } else {
                                            "授权使用"
                                        }))
                                        .disabled(self.refreshing || self.installing.is_some())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.authorize_cli(source, window, cx)
                                        })),
                                )
                            }),
                    )
            }))
            .into_any_element()
    }

    fn refresh_cli(
        &mut self,
        directory: PathBuf,
        authorization: Authorization,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if self.refreshing || self.installing.is_some() {
            return;
        }
        self.refreshing = true;
        let task = run_task(
            async move {
                let (codex, claude) = tokio::join!(
                    Source::Codex.status(&directory, authorization),
                    Source::Claude.status(&directory, authorization)
                );
                Ok([codex, claude])
            },
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, _, cx| {
                this.settings.models.refreshing = false;
                match result {
                    Ok(statuses) => {
                        this.settings.models.local_statuses = statuses.map(|status| {
                            Some(status.map_err(|error| tr(&error.to_string()).into()))
                        })
                    }
                    Err(error) => {
                        this.settings.models.feedback = Some((tr(&error.to_string()).into(), true))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Workbench {
    fn authorize_cli(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        let was_authorized = self.workspace.models.local.allows(source);
        if was_authorized {
            self.set_cli_authorization(source, false, window, cx);
            return;
        }
        let answer = dialogs::confirm(
            tr("授权本地 CLI"),
            format!(
                "{} · {}",
                source.name(),
                tr("允许 DevKit 使用本机已有登录。模型请求可能按该 CLI 账户计费。")
            ),
            Some(tr("取消")),
            tr("授权使用"),
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update_in(cx, |this, window, cx| {
                    this.set_cli_authorization(source, true, window, cx)
                });
            }
        })
        .detach();
    }

    fn set_cli_authorization(
        &mut self,
        source: Source,
        authorize: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_catalog(
            |catalog| catalog.local.set(source, authorize),
            window,
            cx,
            |this, result, window, cx| match result {
                Ok(()) => this.settings.models.refresh_cli(
                    this.store.local_tools_directory(),
                    this.workspace.models.local,
                    window,
                    cx,
                ),
                Err(error) => {
                    this.settings.models.feedback = Some((tr(&error.to_string()).into(), true))
                }
            },
        );
    }
}

impl ModelSettings {
    fn install_cli(
        &mut self,
        source: Source,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if self.installing.is_some() || self.refreshing {
            return;
        }
        let (cancel, cancelled) = oneshot::channel();
        self.installing = Some(source);
        self.install_cancel = Some(cancel);
        self.feedback = None;
        let task = run_task(
            async move {
                tokio::select! {
                    result = source.install(&root) => result.map(|_| true),
                    _ = cancelled => Ok(false),
                }
            },
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.settings.models.installing = None;
                this.settings.models.install_cancel = None;
                this.settings.models.feedback = Some(match result {
                    Ok(true) => (tr("CLI 安装完成").into(), false),
                    Ok(false) => (tr("已取消下载").into(), false),
                    Err(error) => (tr(&error.to_string()).into(), true),
                });
                this.settings.models.refresh_cli(
                    this.store.local_tools_directory(),
                    this.workspace.models.local,
                    window,
                    cx,
                );
            });
        })
        .detach();
        cx.notify();
    }
}
