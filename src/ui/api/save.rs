use super::*;

struct RequestWrite {
    target: String,
    copy: Option<api::Request>,
    output: api::RequestOutput,
    deferred: Option<String>,
    batch: Option<BatchResponse>,
    recheck: bool,
}

impl RequestWrite {
    fn capture(
        saved: &mut SavedApi,
        outputs: &RequestOutputs,
        source: &str,
        request: api::Request,
    ) -> Result<Self> {
        request.validate_for_save()?;
        let target = request.id.clone();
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
        let deferred = outputs
            .needs_saved_output(saved, source)
            .then(|| source.to_owned());
        Ok(Self {
            target,
            copy,
            output: api::RequestOutput {
                response: outputs.responses.get(source).cloned(),
                verdicts: outputs.verdicts.get(source).cloned().unwrap_or_default(),
                error: outputs.request_errors.get(source).cloned(),
            },
            deferred,
            batch: outputs.batch_responses.get(source).cloned(),
            recheck: outputs.assertion_checks.contains_key(source)
                || outputs.deferred_assertions.contains(source),
        })
    }

    fn complete(
        self,
        saved: &mut SavedApi,
        load: impl FnOnce(&str) -> Result<api::RequestOutput>,
    ) -> Result<String> {
        let mut output = match self.deferred {
            Some(id) => load(&id)?,
            None => self.output,
        };
        if output.response.is_none() {
            output.response = self.batch.as_ref().map(BatchResponse::load).transpose()?;
        }
        // A read conflict must not leave a partial copy in the recovery draft.
        if let Some(copy) = self.copy {
            saved.open_new_request(copy);
        }
        saved.set_request_output(&self.target, output, self.recheck)?;
        Ok(self.target)
    }
}

impl ApiState {
    fn request_saved(
        &mut self,
        saved: SavedApi,
        target: &str,
        draft: Option<&api::Request>,
    ) -> Result<bool> {
        self.saved.apply_request_save(saved, target)?;
        self.browser.request_tree.get_mut().take();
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

impl ApiActions<'_> {
    pub(super) fn request_saving(&mut self, cx: &mut Context<Workbench>) -> bool {
        if self.saving_request {
            self.api.message = tr("正在保存请求…").into();
            self.api.error = false;
            cx.notify();
            return true;
        }
        false
    }

    fn request_to_save(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Result<api::Request> {
        if self.api.saved.active_request.as_deref() == Some(id) {
            let previous = self.api.request().map(|request| request.assertions.clone());
            self.sync_request(false, window, cx)?;
            if previous.as_ref() != self.api.request().map(|request| &request.assertions) {
                self.revalidate(cx);
            }
        }
        let request = self.api.request_by_id(id).context("没有待保存的请求")?;
        Ok(request.clone())
    }
}

impl Workbench {
    pub(super) fn api_save_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.api_start_request_save(AfterRequestSave::Stay, window, cx);
    }
    pub(super) fn api_start_request_save(
        &mut self,
        after: AfterRequestSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api_actions().request_saving(cx) {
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
            let request = self.api_actions().request_to_save(&id, window, cx)?;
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
        let mut request = self.api_actions().request_to_save(source, window, cx)?;
        request.id = api::id();
        request.name = name;
        request.parent = parent;
        self.api_commit_request_snapshot(source, request, AfterRequestSave::OpenCopy, window, cx)
    }
}

impl ApiState {
    pub(super) fn load_request_output(&mut self, target: &str) {
        if let Some(output) = self.saved.request_outputs.get(target).cloned() {
            self.outputs.apply_saved_output(target, &output);
        }
    }
}

impl Workbench {
    fn api_commit_request_snapshot(
        &mut self,
        source: &str,
        request: api::Request,
        after: AfterRequestSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(!self.saves.busy(), "工作区正在保存，请稍后再试");
        let mut saved = self.api.snapshot();
        let write = RequestWrite::capture(&mut saved, &self.api.outputs, source, request)?;
        let draft = self
            .api
            .edited
            .as_ref()
            .filter(|request| request.id == source)
            .cloned();
        let snapshot = self.workspace_snapshot_with_api(saved);
        self.api.message = tr("正在保存请求…").into();
        self.api.error = false;
        self.submit_workspace(
            snapshot,
            WorkspaceWrite::Request,
            window,
            cx,
            move |store, snapshot| {
                let target =
                    write.complete(&mut snapshot.api, |id| store.prepare_request_output()(id))?;
                store.save(snapshot)?;
                Ok(target)
            },
            move |this, result, window, cx| {
                let applied = result.and_then(|(saved, target)| {
                    let unchanged = this.api.request_saved(saved.api, &target, draft.as_ref())?;
                    Ok((target, unchanged))
                });
                let target = match applied.context("保存请求失败") {
                    Ok((target, true)) => target,
                    Ok((_, false)) => return,
                    Err(error) => {
                        this.api.result(Err(error));
                        return;
                    }
                };
                match after {
                    AfterRequestSave::Stay => (),
                    AfterRequestSave::Continue => {
                        if let Some(destination) = this.api.destination.take() {
                            this.api_actions().close_overlay();
                            this.api_complete_navigation(destination, window, cx);
                        }
                    }
                    AfterRequestSave::OpenCopy => {
                        this.api.load_request_output(&target);
                        this.api_actions().reveal_request(&target, window, cx);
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
        let snapshot = self.workspace_snapshot_with_api(saved);
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            window,
            cx,
            move |this, result, window, cx| {
                let result = result.map(|saved| {
                    this.api.saved = saved.api;
                    this.api.browser.request_tree.get_mut().take();
                });
                finish(this, result, window, cx);
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{RequestOutputs, RequestWrite, SavedApi, api};

    fn request() -> api::Request {
        api::Request {
            name: "before".into(),
            url: "https://example.test/".into(),
            ..Default::default()
        }
    }

    #[test]
    fn saving_keeps_the_request_and_output_from_the_same_instant() {
        let mut saved = SavedApi::default();
        let mut request = request();
        let id = request.id.clone();
        saved.open_new_request(request.clone());
        let mut outputs = RequestOutputs::default();
        outputs.responses.insert(
            id.clone(),
            api::Response {
                status: 201,
                ..Default::default()
            },
        );
        request.name = "after".into();
        let write = RequestWrite::capture(&mut saved, &outputs, &id, request).unwrap();
        outputs.responses.get_mut(&id).unwrap().status = 404;
        write
            .complete(&mut saved, |_| panic!("unexpected read"))
            .unwrap();
        assert_eq!(saved.requests[0].name, "after");
        assert_eq!(
            saved.request_outputs[&id].response.as_ref().unwrap().status,
            201
        );
    }

    #[test]
    fn copy_does_not_enter_recovery_when_deferred_output_is_unavailable() {
        let mut saved = SavedApi::default();
        let source = request();
        let id = source.id.clone();
        saved.open_new_request(source);
        saved.deferred_outputs.insert(id.clone());
        let copy = request();
        let before = saved.clone();
        let write =
            RequestWrite::capture(&mut saved, &RequestOutputs::default(), &id, copy).unwrap();
        let result = write.complete(&mut saved, |key| {
            assert_eq!(key, id);
            anyhow::bail!("read conflict")
        });
        assert_eq!(result.unwrap_err().to_string(), "read conflict");
        assert_eq!(saved, before);
    }
}
