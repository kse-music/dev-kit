use super::*;

impl ApiActions<'_> {
    pub(super) fn resource_form(
        &mut self,
        operation: ResourceOperation,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if self.request_saving(cx) {
            return;
        }
        let id = match &operation {
            ResourceOperation::Create(_) | ResourceOperation::SaveHistoryAs(_) => None,
            ResourceOperation::Edit(id)
            | ResourceOperation::Move(id)
            | ResourceOperation::Rename(id)
            | ResourceOperation::Copy(id)
            | ResourceOperation::SaveAs(id) => Some(id),
        };
        let container = self.api.saved.containers.iter().find(|c| Some(&c.id) == id);
        let request = match &operation {
            ResourceOperation::SaveAs(id) => self.api.request_by_id(id),
            ResourceOperation::SaveHistoryAs(id) => self
                .api
                .history_entry()
                .filter(|entry| &entry.id == id)
                .map(|entry| &entry.request),
            _ => self.api.saved.requests.iter().find(|r| Some(&r.id) == id),
        };
        let is_request = request.is_some();
        let kind = match operation {
            ResourceOperation::Create(kind) => Some(kind),
            _ => container.map(|c| c.kind),
        };
        let (mut name, description, parent) = if let Some(c) = container {
            (c.name.clone(), c.description.clone(), c.parent.clone())
        } else if let Some(r) = request {
            (r.name.clone(), String::new(), r.parent.clone())
        } else {
            (
                match kind {
                    Some(ContainerKind::Service) => "新建服务",
                    _ => "",
                }
                .into(),
                String::new(),
                if kind == Some(ContainerKind::Project) {
                    None
                } else {
                    self.api.project_parent()
                },
            )
        };
        let mut parents = Vec::new();
        let mut labels = Vec::new();
        let renaming = matches!(operation, ResourceOperation::Rename(_));
        if kind == Some(ContainerKind::Project) {
            parents.push(None);
            labels.push(SharedString::from("请求库"));
        }
        if !renaming {
            for c in &self.api.saved.containers {
                if (is_request
                    || (kind == Some(ContainerKind::Service) && c.kind == ContainerKind::Project))
                    && Some(&c.id) != id
                {
                    parents.push(Some(c.id.clone()));
                    let prefix = c
                        .parent
                        .as_ref()
                        .and_then(|id| self.api.saved.containers.iter().find(|p| &p.id == id))
                        .map(|p| format!("{} / ", p.name))
                        .unwrap_or_default();
                    labels.push(format!("{prefix}{}", c.name).into());
                }
            }
            if parents.is_empty() {
                self.resource_form(
                    ResourceOperation::Create(ContainerKind::Project),
                    window,
                    cx,
                );
                return;
            }
        }
        if matches!(
            operation,
            ResourceOperation::Copy(_) | ResourceOperation::SaveAs(_)
        ) {
            name.push_str(bilingual(" 副本", " copy"));
        }
        let selected = parents.iter().position(|p| p == &parent).unwrap_or(0);
        let form = ResourceEditor {
            name: (!matches!(operation, ResourceOperation::Move(_))).then(|| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(tr("请输入名称"))
                        .default_value(name)
                })
            }),
            description: (!is_request).then(|| {
                cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language("markdown")
                        .line_number(false)
                        .placeholder(tr("添加说明（可选）"))
                        .default_value(description)
                })
            }),
            parent: (!renaming).then(|| {
                cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(selected)), window, cx))
            }),
            parents,
            operation,
        };
        if let Some(name) = &form.name {
            name.read(cx).focus_handle(cx).focus(window, cx);
        } else if let Some(parent) = &form.parent {
            parent.read(cx).focus_handle(cx).focus(window, cx);
        }
        self.api.resource = Some(form);
        self.api.page = Page::Requests;
        self.api.action = None;
        self.api.message.clear();
        self.api.error = false;
        cx.notify();
    }
}

