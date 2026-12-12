use super::*;

struct CapturedOutput {
    output: api::RequestOutput,
    deferred: Option<String>,
    batch: Option<BatchResponse>,
    checks: Option<(Vec<Assertion>, Vec<ApiField>)>,
}

impl CapturedOutput {
    fn write_to(self, saved: &mut SavedApi, target: String, store: &Store) -> Result<()> {
        let mut output = match self.deferred {
            Some(id) => store.prepare_request_output()(&id)?,
            None => self.output,
        };
        if output.response.is_none() {
            output.response = self.batch.as_ref().map(BatchResponse::load).transpose()?;
        }
        if let Some(((assertions, variables), response)) = self.checks.zip(output.response.as_ref())
        {
            output.verdicts = api::assertions::evaluate_all(&assertions, response, &variables);
        }
        saved.deferred_outputs.remove(&target);
        if output == api::RequestOutput::default() {
            saved.request_outputs.remove(&target);
        } else {
            saved.request_outputs.insert(target, Arc::new(output));
        }
        Ok(())
    }
}

impl ApiState {
    fn capture_output(&self, source: &str) -> CapturedOutput {
        let checks = (self.assertion_checks.contains_key(source)
            || self.deferred_assertions.contains(source))
        .then(|| self.request_by_id(source))
        .flatten()
        .map(|request| {
            (
                request.assertions.clone(),
                self.saved.environment_variables().to_vec(),
            )
        });
        CapturedOutput {
            output: api::RequestOutput {
                response: self.responses.get(source).cloned(),
                verdicts: self.verdicts.get(source).cloned().unwrap_or_default(),
                error: self.request_errors.get(source).cloned(),
            },
            deferred: self.needs_saved_output(source).then(|| source.to_owned()),
            batch: self.batch_responses.get(source).cloned(),
            checks,
        }
    }

    fn request_saved(&mut self, saved: SavedApi, draft: Option<&api::Request>) -> bool {
        self.saved.requests = saved.requests;
        self.saved.request_outputs = saved.request_outputs;
        self.saved.deferred_outputs = saved.deferred_outputs;
        self.request_tree.get_mut().take();
        let unchanged = self.edited.as_ref() == draft;
        self.message = if unchanged {
            self.edited = None;
            tr("请求已保存")
        } else {
            tr("请求已保存，仍有新的未保存修改")
        }
        .into();
        self.error = false;
        unchanged
    }
}

impl Workbench {
    pub(super) fn request_saving(&mut self, cx: &mut Context<Self>) -> bool {
        if self.saves.saving_request() {
            self.api.message = tr("正在保存请求…").into();
            self.api.error = false;
            cx.notify();
            return true;
        }
        false
    }

    fn api_request_to_save(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<api::Request> {
        if self.api.saved.active_request.as_deref() == Some(id) {
            let previous = self.api.request().map(|request| request.assertions.clone());
            self.api_sync_request(false, window, cx)?;
            if previous.as_ref() != self.api.request().map(|request| &request.assertions) {
                self.api_revalidate(cx);
            }
        }
        let request = self.api.request_by_id(id).context("没有待保存的请求")?;
        if let Some(headers) = &request.raw_headers {
            parse_raw_headers(headers)?;
        }
        Ok(request.clone())
    }
    pub(super) fn api_save_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.api_start_request_save(AfterRequestSave::Stay, window, cx);
    }
    pub(super) fn api_start_request_save(
        &mut self,
        after: AfterRequestSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.request_saving(cx) {
            return;
        }
        let result = (|| -> Result<()> {
            let id = self
                .api
                .editor
                .as_ref()
                .context("没有待保存的请求")?
                .id
                .clone();
            let request = self.api_request_to_save(&id, window, cx)?;
            ensure!(!request.name.trim().is_empty(), "请求名称不能为空");
            let mut saved = self.api.snapshot();
            *saved
                .requests
                .iter_mut()
                .find(|r| r.id == id)
                .context("请求不存在")? = request;
            self.api_commit_request_snapshot(saved, &id, &id, after, window, cx)
        })();
        self.api.result(result);
        cx.notify();
    }
    pub(super) fn api_save_request_as(
        &mut self,
        source: &str,
        name: String,
        parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let mut request = self.api_request_to_save(source, window, cx)?;
        let target = api::id();
        request.id = target.clone();
        request.name = name;
        request.parent = parent;
        let mut saved = self.api.snapshot();
        saved.requests.push(request);
        saved.open_tabs.push(target.clone());
        saved.active_request = Some(target.clone());
        self.api_commit_request_snapshot(
            saved,
            source,
            &target,
            AfterRequestSave::OpenCopy,
            window,
            cx,
        )
    }
    pub(super) fn api_load_request_output(&mut self, target: &str) {
        if let Some(output) = self.api.saved.request_outputs.get(target).cloned() {
            self.api.apply_saved_output(target, &output);
        }
    }
    fn api_commit_request_snapshot(
        &mut self,
        saved: SavedApi,
        source: &str,
        target: &str,
        after: AfterRequestSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(!self.saves.busy(), "工作区正在保存，请稍后再试");
        let output = self.api.capture_output(source);
        let draft = self
            .api
            .edited
            .as_ref()
            .filter(|request| request.id == source)
            .cloned();
        let target = target.to_owned();
        let saved_id = target.clone();
        let snapshot = self.workspace_snapshot(saved);
        self.api.message = tr("正在保存请求…").into();
        self.api.error = false;
        self.submit_workspace(
            snapshot,
            WorkspaceWrite::Request,
            window,
            cx,
            move |store, snapshot| {
                output.write_to(&mut snapshot.api, saved_id, store)?;
                store.save(snapshot)
            },
            move |this, result, window, cx| {
                let saved = match result.context("保存请求失败") {
                    Ok((saved, ())) => saved.api,
                    Err(error) => {
                        this.api.result(Err(error));
                        return;
                    }
                };
                if !this.api.request_saved(saved, draft.as_ref()) {
                    return;
                }
                match after {
                    AfterRequestSave::Stay => (),
                    AfterRequestSave::Continue => {
                        if let Some(destination) = this.api.destination.take() {
                            this.api_close_overlay();
                            this.api_complete_navigation(destination, window, cx);
                        }
                    }
                    AfterRequestSave::OpenCopy => {
                        this.api_load_request_output(&target);
                        this.api_reveal_request(&target, window, cx);
                    }
                }
            },
        );
        Ok(())
    }
    pub(super) fn api_write_requests(
        &mut self,
        saved: SavedApi,
        window: &mut Window,
        cx: &mut Context<Self>,
        finish: impl FnOnce(&mut Self, Result<()>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if let Err(error) = saved.validate() {
            finish(self, Err(error), window, cx);
            cx.notify();
            return;
        }
        let snapshot = self.workspace_snapshot(saved);
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            window,
            cx,
            move |this, result, window, cx| {
                let result = result.map(|saved| {
                    this.api.saved = saved.api;
                    this.api.request_tree.get_mut().take();
                });
                finish(this, result, window, cx);
            },
        );
    }
}
