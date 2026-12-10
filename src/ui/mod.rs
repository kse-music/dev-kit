use devkit::{
    catalog::{Field, TOOLS, Tool},
    documents,
    engine::{Engine, Output, Request},
    preferences::{ColorPalette, GeneralPreferences, Shortcut, Shortcuts},
    workspace::{Draft, Module, Recovery, SaveConflict, Store, WindowSize, Workspace},
};
use futures::channel::oneshot;
use gpui_kit::base::{ElementExt, Placement};
use gpui_kit::component::{
    Colorize, Disableable, Icon, IndexPath, Selectable, Sizable, Theme, ThemeMode,
    button::{Button, ButtonVariants},
    input::{
        Editor, EditorState, Input, InputEvent, InputState, RangeDecoration,
        RangeDecorationCollection, RangeDecorationStyle,
    },
    resizable::{ResizableState, h_resizable, resizable_panel, v_resizable},
    select::{Select, SelectEvent, SelectState},
    text::TextView,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

mod about;
mod api;
mod database;
mod dialogs;
mod display;
mod home;
pub(crate) mod image_http;
mod model_settings;
pub(crate) mod runtime_status;
mod settings;
mod shortcuts;
mod tab_menu;
mod tools;
use display::{bilingual, tool_matches, tr, ui_px};
use settings::{SettingsCategory, settings_card, settings_card_title, settings_cards};
use tools::Tab;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

actions!(
    devkit,
    [
        OpenCommand,
        RunTool,
        CloseOverlay,
        SwitchTheme,
        RenameDatabaseGroup,
        RenameDatabaseTable,
        RefreshDatabase,
        DeleteDatabaseConnection,
        DeleteDatabaseGroup,
        DeleteDatabaseTable,
        SaveDatabaseQuery,
        NextDatabaseInlineCell,
        PreviousDatabaseInlineCell
    ]
);

type ChoiceState = SelectState<Vec<SharedString>>;
const WORKBENCH_FONT_FAMILY: &str = "Microsoft YaHei UI";
const DATABASE_SIDEBAR_EDGE_INSET: Pixels = px(4.);
const DEFAULT_WINDOW_SIZE: Size<Pixels> = size(px(1440.), px(940.));
const MIN_WINDOW_SIZE: Size<Pixels> = size(px(1050.), px(700.));

struct Job {
    request: Request,
    cancel: Arc<AtomicBool>,
    response: oneshot::Sender<anyhow::Result<Output>>,
}
struct DocumentJob {
    job: Job,
    destination: Option<PathBuf>,
    directory: PathBuf,
    dark: bool,
}

struct DraftSave {
    superseded: Arc<AtomicBool>,
    pending: bool,
}

pub struct Workbench {
    workspace: Workspace,
    store: Store,
    initial_window_size: Size<Pixels>,
    tabs: Vec<Tab>,
    active_tool_tab: Option<String>,
    database: database::DatabaseState,
    api: api::ApiState,
    settings_category: SettingsCategory,
    preferences_scroll: ScrollHandle,
    shortcut_recorder: Option<shortcuts::Recorder>,
    settings_feedback: Option<(String, bool)>,
    storage_feedback: Option<(String, bool)>,
    moving_storage: bool,
    tool_sidebar_layout: Entity<ResizableState>,
    appearance_controls: settings::AppearanceControls,
    model_settings: model_settings::ModelSettings,
    release_check: about::ReleaseCheck,
    release_install: about::ReleaseInstall,
    release_settings: about::ReleaseSettings,
    database_close_prompt: bool,
    worker: mpsc::Sender<Job>,
    document_worker: mpsc::Sender<DocumentJob>,
    focus: FocusHandle,
    search: Entity<InputState>,
    home_search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    command_open: bool,
    status: String,
    status_error: bool,
    runtime_status: Entity<runtime_status::RuntimeStatus>,
    autosave: Option<Task<()>>,
    draft_save: Option<DraftSave>,
    recovery_draft: Option<Box<Workspace>>,
    preview_directory: tempfile::TempDir,
    preview_expanded: bool,
}
#[derive(Clone, Copy)]
struct Palette {
    background: Hsla,
    panel: Hsla,
    soft: Hsla,
    border: Hsla,
    text: Hsla,
    muted: Hsla,
    accent: Hsla,
    tint: Hsla,
}
impl Palette {
    fn new(dark: bool) -> Self {
        if let Some(palette) = display::custom_palette(dark) {
            return palette;
        }
        let color = |light, dark_color| rgb(if dark { dark_color } else { light }).into();
        Self {
            background: color(0xf5f7fa, 0x14191f),
            panel: color(0xffffff, 0x1b222b),
            soft: color(0xedf1f6, 0x222c37),
            border: color(0xdfe5ed, 0x303d4b),
            text: color(0x253447, 0xe0e8f3),
            muted: color(0x697b90, 0x98a9bd),
            accent: color(0x3e6bca, 0x86adf5),
            tint: color(0xe7eefc, 0x2a3d59),
        }
    }
}

fn apply_theme(dark: bool, window: &mut Window, cx: &mut App) {
    display::set_dark(dark);
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, Some(window), cx);
    Theme::update(cx, |theme| {
        theme.font_size = ui_px(16.);
        theme.mono_font_size = ui_px(13.);
        theme.colors.overlay = hsla(0., 0., 0., if dark { 0.56 } else { 0.34 });
        if let Some(p) = display::custom_palette(dark) {
            let colors = &mut theme.colors;
            colors.background = p.panel;
            colors.foreground = p.text;
            colors.input = p.border;
            colors.border = p.border;
            colors.muted = p.soft;
            colors.muted_foreground = p.muted;
            colors.primary = p.accent;
            colors.primary_foreground = if dark { p.background } else { p.panel };
            colors.primary_hover = p.accent.opacity(0.86);
            colors.primary_active = p.accent.opacity(0.75);
            colors.secondary = p.soft;
            colors.secondary_hover = p.tint;
            colors.secondary_active = p.tint;
            colors.secondary_foreground = p.text;
            colors.accent = p.tint;
            colors.accent_foreground = p.text;
            colors.popover = p.panel.mix_oklab(p.accent, 0.08);
            colors.popover_foreground = p.text;
        }
        theme.focus_ring = false;
        theme.colors.ring = theme.colors.input;
    });
}

