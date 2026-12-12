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
pub(crate) mod image_http;
mod model_settings;
pub(crate) mod runtime_status;
mod settings;
mod shortcuts;
mod tab_menu;
mod tools;
use display::{bilingual, tr, ui_px};
use settings::{SettingsCategory, settings_card, settings_card_title, settings_cards};
use tools::Tab;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

actions!(
    devkit,
    [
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
const WORKSPACE_HEADER_HEIGHT: Pixels = px(36.);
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

mod workspace;
use workspace::{WorkspaceSaves, WorkspaceWrite};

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
    _subscriptions: Vec<Subscription>,
    status: String,
    status_error: bool,
    runtime_status: Entity<runtime_status::RuntimeStatus>,
    saves: WorkspaceSaves,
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
        workspace.module = Module::Tools;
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
        let appearance_observer = cx.observe_window_appearance(window, |this, window, cx| {
            this.system_appearance_changed(window.appearance(), window, cx);
        });
        let database =
            database::DatabaseState::new(std::mem::take(&mut workspace.database), window, cx);
        let api = api::ApiState::new(std::mem::take(&mut workspace.api), window, cx);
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
            _subscriptions: appearance_subscriptions
                .into_iter()
                .chain([appearance_observer])
                .collect(),
            status,
            status_error,
            runtime_status: cx.new(runtime_status::RuntimeStatus::new),
            saves: WorkspaceSaves::default(),
            preview_directory: tempfile::Builder::new()
                .prefix("devkit-previews-")
                .tempdir()?,
            preview_expanded: false,
        };
        let close_view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            close_view
                .update(cx, |view, cx| view.request_close(window, cx))
                .is_err()
        });
        cx.defer_in(window, |this, window, cx| {
            this.focus_current(window, cx);
        });
        Ok(this)
    }
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saves.busy()
            || !self.guard_api_close(window, cx)
            || !self.guard_database_close(window, cx)
        {
            return;
        }
        self.flush_before_close(window, cx);
    }

    fn flush_before_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.history_writes.active {
            self.status = tr("执行历史正在保存，请稍后退出。").into();
            self.status_error = false;
            cx.notify();
            return;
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
                        this.save_and_close(window, cx);
                    });
                }
            })
            .detach();
            return;
        }
        self.save_and_close(window, cx);
    }

    fn save_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saves.busy() {
            return;
        }
        if self.store.unavailable() {
            window.remove_window();
            return;
        }
        let discard_history = self.api.history_writes.pending();
        self.save_before_exit(window, cx, move |this, result, window, cx| {
            let Err(error) = result else {
                if this.saves.pending
                    || this.saves.timer.is_some()
                    || this.api.history_writes.active
                    || (!discard_history && this.api.history_writes.pending())
                    || this.database_writes_pending()
                {
                    this.request_close(window, cx);
                } else {
                    window.remove_window();
                }
                return;
            };
            this.status = format!("关闭前保存工作区失败：{error:#}");
            this.status_error = true;
            if error.is::<SaveConflict>() {
                this.offer_workspace_recovery(window, cx);
                return;
            }
            let answer = dialogs::confirm(
                "工作区保存失败",
                this.status.clone(),
                Some("继续编辑"),
                "放弃本次更改并退出",
                window,
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                if answer.await == Ok(true) {
                    let _ = view.update_in(cx, |_, window, _| window.remove_window());
                }
            })
            .detach();
        });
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
        if self.workspace.module == Module::Tools
            && let Some(i) = self.index()
        {
            self.tabs[i]
                .input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
            return;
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
        if module != self.workspace.module {
            // Keep workspace shortcuts reachable when the destination has no editor to focus.
            self.focus.focus(window, cx);
        }
        self.database.sidebar_open = false;
        self.workspace.module = module;
        self.shortcut_recorder = None;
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
        if self.workspace.module != Module::Tools {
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
                this.request_close(window, cx);
            }))
            .child(div().flex_1().min_w_0().child(content))
            .into_any_element()
    }
    fn rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let mut module_button = |module: Module| {
            let label = tr(module.name());
            let active = self.workspace.module == module;
            let icon = match module {
                Module::Tools => Icon::new(assets::IconName::Blocks).size(px(18.)),
                Module::Database => Icon::new(assets::IconName::Database).size(px(18.)),
                Module::Http => Icon::default()
                    .data(include_bytes!("../../assets/api-interface.svg"))
                    .size(px(24.)),
                Module::Settings => Icon::new(assets::IconName::Settings).size(px(18.)),
            };
            Button::new(("module", module as usize))
                .ghost()
                .size(ui_px(36.))
                .p_0()
                .rounded_md()
                .cursor_pointer()
                .accessibility_label(label)
                .tooltip(label)
                .tooltip_placement(Placement::Right)
                .selected(active)
                .when(active, |button| button.bg(p.tint))
                .text_color(if active { p.accent } else { p.muted })
                .child(icon)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_module(module, window, cx);
                }))
        };
        div()
            .id("activity-rail")
            .test_support()
            .w(ui_px(48.))
            .flex_none()
            .h_full()
            .bg(p.soft)
            .border_r_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .items_center()
            .gap(ui_px(4.))
            .py(ui_px(8.))
            .children([Module::Tools, Module::Database, Module::Http].map(&mut module_button))
            .child(div().flex_1())
            .child(module_button(Module::Settings))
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
}
fn tool_icon_style(tool: Tool) -> (assets::IconName, Hsla) {
    use assets::IconName;

    let (icon, light, dark) = match tool {
        Tool::Json => (IconName::Braces, 0x217548, 0x6bd99a),
        Tool::Jwt => (IconName::KeyRound, 0x945b0a, 0xf2bc63),
        Tool::Mermaid => (IconName::Workflow, 0xaa3573, 0xf293c4),
        Tool::Config => (IconName::Repeat, 0x08747a, 0x63d2d5),
        Tool::Base64 => (IconName::Binary, 0x7146b2, 0xbea3ff),
        Tool::Diff => (IconName::GitCompare, 0xb04428, 0xff9c81),
        Tool::Markdown => (IconName::FileText, 0x2868af, 0x8bbfff),
    };
    (
        icon,
        rgb(if display::is_dark() { dark } else { light }).into(),
    )
}

fn tool_icon(tool: Tool) -> Icon {
    let (icon, color) = tool_icon_style(tool);
    Icon::new(icon).text_color(color)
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
        let workspace = if self.workspace.module == Module::Settings {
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
                    .child(if self.saves.write.is_some() {
                        tr("正在保存工作区…").into()
                    } else if let Some(error) = &self.api.history_writes.error {
                        error.clone()
                    } else if self.status.is_empty() {
                        match self.workspace.module {
                            Module::Settings => {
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
                        self.api.history_writes.error.is_some() && self.saves.recovery.is_none(),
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
                    .when(self.saves.recovery.is_some(), |bar| {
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
            .when(self.database.form_open(), |el| {
                el.child(self.database_overlay(cx))
            })
            .when(
                matches!(self.saves.write, Some(WorkspaceWrite::Modal)),
                |el| {
                    el.capture_key_down(|_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .child(div().absolute().inset_0().occlude())
                },
            )
            .into_any_element()
    }
}
