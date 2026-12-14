use super::{Draft, Store, Tool, Workbench, Workspace};
use gpui_kit::{
    AnyWindowHandle, AppContext, Context, Decorations, ElementId, Entity, MouseButton,
    TestAppContext, Window, WindowHandle,
    base::Root,
    test::{ClickOptions, TestWindowExt},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn assert_window_titlebar(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let native =
            cfg!(target_os = "linux") && window.window_decorations() == Decorations::Server;
        if native {
            assert!(window.try_find("title-bar").is_none());
        } else {
            assert!(window.find("title-bar").visible());
            assert!(
                window.find("window-controls").bounds().right() <= window.viewport_size().width
            );
        }
    })
    .unwrap();
}

// These tests use the real Workbench, button handlers and background workers.
pub(super) struct Harness {
    pub(super) window: WindowHandle<Root>,
    view: Entity<Workbench>,
    pub(super) directory: tempfile::TempDir,
}

impl Harness {
    pub(super) fn new(cx: &mut TestAppContext, tool: Tool, input: &str) -> Self {
        let mut draft = Draft::new(tool);
        draft.input = input.into();
        Self::with_tool_draft(cx, draft)
    }

    pub(super) fn with_tool_draft(cx: &mut TestAppContext, draft: Draft) -> Self {
        let tool = draft.tool;
        let mut workspace = Workspace::default();
        workspace.remember_tool_draft(draft);
        let result = Self::with_workspace(cx, workspace);
        result.update(cx, |view, window, cx| view.open_tool(tool, window, cx));
        result.settle(cx);
        result
    }

    pub(super) fn with_workspace(cx: &mut TestAppContext, workspace: Workspace) -> Self {
        // The production workers perform real filesystem/rendering I/O on OS threads.
        cx.background_executor.allow_parking();
        cx.update(gpui_kit::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let directory = tempfile::tempdir().unwrap();
        let store = Store::at(directory.path().join("workspace.sqlite3"));
        store.save(&workspace).unwrap();
        Self::open(cx, directory)
    }

    pub(super) fn reopen(self, cx: &mut TestAppContext) -> Self {
        self.update(cx, |view, window, cx| view.request_close(window, cx));
        wait_for_close(cx, self.window.into());
        let Self {
            directory, view, ..
        } = self;
        drop(view);
        cx.run_until_parked();
        Self::open(cx, directory)
    }

    fn open(cx: &mut TestAppContext, directory: tempfile::TempDir) -> Self {
        let store = Store::at(directory.path().join("workspace.sqlite3"));
        let (window, view) = cx.update(|cx| Workbench::open(store, cx).unwrap());
        let result = Self {
            window: window.downcast::<Root>().unwrap(),
            view,
            directory,
        };
        result.settle(cx);
        result
    }

    pub(super) fn update<R>(
        &self,
        cx: &mut TestAppContext,
        update: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>) -> R,
    ) -> R {
        cx.update_window(self.window.into(), |_, window, cx| {
            self.view.update(cx, |view, cx| update(view, window, cx))
        })
        .unwrap()
    }

    pub(super) fn settle(&self, cx: &mut TestAppContext) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            cx.run_until_parked();
            if !self.update(cx, |view, _, _| {
                view.tools
                    .tabs
                    .iter()
                    .any(|tab| tab.busy || tab.file_load.is_some())
                    || view.database.working()
                    || view.api.working()
                    || view.saves.draft.is_some()
                    || view.saves.write.is_some()
            }) {
                break;
            }
            assert!(Instant::now() < deadline, "Workbench worker did not finish");
            std::thread::sleep(Duration::from_millis(10));
        }
        cx.update_window(self.window.into(), |_, window, cx| {
            window.render_frame(cx);
        })
        .unwrap();
    }

    pub(super) fn click(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        self.click_with_button(cx, id, MouseButton::Left);
    }

    pub(super) fn select(&self, cx: &mut TestAppContext, id: impl Into<ElementId>, offset: i32) {
        cx.update_window(self.window.into(), |_, window, cx| {
            window.within(id).click("input", cx);
        })
        .unwrap();
        self.settle(cx);
        cx.update_window(self.window.into(), |_, window, cx| {
            let direction = if offset < 0 { "up" } else { "down" };
            for _ in 0..offset.unsigned_abs() {
                window.press(direction, cx);
            }
            window.press("enter", cx);
        })
        .unwrap();
        self.settle(cx);
    }

    pub(super) fn click_with_button(
        &self,
        cx: &mut TestAppContext,
        id: impl Into<ElementId>,
        button: MouseButton,
    ) {
        let id = id.into();
        cx.update_window(self.window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find(id.clone()).visible());
            window.click_with_options(id, ClickOptions::new().with_button(button), cx);
        })
        .unwrap();
        self.settle(cx);
    }

    pub(super) fn confirmation(&self, cx: &mut TestAppContext) -> Option<(String, String)> {
        cx.update_window(self.window.into(), |_, window, cx| {
            window.render_frame(cx);
            if window.try_find("confirm-action").is_none()
                && window.try_find("save-changes-save").is_none()
            {
                return None;
            }
            let title = window.try_find("workbench-dialog-title")?;
            let detail = window.try_find("confirm-detail");
            Some((
                title.label()?.to_owned(),
                detail
                    .as_ref()
                    .and_then(|d| d.label())
                    .unwrap_or("")
                    .to_owned(),
            ))
        })
        .unwrap()
    }

    pub(super) fn answer_confirmation(&self, cx: &mut TestAppContext, label: &str) {
        cx.update_window(self.window.into(), |_, window, cx| {
            window.render_frame(cx);
            let id = ["confirm-action", "confirm-cancel"]
                .into_iter()
                .find(|id| {
                    window
                        .try_find(*id)
                        .is_some_and(|button| button.label() == Some(label))
                })
                .expect("confirmation button with requested label");
            window.click(id, cx);
        })
        .unwrap();
    }

    pub(super) fn choose_path(&self, cx: &mut TestAppContext, path: &Path) {
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|options| {
            assert!(options.files && !options.directories && !options.multiple);
            Some(vec![path.to_owned()])
        });
        self.settle(cx);
    }

    pub(super) fn save_to(&self, cx: &mut TestAppContext, path: &Path) {
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(path.to_owned()));
        self.settle(cx);
    }
}

pub(super) fn wait_for_close(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle) {
    cx.background_executor.allow_parking();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if cx.update_window(window, |_, _, _| ()).is_err() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Window did not close after saving"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn workspace_bytes_text(path: impl AsRef<Path>) -> String {
    String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned()
}
