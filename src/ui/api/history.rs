use super::*;
use chrono::{Local, NaiveDate, TimeZone, Utc};
use devkit::workspace::{HistoryChange, HistoryCursor, HistoryPage, HistoryRange, HistoryWriter};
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
pub(super) struct HistoryState {
    pub(super) open: bool,
    pub(super) writes: HistoryWrites,
    pub(super) list: HistoryList,
    pub(super) detail_load: Option<Task<()>>,
    pub(super) selected: Option<String>,
    pub(super) detail: Option<HistoryDetail>,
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

impl ApiActions<'_> {
    pub(super) fn open_history_dates(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        if self.api.history.list.dates.is_none() {
            let field = |cx: &mut Context<Workbench>, window: &mut Window| {
                cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM-DD"))
            };
            self.api.history.list.dates = Some(HistoryDates {
                start: field(cx, window),
                end: field(cx, window),
                applied: None,
                error: None,
            });
        }
        cx.notify();
    }
}

fn history_range(start: &str, end: &str) -> Result<(NaiveDate, NaiveDate, HistoryRange)> {
    let parse = |input: &str| {
        NaiveDate::parse_from_str(input.trim(), "%Y-%m-%d")
            .context(tr("请输入有效日期，格式为 YYYY-MM-DD。"))
    };
    let start = parse(start)?;
    let end = parse(end)?;
    let midnight = |date: NaiveDate| {
        Local
            .from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
            .earliest()
            .map(|instant| instant.with_timezone(&Utc))
            .context(tr("该日期的本地时间不存在。"))
    };
    let end_boundary = end.succ_opt().context(tr("结束日期超出可用范围。"))?;
    Ok((
        start,
        end,
        HistoryRange::new(midnight(start)?, midnight(end_boundary)?)?,
    ))
}

impl ApiActions<'_> {
    pub(super) fn apply_history_dates(
        &mut self,
        enable: bool,
        window: &Window,
        cx: &mut Context<Workbench>,
    ) {
        let list = &mut self.api.history.list;
        let Some(dates) = &mut list.dates else { return };
        let parsed = if enable {
            history_range(&dates.start.read(cx).value(), &dates.end.read(cx).value()).map(Some)
        } else {
            Ok(None)
        };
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
        self.history_page(0, window, cx);
    }
}

impl HistoryMutation {
    fn write(&self, writer: &HistoryWriter) -> Result<()> {
        match self {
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
            HistoryMutation::ClearRange(range) => writer.write(HistoryChange::ClearRange(range)),
        }
    }
}

impl HistoryState {
    fn committed(&mut self, change: &HistoryMutation) {
        self.writes.queue.pop_front();
        match change {
            HistoryMutation::Clear | HistoryMutation::ClearRange(_) => {
                self.selected = None;
                self.detail = None;
                self.list.page = 0;
            }
            HistoryMutation::Delete(id) if self.selected.as_ref() == Some(id) => {
                self.selected = None;
                self.detail = None;
            }
            _ => {}
        }
    }

    pub(super) fn cancel_loads(&mut self) {
        self.list.load = None;
        self.list.last_search_input = None;
        self.detail_load = None;
    }
}

