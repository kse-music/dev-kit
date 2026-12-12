use super::*;

struct CapturedOutput {
    output: api::RequestOutput,
    deferred: Option<String>,
    batch: Option<BatchResponse>,
    recheck: bool,
}

impl CapturedOutput {
    fn load(self, store: &Store) -> Result<api::RequestOutput> {
        let mut output = match self.deferred {
            Some(id) => store.prepare_request_output()(&id)?,
            None => self.output,
        };
        if output.response.is_none() {
            output.response = self.batch.as_ref().map(BatchResponse::load).transpose()?;
        }
        Ok(output)
    }
}

impl ApiState {
    fn capture_output(&self, source: &str) -> CapturedOutput {
        CapturedOutput {
            output: api::RequestOutput {
                response: self.responses.get(source).cloned(),
                verdicts: self.verdicts.get(source).cloned().unwrap_or_default(),
                error: self.request_errors.get(source).cloned(),
            },
            deferred: self.needs_saved_output(source).then(|| source.to_owned()),
            batch: self.batch_responses.get(source).cloned(),
            recheck: self.assertion_checks.contains_key(source)
                || self.deferred_assertions.contains(source),
        }
    }

    fn request_saved(
        &mut self,
        saved: SavedApi,
        target: &str,
        draft: Option<&api::Request>,
    ) -> Result<bool> {
        self.saved.apply_request_save(saved, target)?;
        self.request_tree.get_mut().take();
        let unchanged = self.edited.as_ref() == draft || !self.request_changed();
        self.message = if unchanged {
            self.edited = None;
            tr("请求已保存")
        } else {
            tr("请求已保存，仍有新的未保存修改")
        }
        .into();
        self.error = false;
        Ok(unchanged)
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
            self.api_commit_request_snapshot(&id, request, after, window, cx)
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
        request.id = api::id();
        request.name = name;
        request.parent = parent;
        self.api_commit_request_snapshot(source, request, AfterRequestSave::OpenCopy, window, cx)
    }
    pub(super) fn api_load_request_output(&mut self, target: &str) {
        if let Some(output) = self.api.saved.request_outputs.get(target).cloned() {
            self.api.apply_saved_output(target, &output);
        }
    }
    fn api_commit_request_snapshot(
        &mut self,
        source: &str,
        request: api::Request,
        after: AfterRequestSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(!self.saves.busy(), "工作区正在保存，请稍后再试");
        request.validate_for_save()?;
        let target = request.id.clone();
        let mut saved = self.api.snapshot();
        let copy = if target == source {
            *saved
                .requests
                .iter_mut()
                .find(|r| r.id == source)
                .context("请求不存在")? = request;
            None
        } else {
            Some(request)
        };
        let output = self.api.capture_output(source);
        let draft = self
            .api
            .edited
            .as_ref()
            .filter(|request| request.id == source)
            .cloned();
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
                let recheck = output.recheck;
                let output = output.load(store)?;
                // A read conflict must not leave a partial copy in the recovery draft.
                if let Some(copy) = copy {
                    snapshot.api.open_new_request(copy);
                }
                snapshot
                    .api
                    .set_request_output(&saved_id, output, recheck)?;
                store.save(snapshot)
            },
            move |this, result, window, cx| {
                let applied = result.and_then(|(saved, ())| {
                    this.api.request_saved(saved.api, &target, draft.as_ref())
                });
                match applied.context("保存请求失败") {
                    Ok(true) => (),
                    Ok(false) => return,
                    Err(error) => {
                        this.api.result(Err(error));
                        return;
                    }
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
