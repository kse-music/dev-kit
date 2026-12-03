use super::*;
use devkit::workspace::{HistoryChange, HistoryPage};

#[derive(Default)]
pub(super) struct HistoryList {
    pub(super) page: usize,
    pub(super) data: HistoryPage,
    pub(super) error: Option<String>,
    pub(super) scroll: ScrollHandle,
    load: Option<HistoryPageLoad>,
}

impl HistoryList {
    pub(super) fn loading(&self) -> bool {
        self.load.is_some()
    }
}

struct HistoryPageLoad {
    _task: Task<()>,
    cancel: Arc<AtomicBool>,
}

impl Drop for HistoryPageLoad {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

pub(super) struct HistoryDetail {
    pub(super) entry: api::History,
    pub(super) section: &'static str,
    pub(super) name: Entity<InputState>,
    pub(super) method: Entity<InputState>,
    pub(super) address: Entity<InputState>,
    pub(super) raw_headers: Entity<EditorState>,
    pub(super) show_raw_headers: bool,
    pub(super) body: Entity<EditorState>,
    pub(super) response: ResponseDisplay,
}

impl Workbench {
    pub(crate) fn cancel_api_history_loads(&mut self) {
        self.api.history_list.load = None;
        self.api.history_load = None;
    }

    pub(super) fn api_set_history_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.api.history_open = open;
        if open {
            self.api_history_page(0, window, cx);
        } else {
            self.cancel_api_history_loads();
            if self.api.history_detail.take().is_some() {
                self.api.selected_history = None;
                self.api.focus(window, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn refresh_api_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module == Module::Http && self.api.history_open {
            self.api_history_page(self.api.history_list.page, window, cx);
        }
    }

    pub(super) fn api_history_page(
        &mut self,
        page: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let list = &mut self.api.history_list;
        list.load = None;
        list.page = page;
        list.error = None;
        list.data = HistoryPage::default();
        list.scroll.set_offset(point(px(0.), px(0.)));
        let reader = match self.store.history_reader() {
            Ok(reader) => reader,
            Err(error) => {
                list.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let query = self.api.search.read(cx).value().to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        let task_cancel = cancel.clone();
        let task = cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_spawn(async move { reader.page(&query, page, &task_cancel) })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.api.history_list.load = None;
                match result {
                    Ok(data) if data.entries.is_empty() && page > 0 => {
                        this.api_history_page(page - 1, window, cx);
                    }
                    Ok(data) => this.api.history_list.data = data,
                    Err(error) => {
                        this.api.history_list.error =
                            Some(format!("{}：{error:#}", tr("读取执行历史失败")))
                    }
                }
                cx.notify();
            });
        });
        list.load = Some(HistoryPageLoad {
            _task: task,
            cancel,
        });
        cx.notify();
    }

    pub(super) fn api_write_history(&mut self, history: HistoryChange<'_>) -> Result<()> {
        self.save_workspace_data_with_history(
            self.database.snapshot(),
            self.api.snapshot(),
            Some(history),
        )
    }

    pub(super) fn api_load_history_entry(
        &mut self,
        id: &str,
        restore: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.api.history_load = None;
        let reader = match self.store.history_reader() {
            Ok(reader) => reader,
            Err(error) => {
                self.api.result(Err(error));
                cx.notify();
                return;
            }
        };
        let id = id.to_owned();
        self.api.history_load = Some(cx.spawn_in(window, async move |view, cx| {
            let result = cx.background_spawn(async move { reader.entry(&id) }).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.api.history_load = None;
                match result {
                    Ok(entry) if restore => this.api_restore_history_entry(entry, window, cx),
                    Ok(entry) => this.api_show_history_detail(entry, window, cx),
                    Err(error) => this.api.result(Err(error.context(tr("读取执行历史失败")))),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn api_show_history_detail(
        &mut self,
        entry: api::History,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = &entry.request;
        let response = entry.output.response.as_ref();
        let mut view = self.api.saved.settings.response_view.as_str();
        if view == "pretty" && response.is_some_and(response_has_binary_body) {
            view = "hex";
        }
        let mut response_display = ResponseDisplay::new(view, window, cx);
        let result =
            response_display.refresh(response, false, self.preview_directory.path(), window, cx);
        let raw_headers = request
            .raw_headers
            .clone()
            .unwrap_or_else(|| raw_header_text(&request.headers));
        let body = if request.body.kind == BodyKind::Binary {
            request
                .body
                .binary
                .as_deref()
                .map(api::preview::hex)
                .unwrap_or_default()
        } else {
            request.body.text.clone()
        };
        let detail = HistoryDetail {
            section: "Params",
            name: cx.new(|cx| InputState::new(window, cx).default_value(request.name.clone())),
            method: cx.new(|cx| InputState::new(window, cx).default_value(request.method.clone())),
            address: cx
                .new(|cx| InputState::new(window, cx).default_value(request_address(request))),
            raw_headers: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("text")
                    .line_number(false)
                    .default_value(raw_headers)
            }),
            show_raw_headers: request.raw_headers.is_some(),
            body: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(body_language(request.body.kind))
                    .default_value(body)
            }),
            response: response_display,
            entry,
        };
        self.api.selected_history = Some(detail.entry.id.clone());
        self.api.history_detail = Some(detail);
        self.api.message.clear();
        self.api.error = false;
        self.api.result(result);
        self.api.focus(window, cx);
        cx.notify();
    }
}