impl ApiActions<'_> {
    pub(super) fn set_history_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        self.api.history.open = open;
        if open {
            self.history_page(0, window, cx);
        } else {
            self.api.history.cancel_loads();
            if self.api.history.detail.take().is_some() {
                self.api.history.selected = None;
                self.api.focus(window, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn refresh_history(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        if self.active && self.api.history.open {
            self.history_page(self.api.history.list.page, window, cx);
        }
    }

    pub(super) fn history_page(
        &mut self,
        page: usize,
        window: &Window,
        cx: &mut Context<Workbench>,
    ) {
        self.load_history_page(page, false, window, cx);
    }

    pub(super) fn search_history(&mut self, window: &Window, cx: &mut Context<Workbench>) {
        let now = cx.background_executor().now();
        let list = &mut self.api.history.list;
        let previous = list.last_search_input.take();
        let typing = !self.api.browser.search.read(cx).value().is_empty();
        list.last_search_input = typing.then_some(now);
        let delay = typing
            && previous.is_some_and(|previous| now.duration_since(previous) < HISTORY_SEARCH_DELAY);
        self.load_history_page(0, delay, window, cx);
    }

    fn load_history_page(
        &mut self,
        page: usize,
        delay_search: bool,
        window: &Window,
        cx: &mut Context<Workbench>,
    ) {
        let list = &mut self.api.history.list;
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
        let query = self.api.browser.search.read(cx).value().to_string();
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
                this.api.history.list.load = None;
                match result {
                    Ok(data) if data.entries.is_empty() && page > 0 => {
                        this.api_actions().history_page(page - 1, window, cx);
                    }
                    Ok(data) => {
                        let list = &mut this.api.history.list;
                        list.cursors.retain(|index, _| *index <= page);
                        if let Some(next) = &data.next {
                            list.cursors.insert(page + 1, next.clone());
                        }
                        list.data = data;
                    }
                    Err(error) => {
                        this.api.history.list.error =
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
}

impl Workbench {
    pub(super) fn api_write_history(
        &mut self,
        change: HistoryMutation,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.api.history.writes.queue.push_back(Arc::new(change));
        self.start_history_write(window, cx);
    }

    pub(in crate::ui) fn retry_history_write(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.api.history.writes.error = None;
        self.start_history_write(window, cx);
    }

    fn start_history_write(&mut self, window: &Window, cx: &mut Context<Self>) {
        let writes = &mut self.api.history.writes;
        self.api
            .outputs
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
            let result = cx.background_spawn(async move { job.write(&writer) }).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.api.history.writes.active = false;
                if let Err(error) = result {
                    this.history_write_failed(error, cx);
                    return;
                }
                this.api.history.committed(&change);
                if !this.api.history.writes.pending() {
                    this.api_actions().refresh_history(window, cx);
                }
                this.start_history_write(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn history_write_failed(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.api.history.writes.error = Some(format!("{}：{error:#}", tr("保存执行历史失败")));
        if error.is::<SaveConflict>() {
            self.remember_workspace_recovery();
        }
        cx.notify();
    }
}

impl ApiActions<'_> {
    pub(super) fn load_history_entry(
        &mut self,
        id: &str,
        restore: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        self.api.history.detail_load = None;
        let reader = match self.store.history_reader() {
            Ok(reader) => reader,
            Err(error) => {
                self.api.result(Err(error));
                cx.notify();
                return;
            }
        };
        let id = id.to_owned();
        self.api.history.detail_load = Some(cx.spawn_in(window, async move |view, cx| {
            let result = cx.background_spawn(async move { reader.entry(&id) }).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.api.history.detail_load = None;
                match result {
                    Ok(entry) if restore => this.api_restore_history_entry(entry, window, cx),
                    Ok(entry) => this.api.show_history_detail(
                        entry,
                        this.preview_directory.path(),
                        window,
                        cx,
                    ),
                    Err(error) => this.api.result(Err(error.context(tr("读取执行历史失败")))),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl ApiState {
    fn show_history_detail(
        &mut self,
        entry: api::History,
        preview_directory: &std::path::Path,
        window: &mut Window,
        cx: &mut App,
    ) {
        let request = &entry.request;
        let response = entry.output.response.as_ref();
        let mut view = self.saved.settings.response_view.as_str();
        if view == "pretty" && response.is_some_and(response_has_binary_body) {
            view = "hex";
        }
        let mut response_display = ResponseDisplay::new(view, window, cx);
        let result = response_display.refresh(response, false, preview_directory, window, cx);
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
        self.history.selected = Some(detail.entry.id.clone());
        self.history.detail = Some(detail);
        self.message.clear();
        self.error = false;
        self.result(result);
        self.focus(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{HistoryRange, Local, TimeZone, Utc, history_range};

    #[test]
    fn filter_includes_the_whole_end_date_and_rejects_invalid_ranges() {
        let (_, _, actual) = history_range("2024-02-29", "2024-02-29").unwrap();
        let start = Local.with_ymd_and_hms(2024, 2, 29, 0, 0, 0).unwrap();
        let end = Local.with_ymd_and_hms(2024, 3, 1, 0, 0, 0).unwrap();
        assert_eq!(
            actual,
            HistoryRange::new(start.with_timezone(&Utc), end.with_timezone(&Utc)).unwrap()
        );
        assert!(history_range("2025-02-29", "2025-03-01").is_err());
        assert!(history_range("2024-03-01", "2024-02-29").is_err());
    }
}
