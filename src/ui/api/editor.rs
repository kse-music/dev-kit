use super::*;

impl RequestEditor {
    pub(super) fn new(
        request: &api::Request,
        methods: &[String],
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let mut subscriptions = Vec::new();
        let change = Change::Request(request.id.clone(), false);
        let mut methods = methods.to_vec();
        if !methods.contains(&request.method) {
            methods.push(request.method.clone());
        }
        let selected = methods
            .iter()
            .position(|s| s == &request.method)
            .unwrap_or(0);
        let body_kind = choice(
            BodyKind::ALL.iter().map(|k| tr(k.label()).into()).collect(),
            BodyKind::ALL
                .iter()
                .position(|&k| k == request.body.kind)
                .unwrap_or(0),
            change.clone(),
            &mut subscriptions,
            window,
            cx,
        );
        Self {
            id: request.id.clone(),
            name: input(
                request.name.clone(),
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            url: input(
                request_address(request),
                Change::Request(request.id.clone(), true),
                &mut subscriptions,
                window,
                cx,
            ),
            method: choice(
                methods.iter().map(|s| s.clone().into()).collect(),
                selected,
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            body_kind,
            body: editor(
                request.body.text.clone(),
                body_language(request.body.kind),
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            raw_headers: editor(
                request
                    .raw_headers
                    .clone()
                    .unwrap_or_else(|| raw_header_text(&request.headers)),
                "text",
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            raw: request.raw_headers.is_some(),
            path_values: request
                .path_params
                .iter()
                .map(|field| {
                    let value = input(
                        field.value.clone(),
                        change.clone(),
                        &mut subscriptions,
                        window,
                        cx,
                    );
                    value.update(cx, |state, cx| {
                        state.set_placeholder(tr("填写路径参数"), window, cx);
                        state.set_masked(field.sensitive(), window, cx);
                    });
                    value
                })
                .collect(),
            query: request
                .query
                .iter()
                .map(|f| {
                    row(
                        "query",
                        f.clone(),
                        change.clone(),
                        &mut subscriptions,
                        window,
                        cx,
                    )
                })
                .collect(),
            headers: request
                .headers
                .iter()
                .map(|f| {
                    row(
                        "headers",
                        f.clone(),
                        change.clone(),
                        &mut subscriptions,
                        window,
                        cx,
                    )
                })
                .collect(),
            form: request
                .body
                .fields
                .iter()
                .map(|f| {
                    row(
                        "form",
                        f.clone(),
                        change.clone(),
                        &mut subscriptions,
                        window,
                        cx,
                    )
                })
                .collect(),
            assertions: request
                .assertions
                .iter()
                .map(|a| assertion(a.clone(), change.clone(), &mut subscriptions, window, cx))
                .collect(),
            _subscriptions: subscriptions,
        }
    }

    fn update_request(
        &mut self,
        r: &mut api::Request,
        url_changed: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Result<()> {
        for row in self
            .headers
            .iter_mut()
            .chain(&mut self.query)
            .chain(&mut self.form)
        {
            if row.read(cx).sensitive() {
                row.value.secret = true;
            }
        }
        r.name = self.name.read(cx).value().into();
        r.method = self
            .method
            .read(cx)
            .selected_value()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "GET".into());
        if url_changed {
            let previous: Vec<_> = self.query.iter().map(|f| f.read(cx)).collect();
            r.query.clear();
            r.set_url(self.url.read(cx).value().as_ref());
            if api::query_string(&previous) == api::query_string(&r.query) {
                r.query = previous;
            } else {
                for field in &mut r.query {
                    field.secret = previous
                        .iter()
                        .any(|old| old.secret && old.name == field.name);
                }
                let change = Change::Request(self.id.clone(), false);
                self.query = r
                    .query
                    .iter()
                    .map(|f| {
                        row(
                            "query",
                            f.clone(),
                            change.clone(),
                            &mut self._subscriptions,
                            window,
                            cx,
                        )
                    })
                    .collect();
            }
        } else {
            r.query = self.query.iter().map(|f| f.read(cx)).collect();
            let query = api::query_string(&r.query);
            let url = if query.is_empty() {
                r.url.clone()
            } else {
                format!("{}?{query}", r.url)
            };
            if self.url.read(cx).value().as_ref() != url {
                self.url.update(cx, |s, cx| s.set_value(url, window, cx));
            }
        }
        for (field, input) in r.path_params.iter_mut().zip(&self.path_values) {
            field.value = input.read(cx).value().into();
        }
        let headers = if self.raw {
            let source = self.raw_headers.read(cx).value().to_string();
            r.raw_headers = Some(source.clone());
            updated_raw_headers(&source, &r.headers)
        } else {
            r.raw_headers = None;
            Ok(self.headers.iter().map(|f| f.read(cx)).collect())
        };
        r.body.kind = BodyKind::ALL[self
            .body_kind
            .read(cx)
            .selected_index(cx)
            .map(|i| i.row)
            .unwrap_or(0)];
        let language = body_language(r.body.kind);
        if self.body.read(cx).language_name().as_ref() != language {
            self.body
                .update(cx, |s, cx| s.set_highlighter(language, cx));
        }
        r.body.text = self.body.read(cx).value().into();
        r.body.fields = self.form.iter().map(|f| f.read(cx)).collect();
        r.assertions = self.assertions.iter().map(|a| a.read(cx)).collect();
        for row in self.query.iter().chain(&self.form) {
            let secret = row.read(cx).sensitive();
            row.input
                .update(cx, |s, cx| s.set_masked(secret, window, cx));
        }
        r.headers = headers?;
        Ok(())
    }
}
impl Workbench {
    pub(super) fn api_sync_request(
        &mut self,
        url_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(e) = &mut self.api.editor else {
            return Ok(());
        };
        let r = if let Some(saved) = self.api.saved.requests.iter().find(|r| r.id == e.id) {
            self.api.edited.get_or_insert_with(|| saved.clone())
        } else {
            return Ok(());
        };
        e.update_request(r, url_changed, window, cx)
    }
    pub(super) fn api_changed(
        &mut self,
        change: Change,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match change {
            Change::Request(id, url_changed) => {
                if self.api.editor.as_ref().is_none_or(|e| e.id != id) {
                    return;
                }
                let previous = self.api.request().map(|r| r.assertions.clone());
                let result = self.api_sync_request(url_changed, window, cx);
                self.api.result(result);
                if self.api.execution.busy {
                    self.api.message = "编辑已取消正在执行的请求，结果不会覆盖当前内容".into();
                }
                self.api.execution.cancel();
                if previous.as_ref() != self.api.request().map(|r| &r.assertions) {
                    self.api_revalidate(cx);
                }
            }
            Change::Environment => {
                self.api.message.clear();
                self.api.error = false;
                if let Some(e) = &mut self.api.environment {
                    for row in &mut e.rows {
                        if row.read(cx).sensitive() {
                            row.value.secret = true;
                        }
                        let secret = row.read(cx).sensitive();
                        row.input
                            .update(cx, |s, cx| s.set_masked(secret, window, cx));
                    }
                }
            }
            Change::ImportUrl => self.api.transfer_error = None,
            Change::Search => {
                self.api.search_collapsed.clear();
                if self.api.history_open {
                    self.api_search_history(window, cx);
                }
            }
            Change::General => (),
        }
        cx.notify();
    }
    pub(super) fn api_revalidate(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.api.request() else {
            return;
        };
        let id = request.id.clone();
        let assertions = request.assertions.clone();
        self.api.assertion_checks.remove(&id);
        let Some(response) = self.api.responses.get(&id).cloned() else {
            if self.api.needs_saved_output(&id) || self.api.batch_responses.contains_key(&id) {
                self.api.deferred_assertions.insert(id);
            }
            return;
        };
        let variables = self.api.saved.environment_variables().to_vec();
        let target = id.clone();
        let active = Arc::new(AtomicBool::new(true));
        let current = active.clone();
        let task = cx.spawn(async move |view, cx| {
            let evaluation = current.clone();
            let verdicts = cx
                .background_spawn(async move {
                    api::assertions::evaluate_all_while(&assertions, &response, &variables, || {
                        evaluation.load(Ordering::Relaxed)
                    })
                })
                .await;
            if let Some(verdicts) = verdicts {
                let _ = view.update(cx, |this, cx| {
                    if current.load(Ordering::Relaxed) {
                        this.api.assertion_checks.remove(&target);
                        this.api.verdicts.insert(target, verdicts);
                        cx.notify();
                    }
                });
            }
        });
        self.api.assertion_checks.insert(
            id,
            AssertionCheck {
                active,
                _task: task,
            },
        );
    }
    pub(super) fn api_assertion_environment_changed(
        &mut self,
        previous: &[ApiField],
        cx: &mut Context<Self>,
    ) {
        let variables = self.api.saved.environment_variables();
        if previous != variables
            && self.api.request().is_some_and(|request| {
                request
                    .assertions
                    .iter()
                    .filter(|rule| rule.enabled && rule.expected.contains("${"))
                    .any(|rule| {
                        let expand = |fields| {
                            api::expand_variables(&rule.expected, fields).map_err(|e| e.to_string())
                        };
                        expand(previous) != expand(variables)
                    })
            })
        {
            self.api_revalidate(cx);
        }
    }
    pub(super) fn api_add_row(&mut self, kind: &str, window: &mut Window, cx: &mut Context<Self>) {
        if kind == "environment" {
            if let Some(e) = &mut self.api.environment {
                e.rows.push(row(
                    "environment",
                    ApiField::default(),
                    Change::Environment,
                    &mut e._subscriptions,
                    window,
                    cx,
                ));
            }
            self.api_changed(Change::Environment, window, cx);
            return;
        }
        if let Some(e) = &mut self.api.editor {
            let change = Change::Request(e.id.clone(), false);
            if kind == "assertion" {
                e.assertions.push(assertion(
                    Assertion::default(),
                    change.clone(),
                    &mut e._subscriptions,
                    window,
                    cx,
                ));
            } else {
                let r = row(
                    kind,
                    ApiField::default(),
                    change.clone(),
                    &mut e._subscriptions,
                    window,
                    cx,
                );
                match kind {
                    "query" => e.query.push(r),
                    "headers" => e.headers.push(r),
                    _ => e.form.push(r),
                }
            }
            self.api_changed(change, window, cx);
        }
    }
    pub(super) fn api_edit_row(
        &mut self,
        kind: &str,
        index: usize,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = self.api.editor.as_mut();
        let rows = if kind == "environment" {
            self.api.environment.as_mut().map(|e| &mut e.rows)
        } else {
            e.map(|e| match kind {
                "query" => &mut e.query,
                "headers" => &mut e.headers,
                _ => &mut e.form,
            })
        };
        if let Some(rows) = rows {
            if index >= rows.len() {
                return;
            }
            if action == "delete" {
                rows.remove(index);
            } else {
                let r = &mut rows[index];
                match action {
                    "enabled" => r.value.enabled = !r.value.enabled,
                    "secret" if kind == "environment" => {
                        r.value.secret = !r.value.secret;
                        r.input
                            .update(cx, |s, cx| s.set_masked(r.value.sensitive(), window, cx));
                    }
                    "encoded-name" => r.value.name_encoded = !r.value.name_encoded,
                    "encoded-value" => r.value.value_encoded = !r.value.value_encoded,
                    "file" => r.value.file = !r.value.file,
                    _ => (),
                }
            }
        }
        let change = if kind == "environment" {
            Change::Environment
        } else {
            Change::Request(
                self.api
                    .editor
                    .as_ref()
                    .map(|e| e.id.clone())
                    .unwrap_or_default(),
                false,
            )
        };
        self.api_changed(change, window, cx);
    }
}
