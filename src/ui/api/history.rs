use super::*;
use chrono::{Local, NaiveDate, TimeZone, Utc};
use devkit::workspace::{HistoryChange, HistoryCursor, HistoryPage, HistoryRange};
use std::collections::VecDeque;
use std::time::Instant;

pub(super) const HISTORY_SEARCH_DELAY: Duration = Duration::from_millis(100);

pub(super) enum HistoryMutation {
    Append(api::History, Option<BatchBody>),
    Delete(String),
    Clear,
    ClearRange(HistoryRange),
}

#[derive(Default)]
pub(in crate::ui) struct HistoryWrites {
    queue: VecDeque<Arc<HistoryMutation>>,
    pub(in crate::ui) active: bool,
    pub(in crate::ui) error: Option<String>,
}

impl HistoryWrites {
    pub(in crate::ui) fn pending(&self) -> bool {
        !self.queue.is_empty()
    }
}

#[derive(Default)]
pub(super) struct HistoryList {
    pub(super) page: usize,
    pub(super) data: HistoryPage,
    pub(super) error: Option<String>,
    pub(super) scroll: ScrollHandle,
    pub(super) dates: Option<HistoryDates>,
    pub(super) range: Option<HistoryRange>,
    cursors: BTreeMap<usize, HistoryCursor>,
    load: Option<HistoryPageLoad>,
    last_search_input: Option<Instant>,
}

