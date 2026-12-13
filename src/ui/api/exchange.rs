use super::*;

impl ApiActions<'_> {
    pub(super) fn file_import(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        let Some(form) = &mut self.api.import else {
            return;
        };
        if form.busy() || form.source != Some(ImportSource::File) {
            return;
        }
        let prompt = dialogs::open_file("导入 API 文件", cx);
        form.picker = Some(cx.spawn_in(window, async move |view, cx| {
            let selected = prompt.await;
            let _ = view.update_in(cx, |this, _, cx| {
                let Some(form) = &mut this.api.import else {
                    return;
                };
                form.picker = None;
                match selected {
                    Ok(Some(file)) => {
                        form.file = Some(file);
                        this.api.transfer_error = None;
                    }
                    Ok(None) => {}
                    Err(error) => this
                        .api
                        .transfer_result(Err(error).context(tr("打开文件失败"))),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn import_apply(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        let Some(form) = &mut self.api.import else {
            return;
        };
        let Some(format) = form.format.filter(|_| !form.busy()) else {
            return;
        };
        let url = self.api.import_url.read(cx).value().trim().to_owned();
        let file = match form.source {
            Some(ImportSource::File) if form.file.is_some() => form.file.clone(),
            Some(ImportSource::Url) if !url.is_empty() => None,
            _ => return,
        };
        let replace = form.replace;
        let cancel = form.cancel.clone();
        let settings = self.api.saved.settings.clone();
        let (sender, receiver) = oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("devkit-api-import".into())
            .spawn(move || {
                let result = (|| -> Result<ImportReport> {
                    let (source, document_url) = if let Some(file) = file {
                        (
                            std::fs::read_to_string(file).context("读取 API 导入文件失败")?,
                            None,
                        )
                    } else {
                        let request = api::Request {
                            url,
                            method: "GET".into(),
                            cookies: false,
                            ..api::Request::default()
                        };
                        let response =
                            Session::default().execute(&request, &settings, &[], &cancel)?;
                        ensure!(
                            (200..300).contains(&response.status),
                            "导入地址返回 HTTP {}",
                            response.status
                        );
                        let document_url =
                            url::Url::parse(&response.url).context("导入文档地址无效")?;
                        (response.text(), Some(document_url))
                    };
                    api::exchange::import_as(&source, document_url.as_ref(), format)
                })();
                let _ = sender.send(result);
            });
        if let Err(error) = spawned {
            self.api
                .transfer_result(Err(error).context(tr("无法启动导入")));
            cx.notify();
            return;
        }
        self.api.transfer_error = None;
        form.worker = Some(cx.spawn_in(window, async move |view, cx| {
            let result = receiver
                .await
                .context(tr("导入任务异常结束"))
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(form) = &mut this.api.import else {
                    return;
                };
                form.worker = None;
                let result =
                    result.and_then(|report| this.api_commit_import(report, replace, window, cx));
                if let Err(error) = result {
                    this.api.transfer_result(Err(error));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Workbench {
    fn api_commit_import(
        &mut self,
        report: ImportReport,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let mut saved = self.api.snapshot();
        let active = saved.active_request.clone();
        let tabs = saved.open_tabs.clone();
        api::exchange::merge(&mut saved, &report, replace)?;
        ensure!(
            !self.api.request_changed()
                || saved
                    .requests
                    .iter()
                    .any(|request| Some(&request.id) == active.as_ref()),
            "{}",
            tr("同名项目中有未保存的请求，请先保存请求或取消覆盖")
        );
        let warnings = report.warnings;
        self.api_write_requests(saved, window, cx, move |this, result, window, cx| {
            if let Err(error) = result.context(tr("保存导入结果失败")) {
                this.api.transfer_result(Err(error));
                return;
            }
            this.api.execution.cancel();
            this.api_actions().close_overlay();
            this.api_actions()
                .reconcile_requests(active, tabs, window, cx);
            this.api.focus(window, cx);
            this.api.message = tr("导入成功").into();
            if !warnings.is_empty() {
                this.api.message.push('\n');
                this.api.message.push_str(&warnings.join("\n"));
            }
        });
        Ok(())
    }
}

impl ApiActions<'_> {
    pub(super) fn export_apply(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        let Some(form) = &mut self.api.export else {
            return;
        };
        if form.projects.is_empty() || form.save.is_some() {
            return;
        }
        let source =
            match api::exchange::export_projects(&self.api.saved, &form.projects, form.format) {
                Ok(source) => source,
                Err(error) => {
                    self.api.transfer_result(Err(error));
                    cx.notify();
                    return;
                }
            };
        self.api.transfer_error = None;
        let prompt = dialogs::save_file(form.format.export_filename(), cx);
        form.save = Some(cx.spawn_in(window, async move |view, cx| {
            let selected = prompt.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(form) = &mut this.api.export else {
                    return;
                };
                form.save = None;
                let result = selected
                    .and_then(|path| {
                        path.map(|path| write_api_file(&path, source.as_bytes()))
                            .transpose()
                    })
                    .context(tr("保存导出文件失败"));
                match result {
                    Ok(Some(())) => {
                        this.api_actions().close_overlay();
                        this.api.focus(window, cx);
                        this.api.message = tr("导出成功").into();
                    }
                    Ok(None) => {}
                    Err(error) => this.api.transfer_result(Err(error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn save_bytes(
        &mut self,
        bytes: impl AsRef<[u8]> + Send + 'static,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let prompt = dialogs::save_file(name, cx);
        cx.spawn_in(window, async move |view, cx| {
            let selected = match prompt.await {
                Ok(Some(path)) => {
                    let _ = view.update_in(cx, |this, _, cx| {
                        this.api.file_saves += 1;
                        cx.notify();
                    });
                    let result = cx
                        .background_spawn(async move { write_api_file(&path, bytes.as_ref()) })
                        .await;
                    let _ = view.update_in(cx, |this, _, _| this.api.file_saves -= 1);
                    result.map(|()| true)
                }
                Ok(None) => Ok(false),
                Err(error) => Err(error),
            };
            let _ = view.update_in(cx, |this, _, cx| {
                match selected {
                    Ok(true) => {
                        this.api.message = "文件已保存".into();
                        this.api.error = false;
                    }
                    Ok(false) => {}
                    Err(error) => this.api.result(Err(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn pick_upload(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let generation = self.api.execution.generation;
        let Some(request_id) = self.api.saved.active_request.clone() else {
            return;
        };
        let prompt = dialogs::open_file("选择上传文件", cx);
        cx.spawn_in(window, async move |view, cx| {
            let selected = prompt.await;
            let _ = view.update_in(cx, |this, window, cx| {
                if this.api.execution.generation != generation
                    || this.api.saved.active_request.as_ref() != Some(&request_id)
                {
                    return;
                }
                let result = (|| -> Result<()> {
                    if let Some(path) = selected? {
                        if let Some(index) = index {
                            if let Some(row) =
                                this.api.editor.as_mut().and_then(|e| e.form.get_mut(index))
                            {
                                row.value.path = Some(path);
                            }
                        } else if let Some(r) = this.api.request_mut(&request_id) {
                            r.body.path = Some(path);
                            r.body.binary = None;
                        }
                        this.api_actions().changed(
                            Change::Request(request_id.clone(), false),
                            window,
                            cx,
                        );
                    }
                    Ok(())
                })();
                this.api.result(result);
                cx.notify();
            });
        })
        .detach();
    }
}