impl Workbench {
    pub(crate) fn open(
        store: Store,
        cx: &mut App,
    ) -> anyhow::Result<(AnyWindowHandle, Entity<Self>)> {
        let loaded = store.load_for_workbench();
        let window_size = loaded
            .as_ref()
            .ok()
            .and_then(|workspace| workspace.window_size)
            .filter(|saved| {
                saved.width.is_finite()
                    && saved.height.is_finite()
                    && saved.width > 0.
                    && saved.height > 0.
            })
            .map_or(DEFAULT_WINDOW_SIZE, |saved| {
                size(px(saved.width), px(saved.height)).max(&MIN_WINDOW_SIZE)
            });
        open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::centered(window_size, cx)),
                window_min_size: Some(MIN_WINDOW_SIZE),
                ..gpui_kit::component::TitleBar::window_options()
            },
            cx,
            |window, cx| {
                window.set_window_title("DevKit");
                cx.new(|cx| {
                    let mut view =
                        Self::with_store(store, loaded, window, cx).expect("初始化工作空间失败");
                    view.initialize_release_updates(window, cx);
                    view
                })
            },
        )
    }
    pub(crate) fn with_store(
        store: Store,
        loaded: anyhow::Result<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Self> {
        let (mut workspace, status, status_error) = match loaded {
            Ok(w) => (w, String::new(), false),
            Err(e) => (
                Workspace::default(),
                format!("{e:#}；当前使用临时工作空间，原文件保留。"),
                true,
            ),
        };
        workspace.module = Module::Home;
        shortcuts::bind_keys(&workspace.shortcuts, cx);
        if workspace.follow_system_theme {
            workspace.dark = ThemeMode::from(window.appearance()).is_dark();
        }
        let mut appearance = workspace.general;
        if workspace.follow_system_theme {
            appearance.palette = None;
        }
        display::activate(appearance);
        apply_theme(workspace.dark, window, cx);
        let (worker, receiver) = mpsc::channel::<Job>();
        let (document_worker, document_receiver) = mpsc::channel::<DocumentJob>();
        std::thread::Builder::new()
            .name("devkit-documents".into())
            .spawn(move || {
                let mut renderer = documents::Renderer::new();
                loop {
                    match document_receiver.recv_timeout(Duration::from_secs(30)) {
                        Ok(task) => {
                            let result = renderer.render(
                                &task.job.request,
                                task.destination.as_deref(),
                                &task.directory,
                                task.dark,
                                task.job.cancel,
                            );
                            let _ = task.job.response.send(result);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => renderer.clear(),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("devkit-tools".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let mut engine = Engine::new();
                while let Ok(job) = receiver.recv() {
                    let result = engine.execute(&job.request, job.cancel);
                    let _ = job.response.send(result);
                }
            })?;
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索工具…")));
        let home_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("搜索工具，例如 JSON、Base64、文本比较"))
        });
        let subscriptions = vec![
            cx.observe_window_appearance(window, |this, window, cx| {
                this.system_appearance_changed(window.appearance(), window, cx);
            }),
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        let query = this.search.read(cx).value().to_lowercase();
                        if let Some(&tool) = TOOLS.iter().find(|tool| tool_matches(**tool, &query))
                        {
                            this.open_tool(tool, window, cx);
                        }
                    }
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &home_search,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        let query = this.home_search.read(cx).value().trim().to_lowercase();
                        if !query.is_empty() {
                            if let Some(&tool) =
                                TOOLS.iter().find(|tool| tool_matches(**tool, &query))
                            {
                                this.open_tool(tool, window, cx);
                            }
                        }
                    }
                    cx.notify();
                },
            ),
        ];
        let database = database::DatabaseState::new(workspace.database.clone(), window, cx);
        let api = api::ApiState::new(workspace.api.clone(), window, cx);
        let (appearance_controls, appearance_subscriptions) =
            settings::AppearanceControls::new(&workspace, window, cx);
        let model_settings = model_settings::ModelSettings::new(window, cx);
        let this = Self {
            workspace,
            store,
            initial_window_size: window.window_bounds().get_bounds().size,
            tabs: vec![],
            active_tool_tab: None,
            database,
            api,
            settings_category: SettingsCategory::Preferences,
            preferences_scroll: ScrollHandle::new(),
            shortcut_recorder: None,
            settings_feedback: None,
            storage_feedback: None,
            moving_storage: false,
            tool_sidebar_layout: cx.new(|_| ResizableState::default()),
            appearance_controls,
            model_settings,
            release_check: about::ReleaseCheck::default(),
            release_install: about::ReleaseInstall::default(),
            release_settings: about::ReleaseSettings::default(),
            database_close_prompt: false,
            worker,
            document_worker,
            focus: cx.focus_handle(),
            search,
            home_search,
            _subscriptions: subscriptions
                .into_iter()
                .chain(appearance_subscriptions)
                .collect(),
            command_open: false,
            status,
            status_error,
            runtime_status: cx.new(runtime_status::RuntimeStatus::new),
            autosave: None,
            draft_save: None,
            recovery_draft: None,
            preview_directory: tempfile::Builder::new()
                .prefix("devkit-previews-")
                .tempdir()?,
            preview_expanded: false,
        };
        let close_view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            close_view
                .update(cx, |view, cx| view.request_close(window, cx))
                .unwrap_or(true)
        });
        cx.defer_in(window, |this, window, cx| {
            this.focus_current(window, cx);
        });
        Ok(this)
    }
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.moving_storage
            || self.api.request_saving(cx)
            || !self.guard_api_close(window, cx)
            || !self.guard_database_close(window, cx)
        {
            return false;
        }
        if self.api.history_writes.active {
            self.status = tr("执行历史正在保存，请稍后退出。").into();
            self.status_error = false;
            cx.notify();
            return false;
        }
        if self.api.history_writes.pending() {
            let answer = dialogs::confirm(
                tr("执行历史尚未保存"),
                tr("可以继续工作并重试，或放弃尚未写入的历史改动并退出。"),
                Some("继续编辑"),
                "放弃历史改动并退出",
                window,
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                if answer.await == Ok(true) {
                    let _ = view.update_in(cx, |this, window, cx| {
                        if this.flush_before_close(window, cx) {
                            window.remove_window();
                        }
                    });
                }
            })
            .detach();
            return false;
        }
        self.flush_before_close(window, cx)
    }
    fn flush_before_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.flush_before_close_with_prompt(window, cx, true)
    }
    fn flush_before_close_with_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        allow_discard: bool,
    ) -> bool {
        if self.moving_storage || self.api.request_saving(cx) {
            return false;
        }
        self.autosave.take();
        if self.store.unavailable() {
            return allow_discard;
        }
        let size = window.window_bounds().get_bounds().size;
        if size != self.initial_window_size
            && size.width > Pixels::ZERO
            && size.height > Pixels::ZERO
        {
            self.workspace.window_size = Some(WindowSize {
                width: size.width.into(),
                height: size.height.into(),
            });
        }
        if let Err(error) = self.save_workspace(self.database.snapshot()) {
            self.status = format!("关闭前保存工作区失败：{error:#}");
            self.status_error = true;
            if error.is::<SaveConflict>() {
                self.offer_workspace_recovery(window, cx);
                return false;
            }
            if !allow_discard {
                cx.notify();
                return false;
            }
            let answer = dialogs::confirm(
                "工作区保存失败",
                self.status.clone(),
                Some("继续编辑"),
                "放弃本次更改并退出",
                window,
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                if answer.await.unwrap_or(false) {
                    let _ = view.update_in(cx, |_, window, _| window.remove_window());
                }
            })
            .detach();
            cx.notify();
            return false;
        }
        true
    }
    fn schedule_save(&mut self, window: &Window, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(Duration::from_millis(250));
        self.autosave = Some(cx.spawn_in(window, async move |view, cx| {
            timer.await;
            let _ = view.update_in(cx, |this, _, cx| this.persist(cx));
        }));
    }
    fn persist(&mut self, cx: &mut Context<Self>) {
        if self.moving_storage || self.store.unavailable() || self.api.request_save {
            return;
        }
        if let Some(save) = &mut self.draft_save {
            save.pending = true;
            return;
        }
        let snapshot = self.workspace_snapshot(self.api.snapshot());

        let save = self.store.prepare_autosave();
        let superseded = Arc::new(AtomicBool::new(false));
        self.draft_save = Some(DraftSave {
            superseded: superseded.clone(),
            pending: false,
        });
        let flag = superseded.clone();
        let job = cx.background_spawn(async move {
            let result = save(&snapshot, &flag);
            (snapshot, result)
        });
        cx.spawn(async move |view, cx| {
            let (snapshot, result) = job.await;
            let _ = view.update(cx, |this, cx| {
                if superseded.load(Ordering::Relaxed) {
                    return;
                }
                let pending = this.draft_save.take().is_some_and(|save| save.pending);
                match result {
                    Ok(()) => {
                        this.workspace.database = snapshot.database;
                        this.workspace.api = snapshot.api;
                    }
                    Err(error) => {
                        if error.is::<SaveConflict>() {
                            this.record_workspace_conflict(snapshot);
                        }
                        this.status = format!("保存草稿失败：{error:#}");
                        this.status_error = true;
                        cx.notify();
                    }
                }
                if pending {
                    this.persist(cx);
                }
            });
        })
        .detach();
    }

    fn supersede_draft_save(&mut self) {
        if let Some(save) = self.draft_save.take() {
            save.superseded.store(true, Ordering::Relaxed);
        }
    }
    fn workspace_snapshot(&mut self, api: devkit::api::SavedApi) -> Workspace {
        self.remember_tool_drafts();
        let previous_db = std::mem::take(&mut self.workspace.database);
        let previous_api = std::mem::take(&mut self.workspace.api);
        let snapshot = Workspace {
            database: self.database.snapshot(),
            api,
            ..self.workspace.clone()
        };
        self.workspace.database = previous_db;
        self.workspace.api = previous_api;
        snapshot
    }
    fn save_workspace(&mut self, database: devkit::database::SavedDatabase) -> anyhow::Result<()> {
        self.save_workspace_data(database, self.api.snapshot())
    }

    fn save_workspace_data(
        &mut self,
        database: devkit::database::SavedDatabase,
        api: devkit::api::SavedApi,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(!self.moving_storage, "正在更改数据目录，请稍后再保存");
        anyhow::ensure!(!self.api.request_save, "请求正在保存，请稍后再试");
        self.supersede_draft_save();
        self.remember_tool_drafts();
        let previous_db = std::mem::replace(&mut self.workspace.database, database);
        let previous_api = std::mem::replace(&mut self.workspace.api, api);
        if let Err(error) = self.store.save(&self.workspace) {
            if error.is::<SaveConflict>() {
                self.record_workspace_conflict(self.workspace.clone());
            }
            self.workspace.database = previous_db;
            self.workspace.api = previous_api;
            return Err(error);
        }
        Ok(())
    }

    fn record_workspace_conflict(&mut self, mut draft: Workspace) {
        if let Some(previous) = &self.recovery_draft {
            if draft.api == self.api.snapshot() {
                draft.api = previous.api.clone();
            }
            if draft.database == self.database.snapshot() {
                draft.database = previous.database.clone();
            }
        }
        self.recovery_draft = Some(Box::new(draft));
    }

    fn remember_workspace_recovery(&mut self) {
        if self.recovery_draft.is_none() {
            let mut draft = self.workspace.clone();
            draft.database = self.database.snapshot();
            draft.api = self.api.snapshot();
            self.recovery_draft = Some(Box::new(draft));
        }
    }

    fn offer_workspace_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.recovery_draft.as_ref() else {
            return;
        };
        if self.moving_storage
            || self.api.working()
            || !self.api.draft_captured_by(&draft.api)
            || !self.database.can_reload(&draft.database, cx)
        {
            self.status = tr("请先完成当前任务、提交或保存其它编辑，再恢复工作区。").into();
            self.status_error = true;
            cx.notify();
            return;
        }
        self.autosave.take();
        let mut draft = (**draft).clone();
        self.supersede_draft_save();
        self.remember_tool_drafts();
        draft.tool_memory.clone_from(&self.workspace.tool_memory);
        let recovery = match self.store.prepare_recovery(draft) {
            Ok(recovery) => recovery,
            Err(error) => {
                self.workspace_recovery_failed(error, cx);
                return;
            }
        };
        if recovery.has_conflicts() {
            let answer = dialogs::version_choice(
                "选择要保留的工作区版本",
                "部分对象已在两个实例中修改。请选择这些对象使用的版本，其余改动将合并。",
                "冲突使用本次版本",
                "冲突使用磁盘版本",
                window,
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                let keep_local = match answer.await {
                    Ok(dialogs::SaveChanges::Save) => true,
                    Ok(dialogs::SaveChanges::Discard) => false,
                    _ => return,
                };
                let _ = view.update_in(cx, |this, window, cx| {
                    this.commit_workspace_recovery(recovery, keep_local, window, cx);
                });
            })
            .detach();
        } else {
            let answer = dialogs::confirm(
                tr("恢复工作区"),
                tr("保留本次草稿，合并其它实例的更改并重新载入。"),
                Some("取消"),
                "保留草稿并重新载入",
                window,
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                if answer.await == Ok(true) {
                    let _ = view.update_in(cx, |this, window, cx| {
                        this.commit_workspace_recovery(recovery, true, window, cx);
                    });
                }
            })
            .detach();
        }
    }

    fn commit_workspace_recovery(
        &mut self,
        recovery: Recovery,
        keep_local: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.supersede_draft_save();
        let result = recovery
            .commit(keep_local, &[])
            .and_then(|(store, workspace)| Self::with_store(store, Ok(workspace), window, cx));
        match result {
            Ok(mut reloaded) => {
                reloaded.workspace.module = self.workspace.module;
                for tab in &self.tabs {
                    let draft = reloaded.new_tool_draft(tab.draft.tool);
                    let tab = reloaded.make_tab(draft, window, cx);
                    reloaded.tabs.push(tab);
                }
                reloaded.active_tool_tab = self
                    .index()
                    .map(|index| reloaded.tabs[index].draft.id.clone());
                reloaded.status = tr("工作区已恢复并重新载入。").into();
                reloaded.api.history_writes = std::mem::take(&mut self.api.history_writes);
                *self = reloaded;
                self.restore_output(window, cx);
                self.retry_history_write(window, cx);
                cx.notify();
            }
            Err(error) => self.workspace_recovery_failed(error, cx),
        }
    }

    fn workspace_recovery_failed(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.status = format!("{}：{error:#}", tr("恢复工作区失败"));
        self.status_error = true;
        cx.notify();
    }
    fn open_command(&mut self, _: &OpenCommand, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.workspace.module, Module::Home | Module::Tools) {
            return;
        }
        self.command_open = true;
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.search.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }
    fn close_overlay(&mut self, _: &CloseOverlay, window: &mut Window, cx: &mut Context<Self>) {
        self.api_close_overlay();
        if self.database.cancel_group_edit(window, cx) {
            cx.notify();
            return;
        }
        if self.workspace.module == Module::Database && self.cancel_database_cell(cx) {
            self.database.focus(window, cx);
            cx.notify();
            return;
        }
        if self.preview_expanded {
            self.preview_expanded = false;
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
        }
        self.command_open = false;
        self.database.close_form();
        self.focus_current(window, cx);
        cx.notify();
    }
    fn focus_current(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module == Module::Http {
            self.api.focus(window, cx);
            return;
        }
        if self.workspace.module == Module::Database {
            self.database.focus(window, cx);
            return;
        }
        if self.workspace.module == Module::Tools {
            if let Some(index) = self.index() {
                self.tabs[index]
                    .input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
                return;
            }
        }
        self.focus.focus(window, cx);
    }
    fn select_module(&mut self, module: Module, window: &mut Window, cx: &mut Context<Self>) {
        if !self.guard_api_module_change(module, window, cx) {
            return;
        }
        if self.workspace.module == Module::Http && module != Module::Http {
            self.cancel_api_history_loads();
        }
        self.database.sidebar_open = false;
        self.workspace.module = module;
        self.shortcut_recorder = None;
        self.command_open = false;
        self.home_search
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.focus_current(window, cx);
        if module == Module::Tools {
            self.restore_output(window, cx);
        } else if module == Module::Http {
            self.api_refresh_output(window, cx);
            self.refresh_api_history(window, cx);
        }
        self.persist(cx);
        cx.notify();
    }
    fn hide_temporary_database_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.database.sidebar_open = false;
        if self.database.sidebar_focus.contains_focused(window, cx) {
            window.blur(cx);
            self.focus_current(window, cx);
        }
        cx.notify();
    }
    fn run_current(&mut self, _: &RunTool, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module == Module::Http {
            self.run_api(window, cx);
            return;
        }
        if self.workspace.module == Module::Database {
            self.run_database(window, cx);
            return;
        }
        if self.workspace.module != Module::Tools || self.command_open {
            return;
        }
        if let Some(index) = self.index() {
            self.run_action(self.tabs[index].draft.tool.primary_action(), window, cx)
        }
    }
    fn theme(&mut self, _: &SwitchTheme, window: &mut Window, cx: &mut Context<Self>) {
        let mode = if self.workspace.dark {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        self.set_theme_preference(Some(mode), window, cx);
    }
    fn theme_preference(&self) -> Option<ThemeMode> {
        (!self.workspace.follow_system_theme).then_some(if self.workspace.dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        })
    }
    fn set_theme_preference(
        &mut self,
        preference: Option<ThemeMode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_appearance_theme(preference, None, window, cx);
    }
    fn set_appearance_theme(
        &mut self,
        preference: Option<ThemeMode>,
        palette: Option<ColorPalette>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if preference == self.theme_preference() && palette == self.workspace.general.palette {
            return;
        }
        self.workspace.follow_system_theme = preference.is_none();
        self.workspace.general.palette = palette;
        display::activate(self.workspace.general);
        let mode = preference.unwrap_or_else(|| window.appearance().into());
        if mode.is_dark() == self.workspace.dark {
            apply_theme(self.workspace.dark, window, cx);
        } else {
            self.set_dark_theme(mode.is_dark(), window, cx);
        }
        self.appearance_controls
            .sync_theme(&self.workspace, window, cx);
        self.persist(cx);
        cx.notify();
    }
    fn system_appearance_changed(
        &mut self,
        appearance: WindowAppearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.follow_system_theme {
            self.set_dark_theme(ThemeMode::from(appearance).is_dark(), window, cx);
        }
    }
    fn set_dark_theme(&mut self, dark: bool, window: &mut Window, cx: &mut Context<Self>) {
        if dark == self.workspace.dark {
            return;
        }
        self.workspace.dark = dark;
        apply_theme(dark, window, cx);
        for tab in &mut self.tabs {
            if tab.draft.tool == Tool::Mermaid {
                tab.preview_ready = false;
                tab.clear_result(window, cx);
                tab.cancel.store(true, Ordering::Relaxed);
                tab.generation += 1;
                tab.busy = false;
            }
        }
        if self.index().is_some_and(|i| {
            self.tabs[i].draft.tool == Tool::Mermaid && !self.tabs[i].draft.input.trim().is_empty()
        }) {
            self.run_action("preview", window, cx);
        }
        cx.notify();
    }
}
impl Drop for Workbench {
    fn drop(&mut self) {
        for tab in &self.tabs {
            tab.cancel.store(true, Ordering::Relaxed)
        }
    }
}