impl Workbench {
    pub(super) fn api_save_resource(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.api.resource else {
            return;
        };
        let name = form
            .name
            .as_ref()
            .map(|name| name.read(cx).value().to_string());
        if name.as_ref().is_some_and(|name| name.trim().is_empty()) {
            self.api.message = "名称不能为空".into();
            self.api.error = true;
            cx.notify();
            return;
        }
        let parent = form.parent.as_ref().and_then(|parent| {
            let index = parent.read(cx).selected_index(cx).map_or(0, |i| i.row);
            form.parents[index].clone()
        });
        let moving = matches!(form.operation, ResourceOperation::Move(_));
        let renaming = matches!(form.operation, ResourceOperation::Rename(_));
        let description = form
            .description
            .as_ref()
            .map(|editor| editor.read(cx).value().to_string())
            .unwrap_or_default();
        let resource_id = match &form.operation {
            ResourceOperation::SaveHistoryAs(id) => {
                let id = id.clone();
                let result = (|| -> Result<()> {
                    let entry = self
                        .api
                        .history_entry()
                        .filter(|h| h.id == id)
                        .context("历史记录不存在")?;
                    let mut request = entry.request.clone();
                    request.id = api::id();
                    request.name = name.context("请求名称不能为空")?;
                    request.parent = parent;
                    let mut next = self.api.snapshot();
                    next.request_outputs
                        .insert(request.id.clone(), entry.output.clone());
                    next.requests.push(request);
                    self.api_write_requests(next, window, cx, |this, result, window, cx| {
                        if let Err(error) = result.context("另存为请求失败") {
                            this.api.result(Err(error));
                            return;
                        }
                        this.api_actions().close_overlay();
                        this.api.message = tr("已另存到请求库").into();
                        this.api.focus(window, cx);
                    });
                    Ok(())
                })();
                self.api.result(result);
                cx.notify();
                return;
            }
            ResourceOperation::SaveAs(source) => {
                let source = source.clone();
                let result = name
                    .context("请求名称不能为空")
                    .and_then(|name| self.api_save_request_as(&source, name, parent, window, cx));
                self.api.result(result);
                cx.notify();
                return;
            }
            ResourceOperation::Create(_) => Ok((self.api.snapshot(), api::id())),
            ResourceOperation::Edit(id)
            | ResourceOperation::Move(id)
            | ResourceOperation::Rename(id) => Ok((self.api.snapshot(), id.clone())),
            ResourceOperation::Copy(id) => {
                let mut next = self.api.snapshot();
                next.duplicate_resource(id).map(|id| (next, id))
            }
        };
        let result = resource_id.and_then(|(mut next, resource_id)| {
            if let ResourceOperation::Create(kind) = form.operation {
                next.containers.push(api::Container {
                    id: resource_id.clone(),
                    name: name.context("名称不能为空")?,
                    parent,
                    description,
                    kind,
                });
            } else {
                if let Some(name) = name {
                    if let Some(c) = next.containers.iter_mut().find(|c| c.id == resource_id) {
                        c.name = name;
                        c.description = description;
                    } else {
                        next.requests
                            .iter_mut()
                            .find(|r| r.id == resource_id)
                            .context("资源不存在")?
                            .name = name;
                    }
                }
                if !renaming {
                    next.move_resource(&resource_id, parent)?;
                }
            }
            Ok((next, resource_id))
        });
        match result {
            Ok((next, id)) => {
                self.api_write_requests(next, window, cx, move |this, result, window, cx| {
                    if let Err(error) = result.context("保存资源失败") {
                        this.api.result(Err(error));
                        return;
                    }
                    this.api_actions()
                        .resource_saved(id, moving, renaming, window, cx);
                })
            }
            Err(error) => {
                self.api.result(Err(error));
                cx.notify();
            }
        }
    }
}

impl ApiActions<'_> {
    fn resource_saved(
        &mut self,
        resource_id: String,
        moving: bool,
        renaming: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let updated = self.api.saved.requests.iter().find(|r| r.id == resource_id);
        if let Some(updated) = updated
            && self.api.saved.active_request.as_deref() == Some(&resource_id)
        {
            if let Some(edited) = &mut self.api.edited {
                if renaming {
                    edited.name.clone_from(&updated.name);
                }
                edited.parent.clone_from(&updated.parent);
            }
            if renaming && let Some(editor) = &self.api.editor {
                editor.name.update(cx, |input, cx| {
                    input.set_value(updated.name.clone(), window, cx)
                });
            }
        }
        self.api.browser.selected_container = if moving {
            updated.and_then(|r| r.parent.clone())
        } else {
            self.api
                .saved
                .containers
                .iter()
                .find(|c| c.id == resource_id)
                .map(|c| c.id.clone())
                .or_else(|| self.api.request().and_then(|r| r.parent.clone()))
        };
        let destination_project = if moving {
            self.api
                .saved
                .containers
                .iter()
                .find(|c| Some(&c.id) == self.api.browser.selected_container.as_ref())
                .and_then(|c| c.parent.as_ref())
        } else {
            None
        };
        for collapsed in [
            &mut self.api.browser.collapsed,
            &mut self.api.browser.search_collapsed,
        ] {
            collapsed.retain(|id| {
                Some(id) != self.api.browser.selected_container.as_ref()
                    && Some(id) != destination_project
            });
        }
        self.api.resource = None;
        self.api.execution.cancel();
        self.api.message.clear();
        self.api.error = false;
        self.api.focus(window, cx);
        cx.notify();
    }

    pub(super) fn resource_action(
        &mut self,
        action: ResourceAction,
        id: String,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if self.request_saving(cx) {
            return;
        }
        self.open_page(Page::Requests, window, cx);
        self.api.action = Some((action, id.clone()));
        if matches!(action, ResourceAction::Run) {
            self.api.error = false;
            match self.api.saved.run_order(&id) {
                Ok(requests) => {
                    self.api.batch_plan = Some(BatchPlan {
                        requests: requests
                            .into_iter()
                            .map(|request| (request, true))
                            .collect(),
                        stop_on_failure: false,
                    })
                }
                Err(error) => self.api.result(Err(error)),
            }
        }
        if matches!(action, ResourceAction::Curl) {
            let result = self.sync_request(false, window, cx).and_then(|()| {
                let request = self.api.request_by_id(&id).context("请求不存在")?;
                api::transport::curl(request, self.api.saved.environment_variables())
            });
            let source = match result {
                Ok(source) => source,
                Err(error) => {
                    self.api.result(Err(error));
                    String::new()
                }
            };
            self.api
                .action_output
                .update(cx, |s, cx| s.set_value(source, window, cx));
        }
        cx.notify();
    }
}

