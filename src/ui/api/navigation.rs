use super::*;

impl Workbench {
    pub(super) fn api_open_request(
        &mut self,
        id: &str,
        history: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api_actions().request_saving(cx) {
            return;
        }
        self.api.history.detail_load = None;
        if self.api.request_by_id(id).is_none() {
            if history.is_some() {
                self.api.message =
                    tr("请求库中找不到原请求，可从历史记录菜单选择“恢复为新请求”。").into();
                self.api.error = true;
                cx.notify();
            }
            return;
        }
        if history.is_some() && self.api.saved.active_request.as_deref() == Some(id) {
            self.api.history.detail = None;
            self.api.history.selected = history.map(str::to_owned);
            self.api.message.clear();
            self.api.error = false;
            cx.notify();
            return;
        }
        let destination = RequestDestination::Open(id.into(), history.map(str::to_owned));
        if self.api.saved.active_request.as_deref() != Some(id) && self.api.request_changed() {
            self.api_actions()
                .prompt_navigation(destination, window, cx);
        } else {
            self.api_complete_navigation(destination, window, cx);
        }
    }
}

impl ApiActions<'_> {
    fn show_request(&mut self, id: &str, window: &mut Window, cx: &mut Context<Workbench>) {
        self.api.history.detail_load = None;
        if self.api.saved.active_request.as_deref() != Some(id) {
            self.api.edited = None;
        }
        if let Some(r) = self.api.request_by_id(id).cloned() {
            self.api.browser.selected_container = r.parent.clone();
            self.api.editor = Some(RequestEditor::new(
                &r,
                &self.api.saved.settings.methods,
                window,
                cx,
            ));
            self.api.saved.active_request = Some(id.into());
            if !self.api.saved.open_tabs.iter().any(|s| s == id) {
                self.api.saved.open_tabs.push(id.into());
            }
            self.api.resource = None;
            self.api.action = None;
            self.api.destination = None;
            self.api.history.selected = None;
            self.api.history.detail = None;
            self.api.page = Page::Requests;
            self.refresh_output(window, cx);
            self.api.focus(window, cx);
            cx.notify();
        }
    }
}

impl Workbench {
    pub(super) fn api_new_request(
        &mut self,
        parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(parent) = parent.or_else(|| self.api.request_parent()) else {
            self.api.message = "请先新建项目，再从项目菜单中新建请求".into();
            self.api.error = false;
            self.api_actions().resource_form(
                ResourceOperation::Create(ContainerKind::Project),
                window,
                cx,
            );
            return;
        };
        let r = api::Request {
            parent: Some(parent),
            ..api::Request::default()
        };
        self.api_create_request(r, None, window, cx);
    }
    pub(super) fn api_create_request(
        &mut self,
        request: api::Request,
        history: Option<RestoredHistory>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api_actions().request_saving(cx) {
            return;
        }
        let destination = RequestDestination::Create(Box::new(request), history);
        if self.api.request_changed() {
            self.api_actions()
                .prompt_navigation(destination, window, cx);
        } else {
            self.api_complete_navigation(destination, window, cx);
        }
    }
}

impl ApiActions<'_> {
    fn defer_navigation(
        &mut self,
        destination: RequestDestination,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> bool {
        if self.request_saving(cx) {
            return true;
        }
        if !self.api.request_changed() {
            return false;
        }
        self.prompt_navigation(destination, window, cx);
        true
    }
    fn prompt_navigation(
        &mut self,
        destination: RequestDestination,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let id = self.api.edited.as_ref().unwrap().id.clone();
        self.resource_action(ResourceAction::LeaveRequest, id, window, cx);
        self.api.destination = Some(destination);
    }
}

