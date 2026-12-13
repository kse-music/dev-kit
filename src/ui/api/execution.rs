use super::*;

#[derive(Default)]
pub(super) struct Execution {
    pub(super) steps: Vec<Step>,
    pub(super) batch_run: bool,
    pub(super) batch_names: Vec<String>,
    pub(super) batch_end: BatchEnd,
    session: Arc<Session>,
    pub(super) busy: bool,
    cancel: Arc<AtomicBool>,
    pub(super) generation: u64,
}

impl Execution {
    pub(super) fn cancel(&mut self) {
        if self.busy && self.batch_run {
            self.batch_end = BatchEnd::Cancelled;
        }
        self.cancel.store(true, Ordering::Relaxed);
        self.generation += 1;
        self.busy = false;
    }
}
impl Drop for Execution {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl RequestOutputs {
    fn begin_run(&mut self, requests: &[api::Request], saved: &SavedApi) {
        for request in requests {
            self.assertion_checks.remove(&request.id);
            if self
                .saved_output_load
                .as_ref()
                .is_some_and(|(id, _)| id == &request.id)
            {
                self.saved_output_load = None;
            }
            if saved.deferred_outputs.contains(&request.id) {
                self.handled_saved_outputs.insert(request.id.clone());
            }
            self.deferred_assertions.remove(&request.id);
            self.responses.remove(&request.id);
            self.batch_responses.remove(&request.id);
            self.verdicts.remove(&request.id);
            self.request_errors.remove(&request.id);
        }
        self.clear_inactive_batch_response(saved.active_request.as_deref());
    }

    fn record(&mut self, step: &Step, body: Option<&BatchBody>) {
        if let Some(response) = &step.response {
            if let Some(body) = body {
                self.batch_responses.insert(
                    step.request.id.clone(),
                    BatchResponse {
                        metadata: response.clone(),
                        body: body.clone(),
                    },
                );
            } else {
                self.responses
                    .insert(step.request.id.clone(), response.clone());
            }
        }
        self.verdicts
            .insert(step.request.id.clone(), step.verdicts.clone());
        if let Some(error) = &step.error {
            self.request_errors
                .insert(step.request.id.clone(), error.clone());
        }
    }
}

impl ApiState {
    fn begin_run(&mut self, requests: &[api::Request], batch: bool) {
        self.outputs.begin_run(requests, &self.saved);
        self.execution.cancel();
        self.execution.batch_run = batch;
        self.execution.batch_names = if batch {
            self.response_display.view = "results".into();
            requests
                .iter()
                .map(|request| request.name.clone())
                .collect()
        } else {
            Vec::new()
        };
        self.execution.batch_end = BatchEnd::Running;
        self.execution.cancel = Arc::new(AtomicBool::new(false));
        self.execution.busy = true;
        self.message = format!("正在执行 {} 个请求…", requests.len());
        self.error = false;
        self.execution.steps.clear();
    }

    fn record_step(&mut self, step: Step, body: Option<&BatchBody>, passed: usize) -> api::History {
        let entry = step.history();
        self.outputs.record(&step, body);
        self.execution.steps.push(step);
        self.message = format!(
            "正在执行：已完成 {}，其中 {passed} 个通过",
            self.execution.steps.len()
        );
        entry
    }

    fn finish_run(&mut self, passed: usize, error: Option<anyhow::Error>) {
        self.execution.busy = false;
        self.execution.batch_end = if error.is_some() {
            BatchEnd::Failed
        } else if self.execution.steps.len() < self.execution.batch_names.len() {
            BatchEnd::Stopped
        } else {
            BatchEnd::Completed
        };
        self.message = format!("执行完成：{passed}/{} 通过", self.execution.steps.len());
        self.error = passed != self.execution.steps.len();
        if let Some(error) = error {
            self.result(Err(error));
        }
    }
}

impl ApiActions<'_> {
    pub(in crate::ui) fn request_to_run(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Option<api::Request> {
        if self.api.editor.is_none()
            || self.api.page != Page::Requests
            || self.api.history.detail.is_some()
            || self.api.resource.is_some()
            || self.api.action.is_some()
        {
            return None;
        }
        if let Err(error) = self.sync_request(false, window, cx) {
            self.api.result(Err(error));
            cx.notify();
            return None;
        }
        self.api.request().cloned()
    }
}

impl ApiState {
    fn spawn_transport(
        &self,
        requests: Vec<api::Request>,
        batch: bool,
        stop_on_failure: bool,
    ) -> Result<futures::channel::mpsc::UnboundedReceiver<ApiEvent>> {
        let cancel = self.execution.cancel.clone();
        let settings = self.saved.settings.clone();
        let variables = self.saved.environment_variables().to_vec();
        let session = self.execution.session.clone();
        let batch_body_buffer = self.outputs.batch_body_buffer.clone();
        let (sender, receiver) = futures::channel::mpsc::unbounded();
        std::thread::Builder::new()
            .name("devkit-api".into())
            .spawn(move || {
                let mut spool_error = None;
                api::transport::run_each_step(
                    &session,
                    &settings,
                    &variables,
                    requests,
                    stop_on_failure,
                    &cancel,
                    |mut step| {
                        let mut body = None;
                        if batch && let Some(response) = &mut step.response {
                            match BatchBody::spool(response, &batch_body_buffer) {
                                Ok(stored) => body = stored,
                                Err(error) => spool_error = Some(error),
                            }
                        }
                        sender.unbounded_send(ApiEvent::Step(step, body)).is_ok()
                            && spool_error.is_none()
                    },
                );
                let _ = sender.unbounded_send(ApiEvent::Done(spool_error));
            })?;
        Ok(receiver)
    }
}

impl ApiActions<'_> {
    pub(in crate::ui) fn run(
        &mut self,
        requests: Vec<api::Request>,
        batch: bool,
        stop_on_failure: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if self.api.execution.busy || requests.is_empty() {
            return;
        }
        self.api.begin_run(&requests, batch);
        self.refresh_output(window, cx);
        let generation = self.api.execution.generation;
        let mut receiver = match self.api.spawn_transport(requests, batch, stop_on_failure) {
            Ok(receiver) => receiver,
            Err(error) => {
                self.api.execution.busy = false;
                self.api.execution.batch_run = false;
                self.refresh_output(window, cx);
                self.api.result(Err(error));
                cx.notify();
                return;
            }
        };
        cx.spawn_in(window, async move |view, cx| {
            let mut finished = false;
            let mut passed = 0;
            while let Some(event) = receiver.next().await {
                let done = matches!(event, ApiEvent::Done(_));
                finished |= done;
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.api.execution.generation != generation {
                        return;
                    }
                    match event {
                        ApiEvent::Step(step, body) => {
                            passed += usize::from(step.passed());
                            let is_active_request =
                                this.api.saved.active_request.as_ref() == Some(&step.request.id);
                            let entry = this.api.record_step(step, body.as_ref(), passed);
                            if is_active_request {
                                this.api_actions().refresh_output(window, cx);
                            }
                            this.api_write_history(
                                HistoryMutation::Append(entry, body),
                                window,
                                cx,
                            );
                        }
                        ApiEvent::Done(error) => {
                            this.api.finish_run(passed, error);
                        }
                    }
                    cx.notify();
                });
            }
            if !finished {
                let _ = view.update_in(cx, |this, _, cx| {
                    if this.api.execution.generation == generation {
                        this.api.execution.busy = false;
                        this.api.execution.batch_end = BatchEnd::Failed;
                        this.api.message = "HTTP 后台任务异常终止".into();
                        this.api.error = true;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }
}