impl Workbench {
    fn badge(label: impl Into<SharedString>, palette: Palette) -> AnyElement {
        div()
            .px_1p5()
            .py_0p5()
            .rounded_sm()
            .bg(palette.soft)
            .text_color(palette.muted)
            .text_size(ui_px(10.))
            .child(label.into())
            .into_any_element()
    }
    fn titlebar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let content = div()
            .h(px(48.))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .pl(px(3.))
            .bg(p.panel)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .size(px(25.))
                    .rounded_md()
                    .bg(p.accent)
                    .text_color(p.panel)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_weight(FontWeight::MEDIUM)
                    .child("⌘"),
            )
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(ui_px(15.))
                    .child("DevKit"),
            )
            .into_any_element();
        gpui_kit::component::TitleBar::new()
            .h(px(48.))
            .bg(p.panel)
            .when(
                cfg!(target_os = "macos") && window.is_fullscreen(),
                |titlebar| titlebar.pl(px(0.)),
            )
            .on_close_window(cx.listener(|this, _, window, cx| {
                if this.request_close(window, cx) {
                    window.remove_window();
                }
            }))
            .child(div().flex_1().min_w_0().child(content))
            .into_any_element()
    }
    fn rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let entries = [
            (Module::Home, assets::IconName::House),
            (Module::Tools, assets::IconName::Blocks),
            (Module::Database, assets::IconName::Database),
            (Module::Http, assets::IconName::Send),
        ];
        let mut module_button = |(module, icon): (Module, assets::IconName)| {
            let label = tr(module.name());
            let active = self.workspace.module == module;
            Button::new(("module", module as usize))
                .ghost()
                .size(px(36.))
                .p_0()
                .rounded_md()
                .cursor_pointer()
                .accessibility_label(label)
                .tooltip(label)
                .tooltip_placement(Placement::Right)
                .selected(active)
                .when(active, |button| button.bg(p.tint))
                .text_color(if active { p.accent } else { p.muted })
                .child(Icon::new(icon).size(px(19.)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_module(module, window, cx);
                }))
        };
        div()
            .id("activity-rail")
            .test_support()
            .w(px(48.))
            .flex_none()
            .h_full()
            .bg(p.soft)
            .border_r_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_3()
            .children(entries.into_iter().map(&mut module_button))
            .child(div().flex_1())
            .child(module_button((
                Module::Settings,
                assets::IconName::Settings,
            )))
            .into_any_element()
    }
    fn explorer(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.workspace.module == Module::Http {
            return self.api_explorer(cx);
        }
        if self.workspace.module == Module::Database {
            return self.database_explorer(cx);
        }
        self.tool_explorer(cx)
    }
    fn center(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.workspace.module == Module::Http {
            return self.api_center(cx);
        }
        if self.workspace.module == Module::Database {
            return self.database_center(cx);
        }
        self.tool_center(cx)
    }
    fn overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.search.read(cx).value().to_lowercase();
        let mut list = div()
            .id("command-results")
            .max_h(px(460.))
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap_1();
        for (index, &tool) in TOOLS
            .iter()
            .enumerate()
            .filter(|(_, tool)| tool_matches(**tool, &query))
        {
            let label = SharedString::from(format!("{}　·　{}", tr(tool.name()), tr(tool.group())));
            list = list.child(
                Button::new(("command-tool", index))
                    .accessibility_label(label.clone())
                    .ghost()
                    .w_full()
                    .px_2()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_start()
                            .gap_2()
                            .child(Icon::new(tool_icon(tool)).size(px(16.)))
                            .child(
                                div()
                                    .id("command-tool-label")
                                    .test_support()
                                    .min_w_0()
                                    .text_ellipsis()
                                    .child(label),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_tool(tool, window, cx)),
                    ),
            );
        }
        dialogs::overlay(cx)
            .items_start()
            .pt(px(65.))
            .child(
                dialogs::surface(cx)
                    .w(px(600.))
                    .child(
                        dialogs::header_row(cx)
                            .child(div().flex_1().min_w_0().child(Input::new(&self.search)))
                            .child(
                                Button::new("close-command")
                                    .ghost()
                                    .small()
                                    .label(self.shortcut_label(Shortcut::Close))
                                    .tooltip(tr("关闭"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_overlay(&CloseOverlay, window, cx)
                                    })),
                            ),
                    )
                    .child(list)
                    .child(
                        dialogs::footer(cx).py_2().justify_start().child(
                            dialogs::description(cx)
                                .text_size(ui_px(11.))
                                .child(tr("工具草稿自动保存在本机")),
                        ),
                    ),
            )
            .into_any_element()
    }
}
fn tool_icon(tool: Tool) -> assets::IconName {
    match tool {
        Tool::Json => assets::IconName::Braces,
        Tool::Config => assets::IconName::Repeat,
        Tool::Diff => assets::IconName::GitCompare,
        Tool::Markdown => assets::IconName::FileText,
        Tool::Mermaid => assets::IconName::Workflow,
        Tool::Base64 => assets::IconName::Binary,
        Tool::Jwt => assets::IconName::KeyRound,
    }
}
impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut appearance = self.workspace.general;
        if self.workspace.follow_system_theme {
            appearance.palette = None;
        }
        display::activate(appearance);
        window.set_rem_size(ui_px(16.));
        let p = Palette::new(self.workspace.dark);
        if self.preview_expanded {
            if let Some(index) = self.index() {
                return div()
                    .id("fullscreen-preview")
                    .key_context("DevKit")
                    .track_focus(&self.focus)
                    .size_full()
                    .flex()
                    .flex_col()
                    .bg(p.panel)
                    .text_color(p.text)
                    .on_action(cx.listener(Self::close_overlay))
                    .on_action(cx.listener(Self::theme))
                    .on_action(cx.listener(Self::run_current))
                    .children(self.toolbar(index, cx))
                    .child(div().flex_1().min_h_0().child(self.editors(index, cx)))
                    .into_any_element();
            }
        }
        let sidebar_bounds = (self.workspace.module == Module::Database
            && self.database.sidebar_auto_hide
            && self.database.sidebar_open)
            .then(|| Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default())));
        let workspace = if self.workspace.module == Module::Home {
            self.home(cx)
        } else if self.workspace.module == Module::Settings {
            self.settings(cx)
        } else if self.workspace.module == Module::Database && self.database.sidebar_auto_hide {
            let open = self.database.sidebar_open;
            div()
                .relative()
                .size_full()
                .child(div().size_full().child(self.database_center(cx)))
                .when(!open, |area| {
                    area.child(
                        div()
                            .id("database-sidebar-edge")
                            .test_support()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(-DATABASE_SIDEBAR_EDGE_INSET)
                            .w(DATABASE_SIDEBAR_EDGE_INSET * 2.)
                            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                if event.pressed_button.is_none() && !this.database.sidebar_open {
                                    this.database.sidebar_open = true;
                                    cx.notify();
                                }
                            })),
                    )
                })
                .when_some(sidebar_bounds.clone(), |area, sidebar_bounds| {
                    let width = px(f32::from(self.workspace.database_sidebar_width));
                    area.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(width)
                            .max_w_full()
                            .occlude()
                            .shadow_md()
                            .track_focus(&self.database.sidebar_focus)
                            .on_prepaint(move |mut bounds, _, _| {
                                // Keep the rail-side half of the reveal strip inside the hover area.
                                bounds.origin.x -= DATABASE_SIDEBAR_EDGE_INSET;
                                bounds.size.width += DATABASE_SIDEBAR_EDGE_INSET;
                                sidebar_bounds.set(bounds);
                            })
                            .child(self.database_explorer(cx)),
                    )
                })
                .into_any_element()
        } else {
            self.resizable_sidebar(
                self.workspace.module,
                self.explorer(cx),
                self.center(cx),
                cx,
            )
        };
        let in_database = self.workspace.module == Module::Database;
        div()
            .id("devkit-workbench")
            .key_context(if in_database {
                "DevKit DatabaseWorkspace"
            } else {
                "DevKit"
            })
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .font_family(WORKBENCH_FONT_FAMILY)
            .text_size(ui_px(13.))
            .text_color(p.text)
            .bg(p.background)
            .on_action(cx.listener(Self::open_command))
            .on_action(cx.listener(Self::run_current))
            .on_action(cx.listener(Self::close_overlay))
            .on_action(cx.listener(Self::theme))
            .when(in_database, |body| {
                body.on_action(cx.listener(Self::refresh_database_list))
            })
            .child(self.titlebar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.rail(cx))
                    .child(div().flex_1().min_w_0().child(workspace)),
            )
            .child(
                div()
                    .h(px(26.))
                    .flex_none()
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_4()
                    .bg(p.soft)
                    .border_t_1()
                    .border_color(p.border)
                    .text_size(ui_px(10.))
                    .text_color(if self.status_error {
                        rgb(0xe58b98).into()
                    } else {
                        p.muted
                    })
                    .child(if let Some(error) = &self.api.history_writes.error {
                        error.clone()
                    } else if self.status.is_empty() {
                        match self.workspace.module {
                            Module::Home | Module::Settings => {
                                format!("● {}", tr(self.workspace.module.name()))
                            }
                            module => bilingual(
                                &format!("● {}工作区", module.name()),
                                &format!("● {} workspace", tr(module.name())),
                            )
                            .to_owned(),
                        }
                    } else {
                        self.status.clone()
                    })
                    .child(div().flex_1())
                    .when(
                        self.api.history_writes.error.is_some() && self.recovery_draft.is_none(),
                        |bar| {
                            bar.child(
                                Button::new("history-retry-write")
                                    .small()
                                    .label(tr("重试保存历史"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.retry_history_write(window, cx)
                                    })),
                            )
                        },
                    )
                    .when(self.recovery_draft.is_some(), |bar| {
                        bar.child(
                            Button::new("workspace-recover")
                                .small()
                                .label(tr("恢复工作区"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.offer_workspace_recovery(window, cx)
                                })),
                        )
                    })
                    .child(self.runtime_status.clone()),
            )
            .when_some(sidebar_bounds, |workbench, sidebar_bounds| {
                // Normal views sit below this listener and deferred context menus sit above it.
                workbench.child(
                    div()
                        .absolute()
                        .inset_0()
                        .on_mouse_move(cx.listener(
                            move |this, event: &MouseMoveEvent, window, cx| {
                                if event.pressed_button.is_none()
                                    && !sidebar_bounds.get().contains(&event.position)
                                {
                                    this.hide_temporary_database_sidebar(window, cx);
                                }
                            },
                        ))
                        .on_mouse_exit(cx.listener(|this, _, window, cx| {
                            this.hide_temporary_database_sidebar(window, cx);
                        })),
                )
            })
            .when(self.api_modal_open(), |el| el.child(self.api_overlay(cx)))
            .when(self.database.form_open() || self.command_open, |el| {
                el.child(if self.database.form_open() {
                    self.database_overlay(cx)
                } else {
                    self.overlay(cx)
                })
            })
            .into_any_element()
    }
}