impl Workbench {
    pub(super) fn api_confirm_resource_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((action, id)) = self.api.action.clone() else {
            return;
        };
        match action {
            ResourceAction::Delete => {
                let active = self.api.saved.active_request.clone();
                let tabs = self.api.saved.open_tabs.clone();
                let mut saved = self.api.snapshot();
                if let Err(error) = saved.remove_resource(&id) {
                    self.api_actions().close_overlay();
                    self.api.result(Err(error));
                    cx.notify();
                    return;
                }
                self.api_write_requests(saved, window, cx, move |this, result, window, cx| {
                    this.api_actions().close_overlay();
                    if let Err(error) = result {
                        this.api.result(Err(error));
                        return;
                    }
                    this.api.execution.cancel();
                    this.api.browser.selected_container = None;
                    this.api_actions()
                        .reconcile_requests(active, tabs, window, cx);
                    this.api.focus(window, cx);
                });
            }
            ResourceAction::Run => {
                let Some(plan) = self.api.batch_plan.take() else {
                    return;
                };
                self.api_actions().close_overlay();
                self.api.focus(window, cx);
                let requests = plan
                    .requests
                    .into_iter()
                    .filter_map(|(request, enabled)| enabled.then_some(request))
                    .collect();
                self.api_actions()
                    .run(requests, true, plan.stop_on_failure, window, cx);
            }
            ResourceAction::Curl => {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    self.api.action_output.read(cx).value().into(),
                ));
                self.api.message = "已复制 cURL（包含当前会话值）".into();
                self.api.error = false;
            }
            ResourceAction::DeleteHistory | ResourceAction::ClearHistory => {
                let clear = matches!(action, ResourceAction::ClearHistory);
                let change = if clear {
                    HistoryMutation::Clear
                } else {
                    HistoryMutation::Delete(id)
                };
                self.api_write_history(change, window, cx);
                self.api_actions().close_overlay();
                self.api.focus(window, cx);
            }
            ResourceAction::ClearHistoryRange => {
                if let Some(range) = self.api.history.list.range.clone() {
                    self.api_write_history(HistoryMutation::ClearRange(range), window, cx);
                }
                self.api_actions().close_overlay();
                self.api.focus(window, cx);
            }
            ResourceAction::DownloadResponse { history } => {
                let response = if history {
                    self.api
                        .history_entry()
                        .filter(|entry| entry.id == id)
                        .and_then(|entry| entry.output.response.as_ref())
                } else {
                    self.api.outputs.responses.get(&id)
                };
                if let Some(response) = response {
                    let pretty = if history {
                        self.api
                            .history
                            .detail
                            .as_ref()
                            .filter(|_| self.api.history.selected.as_deref() == Some(&id))
                            .and_then(|detail| detail.response.pretty_text(response, false, cx))
                    } else {
                        self.api.pretty_response_text(&id, response, cx)
                    }
                    .filter(|text| !response_has_binary_body(response) && text != &response.text());
                    let (bytes, filename) = match pretty {
                        Some(text) => (Arc::from(text.into_bytes()), "response.txt"),
                        None => (response.body.clone(), "response.bin"),
                    };
                    self.api_actions().save_bytes(bytes, filename, window, cx);
                }
            }
            ResourceAction::ResponseToBody => {
                self.api_response_to_body(&id, window, cx);
            }
            ResourceAction::LeaveRequest => self.api_finish_navigation(false, window, cx),
        }
        cx.notify();
    }
}
