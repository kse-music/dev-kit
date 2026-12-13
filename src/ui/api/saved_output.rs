use super::*;

impl RequestOutputs {
    pub(super) fn new(saved: &SavedApi) -> Self {
        let mut outputs = Self::default();
        for (id, output) in &saved.request_outputs {
            outputs.apply_saved_output(id, output);
        }
        outputs
    }

    pub(super) fn apply_saved_output(&mut self, id: &str, output: &api::RequestOutput) {
        if let Some(response) = &output.response {
            self.responses.insert(id.into(), response.clone());
        }
        self.verdicts.insert(id.into(), output.verdicts.clone());
        if let Some(error) = &output.error {
            self.request_errors.insert(id.into(), error.clone());
        }
    }

    pub(super) fn needs_saved_output(&self, saved: &SavedApi, id: &str) -> bool {
        saved.deferred_outputs.contains(id) && !self.handled_saved_outputs.contains(id)
    }

    pub(super) fn retain(&mut self, exists: impl Fn(&str) -> bool) {
        self.responses.retain(|id, _| exists(id));
        self.batch_responses.retain(|id, _| exists(id));
        self.verdicts.retain(|id, _| exists(id));
        self.assertion_checks.retain(|id, _| exists(id));
        self.request_errors.retain(|id, _| exists(id));
        self.handled_saved_outputs.retain(|id| exists(id));
        self.deferred_assertions.retain(|id| exists(id));
    }
}

impl ApiState {
    pub(super) fn needs_saved_output(&self, id: &str) -> bool {
        self.outputs.needs_saved_output(&self.saved, id)
    }
}

impl ApiActions<'_> {
    pub(super) fn load_active_saved_output(
        &mut self,
        window: &Window,
        cx: &mut Context<Workbench>,
    ) {
        let id = self
            .api
            .saved
            .active_request
            .as_ref()
            .filter(|id| self.active && self.api.needs_saved_output(id))
            .cloned();
        if self
            .api
            .outputs
            .saved_output_load
            .as_ref()
            .map(|(id, _)| id)
            == id.as_ref()
        {
            return;
        }
        self.api.outputs.saved_output_load = None;
        let Some(id) = id else { return };
        let target = id.clone();
        let source = id.clone();
        let load = self.store.prepare_request_output();
        let task = cx.spawn_in(window, async move |view, cx| {
            let result = cx.background_spawn(async move { load(&target) }).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.api.outputs.saved_output_load = None;
                if this.workspace.module != Module::Http
                    || this.api.saved.active_request.as_ref() != Some(&source)
                {
                    return;
                }
                match result {
                    Ok(output) => {
                        this.api
                            .outputs
                            .handled_saved_outputs
                            .insert(source.clone());
                        this.api.outputs.apply_saved_output(&source, &output);
                        if this.api.outputs.deferred_assertions.remove(&source) {
                            this.api_actions().revalidate(cx);
                        }
                        this.api_actions().refresh_output(window, cx);
                    }
                    Err(error) => this.api.result(Err(error.context("载入已保存的响应失败"))),
                }
                cx.notify();
            });
        });
        self.api.outputs.saved_output_load = Some((id, task));
    }
}