pub(super) struct HistoryDates {
    pub(super) start: Entity<InputState>,
    pub(super) end: Entity<InputState>,
    pub(super) applied: Option<(NaiveDate, NaiveDate)>,
    pub(super) error: Option<String>,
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
    pub(super) fn api_open_history_dates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.history_list.dates.is_none() {
            let field = |cx: &mut Context<Self>, window: &mut Window| {
                cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM-DD"))
            };
            self.api.history_list.dates = Some(HistoryDates {
                start: field(cx, window),
                end: field(cx, window),
                applied: None,
                error: None,
            });
        }
        cx.notify();
    }

    pub(super) fn api_apply_history_dates(
        &mut self,
        enable: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let list = &mut self.api.history_list;
        let Some(dates) = &mut list.dates else { return };
        let parsed = (|| -> Result<_> {
            if !enable {
                return Ok(None);
            }
            let parse = |input: &Entity<InputState>| {
                NaiveDate::parse_from_str(input.read(cx).value().trim(), "%Y-%m-%d")
                    .context(tr("请输入有效日期，格式为 YYYY-MM-DD。"))
            };
            let start = parse(&dates.start)?;
            let end = parse(&dates.end)?;
            let midnight = |date: NaiveDate| {
                Local
                    .from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
                    .earliest()
                    .map(|instant| instant.with_timezone(&Utc))
                    .context(tr("该日期的本地时间不存在。"))
            };
            let end_boundary = end.succ_opt().context(tr("结束日期超出可用范围。"))?;
            Ok(Some((
                start,
                end,
                HistoryRange::new(midnight(start)?, midnight(end_boundary)?)?,
            )))
        })();
        match parsed {
            Ok(Some((start, end, range))) => {
                dates.applied = Some((start, end));
                list.range = Some(range);
            }
            Ok(None) => {
                list.dates = None;
                list.range = None;
            }
            Err(error) => {
                dates.error = Some(error.to_string());
                cx.notify();
                return;
            }
        }
        if let Some(dates) = &mut list.dates {
            dates.error = None;
        }
        self.api_history_page(0, window, cx);
    }

    pub(crate) fn cancel_api_history_loads(&mut self) {
        self.api.history_list.load = None;
        self.api.history_list.last_search_input = None;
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
        self.api_load_history_page(page, false, window, cx);
    }

    pub(super) fn api_search_history(&mut self, window: &Window, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let list = &mut self.api.history_list;
        let previous = list.last_search_input.take();
        let typing = !self.api.search.read(cx).value().is_empty();
        list.last_search_input = typing.then_some(now);
        let delay = typing
            && previous.is_some_and(|previous| now.duration_since(previous) < HISTORY_SEARCH_DELAY);
        self.api_load_history_page(0, delay, window, cx);
    }

    fn api_load_history_page(
        &mut self,
        page: usize,
        delay_search: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let list = &mut self.api.history_list;
        list.load = None;
        list.page = page;
        list.error = None;
        list.data = HistoryPage::default();
        list.scroll.set_offset(point(px(0.), px(0.)));
        if page == 0 {
            list.cursors.clear();
        }
        let reader = match self.store.history_reader() {
            Ok(reader) => reader,
            Err(error) => {
                list.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let query = self.api.search.read(cx).value().to_string();
        let delay = (delay_search && !query.is_empty())
            .then(|| cx.background_executor().timer(HISTORY_SEARCH_DELAY));
        let range = list.range.clone();
        let cursor = list.cursors.get(&page).cloned();
        let cancel = Arc::new(AtomicBool::new(false));
        let task_cancel = cancel.clone();
        let task = cx.spawn_in(window, async move |view, cx| {
            if let Some(delay) = delay {
                delay.await;
            }
            let result = cx
                .background_spawn(async move {
                    reader.page_after(&query, range.as_ref(), page, cursor.as_ref(), &task_cancel)
                })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.api.history_list.load = None;
                match result {
                    Ok(data) if data.entries.is_empty() && page > 0 => {
                        this.api_history_page(page - 1, window, cx);
                    }
                    Ok(data) => {
                        let list = &mut this.api.history_list;
                        list.cursors.retain(|index, _| *index <= page);
                        if let Some(next) = &data.next {
                            list.cursors.insert(page + 1, next.clone());
                        }
                        list.data = data;
                    }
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

    pub(super) fn api_write_history(
        &mut self,
        change: HistoryMutation,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.api.history_writes.queue.push_back(Arc::new(change));
        self.start_history_write(window, cx);
    }

    pub(in crate::ui) fn retry_history_write(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.api.history_writes.error = None;
        self.start_history_write(window, cx);
    }

    fn start_history_write(&mut self, window: &Window, cx: &mut Context<Self>) {
        let writes = &mut self.api.history_writes;
        self.api
            .batch_body_buffer
            .set_history_pending(writes.pending());
        if self.saves.moving() || writes.active || writes.error.is_some() {
            return;
        }
        let Some(change) = writes.queue.front().cloned() else {
            return;
        };
        let writer = match self.store.history_writer() {
            Ok(writer) => writer,
            Err(error) => {
                self.history_write_failed(error, cx);
                return;
            }
        };
        writes.active = true;
        let job = change.clone();
        cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_spawn(async move {
                    match job.as_ref() {
                        HistoryMutation::Append(entry, Some(body)) => {
                            let mut entry = entry.clone();
                            Arc::make_mut(&mut entry.output)
                                .response
                                .as_mut()
                                .context("执行历史缺少批量响应")?
                                .body = body.read_for_history()?;
                            writer.append(entry)
                        }
                        HistoryMutation::Append(entry, None) => {
                            writer.write(HistoryChange::Append(std::slice::from_ref(entry)))
                        }
                        HistoryMutation::Delete(id) => writer.write(HistoryChange::Delete(id)),
                        HistoryMutation::Clear => writer.write(HistoryChange::Clear),
                        HistoryMutation::ClearRange(range) => {
                            writer.write(HistoryChange::ClearRange(range))
                        }
                    }
                })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.api.history_writes.active = false;
                if let Err(error) = result {
                    this.history_write_failed(error, cx);
                    return;
                }
                this.api.history_writes.queue.pop_front();
                match change.as_ref() {
                    HistoryMutation::Clear | HistoryMutation::ClearRange(_) => {
                        this.api.selected_history = None;
                        this.api.history_detail = None;
                        this.api.history_list.page = 0;
                    }
                    HistoryMutation::Delete(id)
                        if this.api.selected_history.as_ref() == Some(id) =>
                    {
                        this.api.selected_history = None;
                        this.api.history_detail = None;
                    }
                    _ => {}
                }
                if !this.api.history_writes.pending() {
                    this.refresh_api_history(window, cx);
                }
                this.start_history_write(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn history_write_failed(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.api.history_writes.error = Some(format!("{}：{error:#}", tr("保存执行历史失败")));
        if error.is::<SaveConflict>() {
            self.remember_workspace_recovery();
        }
        cx.notify();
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