impl Workbench {
    pub(super) fn api_complete_navigation(
        &mut self,
        destination: RequestDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match destination {
            RequestDestination::Open(id, history) => {
                self.api_actions().show_request(&id, window, cx);
                self.api.history.selected = history;
                self.persist(cx);
            }
            RequestDestination::Create(mut request, history) => {
                let id = request.id.clone();
                if request.name.trim().is_empty() {
                    request.name = api::Request::default().name;
                }
                let mut saved = self.api.snapshot();
                saved.open_new_request(*request);
                if let Some(history) = &history {
                    saved
                        .request_outputs
                        .insert(id.clone(), history.output.clone());
                }
                self.api_write_requests(saved, window, cx, move |this, result, window, cx| {
                    if let Err(error) = result.context("新建请求失败") {
                        this.api.result(Err(error));
                        return;
                    }
                    this.api.edited = None;
                    this.api.message.clear();
                    this.api.error = false;
                    if let Some(history) = history {
                        this.api.load_request_output(&id);
                        this.api_actions().show_request(&id, window, cx);
                        this.api.history.selected = Some(history.id);
                    } else {
                        this.api_actions().reveal_request(&id, window, cx);
                    }
                });
            }
            RequestDestination::Module(module) => self.select_module(module, window, cx),
            RequestDestination::Exit => self.request_close(window, cx),
        }
    }
}

impl ApiActions<'_> {
    pub(super) fn reveal_request(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let parent = self
            .api
            .saved
            .requests
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.parent.as_deref());
        let project = self
            .api
            .saved
            .containers
            .iter()
            .find(|c| Some(c.id.as_str()) == parent)
            .and_then(|c| c.parent.as_deref());
        self.api.browser.collapsed.retain(|container| {
            let id = Some(container.as_str());
            id != parent && id != project
        });
        self.api.history.open = false;
        self.api.history.cancel_loads();
        if !self.api.browser.search.read(cx).value().is_empty() {
            self.api
                .browser
                .search
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.api.browser.reveal_request.set(true);
        self.show_request(id, window, cx);
    }
}

impl Workbench {
    pub(in crate::ui) fn guard_api_module_change(
        &mut self,
        module: Module,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.workspace.module != Module::Http || module == Module::Http {
            return true;
        }
        if self.api.import.is_some() || self.api.export.is_some() {
            self.api_actions().close_overlay();
        }
        !self
            .api_actions()
            .defer_navigation(RequestDestination::Module(module), window, cx)
    }
    pub(super) fn api_finish_navigation(
        &mut self,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api_actions().request_saving(cx) {
            return;
        }
        let Some(id) = self.api.edited.as_ref().map(|request| request.id.clone()) else {
            return;
        };
        if save {
            self.api_start_request_save(AfterRequestSave::Continue, window, cx);
            return;
        }
        let Some(destination) = self.api.destination.take() else {
            return;
        };
        self.api_actions().close_overlay();
        let changed_assertions = self.api.edited.as_ref().is_some_and(|edited| {
            self.api
                .saved
                .requests
                .iter()
                .find(|r| r.id == id)
                .is_some_and(|saved| saved.assertions != edited.assertions)
        });
        self.api.edited = None;
        if changed_assertions {
            self.api_actions().revalidate(cx);
        }
        if matches!(
            destination,
            RequestDestination::Create(..)
                | RequestDestination::Module(_)
                | RequestDestination::Exit
        ) {
            self.api_actions().show_request(&id, window, cx);
        }
        self.api_complete_navigation(destination, window, cx);
    }
}

impl ApiActions<'_> {
    pub(super) fn reconcile_requests(
        &mut self,
        active: Option<String>,
        tabs: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let exists = |id: &str| self.api.saved.requests.iter().any(|r| r.id == id);
        self.api.outputs.retain(exists);
        self.api.saved.open_tabs = tabs.into_iter().filter(|id| exists(id)).collect();
        if active.as_deref().is_some_and(exists) {
            self.api.saved.active_request = active;
        } else {
            self.api.edited = None;
            self.api.editor = None;
            self.api.history.selected = None;
            self.api.history.detail = None;
            self.api.saved.active_request = None;
            if let Some(id) = self.api.saved.open_tabs.last().cloned() {
                self.show_request(&id, window, cx);
            }
        }
        self.api
            .outputs
            .clear_inactive_batch_response(self.api.saved.active_request.as_deref());
    }
}

impl Workbench {
    pub(in crate::ui) fn guard_api_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.api.request_changed() {
            self.workspace.module = Module::Http;
            self.api_actions()
                .prompt_navigation(RequestDestination::Exit, window, cx);
            return false;
        }
        true
    }
}
