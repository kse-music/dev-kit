use super::*;

impl ApiState {
    pub(super) fn needs_saved_output(&self, id: &str) -> bool {
        self.saved.deferred_outputs.contains(id) && !self.handled_saved_outputs.contains(id)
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
}

impl Workbench {
    pub(super) fn api_load_active_saved_output(&mut self, window: &Window, cx: &mut Context<Self>) {
        let id = self
            .api
            .saved
            .active_request
            .as_ref()
            .filter(|id| self.workspace.module == Module::Http && self.api.needs_saved_output(id))
            .cloned();
        if self.api.saved_output_load.as_ref().map(|(id, _)| id) == id.as_ref() {
            return;
        }
        self.api.saved_output_load = None;
        let Some(id) = id else { return };
        let target = id.clone();
        let source = id.clone();
        let load = self.store.prepare_request_output();
        let task = cx.spawn_in(window, async move |view, cx| {
            let result = cx.background_spawn(async move { load(&target) }).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.api.saved_output_load = None;
                if this.workspace.module != Module::Http
                    || this.api.saved.active_request.as_ref() != Some(&source)
                {
                    return;
                }
                match result {
                    Ok(output) => {
                        this.api.handled_saved_outputs.insert(source.clone());
                        this.api.apply_saved_output(&source, &output);
                        if this.api.deferred_assertions.remove(&source) {
                            this.api_revalidate(cx);
                        }
                        this.api_refresh_output(window, cx);
                    }
                    Err(error) => this.api.result(Err(error.context("载入已保存的响应失败"))),
                }
                cx.notify();
            });
        });
        self.api.saved_output_load = Some((id, task));
    }
}
