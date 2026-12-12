use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkspaceWrite {
    Query,
    Request,
    Move,
    Modal,
}

#[derive(Default)]
pub(super) struct WorkspaceSaves {
    timer: Option<Task<()>>,
    pub(super) draft: Option<Arc<AtomicBool>>,
    pub(super) pending: bool,
    pub(super) write: Option<WorkspaceWrite>,
    pub(super) recovery: Option<Arc<Workspace>>,
}

impl WorkspaceSaves {
    pub(super) fn busy(&self) -> bool {
        self.write.is_some()
    }

    pub(super) fn queued_draft(&self) -> bool {
        self.pending || self.timer.is_some()
    }

    pub(super) fn moving(&self) -> bool {
        self.write == Some(WorkspaceWrite::Move)
    }

    pub(super) fn saving_request(&self) -> bool {
        self.write == Some(WorkspaceWrite::Request)
    }

    fn begin(&mut self, mode: WorkspaceWrite) -> bool {
        let interrupted = self.timer.take().is_some() || self.pending || self.draft.is_some();
        if let Some(save) = self.draft.take() {
            save.store(true, Ordering::Relaxed);
        }
        self.pending = false;
        self.write = Some(mode);
        interrupted
    }
}

struct SnapshotWrite {
    store: Store,
    snapshot: Workspace,
    previous: Option<Arc<Workspace>>,
}

impl SnapshotWrite {
    fn run<T>(
        mut self,
        write: impl FnOnce(&Store, &mut Workspace) -> anyhow::Result<T>,
    ) -> (Workspace, anyhow::Result<T>) {
        let mut result = write(&self.store, &mut self.snapshot);
        if let Err(error) = &result
            && error.is::<SaveConflict>()
            && let Some(previous) = self.previous
        {
            match self.store.accumulate_recovery(&previous, &self.snapshot) {
                Ok(combined) => self.snapshot = combined,
                Err(cause) => {
                    self.snapshot = Arc::unwrap_or_clone(previous);
                    result = result.map_err(|e| e.context(format!("合并待恢复草稿失败：{cause:#}")))
                }
            }
        }
        (self.snapshot, result)
    }
}

impl Workbench {
    fn snapshot_write(&self, snapshot: Workspace) -> SnapshotWrite {
        SnapshotWrite {
            store: self.store.shared(),
            snapshot,
            previous: self.saves.recovery.clone(),
        }
    }

    pub(super) fn save_before_exit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        finish: impl FnOnce(&mut Self, anyhow::Result<()>, &mut Window, &mut Context<Self>) + 'static,
    ) {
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
        let snapshot = self.workspace_snapshot(self.api.snapshot());
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            window,
            cx,
            move |this, result, window, cx| finish(this, result.map(drop), window, cx),
        );
    }
    pub(super) fn schedule_save(&mut self, window: &Window, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(Duration::from_millis(250));
        self.saves.timer = Some(cx.spawn_in(window, async move |view, cx| {
            timer.await;
            let _ = view.update_in(cx, |this, _, cx| this.persist(cx));
        }));
    }
    pub(super) fn persist(&mut self, cx: &mut Context<Self>) {
        self.saves.timer.take();
        if self.store.unavailable() {
            return;
        }
        if self.saves.busy() || self.saves.draft.is_some() {
            self.saves.pending = true;
            return;
        }
        self.saves.pending = false;
        let snapshot = self.workspace_snapshot(self.api.snapshot());

        let save = self.snapshot_write(snapshot);
        let superseded = Arc::new(AtomicBool::new(false));
        self.saves.draft = Some(superseded.clone());
        let flag = superseded.clone();
        let job = cx.background_spawn(async move {
            save.run(|store, snapshot| store.autosave(snapshot, &flag))
        });
        cx.spawn(async move |view, cx| {
            let (snapshot, result) = job.await;
            let _ = view.update(cx, |this, cx| {
                if superseded.load(Ordering::Relaxed) {
                    return;
                }
                this.saves.draft = None;
                if let Err(error) = result {
                    if error.is::<SaveConflict>() {
                        this.saves.recovery = Some(Arc::new(snapshot));
                    }
                    this.status = format!("保存草稿失败：{error:#}");
                    this.status_error = true;
                    cx.notify();
                }
                if this.saves.pending {
                    this.persist(cx);
                } else if this.workspace.module == Module::Settings {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn workspace_snapshot(&mut self, api: devkit::api::SavedApi) -> Workspace {
        self.remember_tool_drafts();
        Workspace {
            database: self.database.snapshot(),
            api,
            ..self.workspace.clone()
        }
    }

    pub(super) fn save_workspace(
        &mut self,
        snapshot: Workspace,
        mode: WorkspaceWrite,
        window: &mut Window,
        cx: &mut Context<Self>,
        finish: impl FnOnce(&mut Self, anyhow::Result<Workspace>, &mut Window, &mut Context<Self>)
        + 'static,
    ) {
        self.submit_workspace(
            snapshot,
            mode,
            window,
            cx,
            |store, snapshot| store.save(snapshot),
            move |this, result, window, cx| {
                finish(this, result.map(|(saved, ())| saved), window, cx)
            },
        );
    }

    pub(super) fn submit_workspace<T: Send + 'static>(
        &mut self,
        snapshot: Workspace,
        mode: WorkspaceWrite,
        window: &mut Window,
        cx: &mut Context<Self>,
        write: impl FnOnce(&Store, &mut Workspace) -> anyhow::Result<T> + Send + 'static,
        finish: impl FnOnce(&mut Self, anyhow::Result<(Workspace, T)>, &mut Window, &mut Context<Self>)
        + 'static,
    ) {
        if self.saves.busy() {
            finish(
                self,
                Err(anyhow::anyhow!(tr("工作区正在保存，请稍后再试"))),
                window,
                cx,
            );
            cx.notify();
            return;
        }
        let interrupted = self.saves.begin(mode);
        let save = self.snapshot_write(snapshot);
        cx.spawn_in(window, async move |view, cx| {
            let (snapshot, result) = cx.background_spawn(async move { save.run(write) }).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.saves.write = None;
                let result = match result {
                    Ok(value) => Ok((snapshot, value)),
                    Err(error) => {
                        if error.is::<SaveConflict>() {
                            this.saves.recovery = Some(Arc::new(snapshot));
                        } else if interrupted {
                            this.saves.pending = true;
                        }
                        Err(error)
                    }
                };
                finish(this, result, window, cx);
                if this.saves.pending {
                    this.persist(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn remember_workspace_recovery(&mut self) {
        if self.saves.recovery.is_none() {
            let draft = self.workspace_snapshot(self.api.snapshot());
            self.saves.recovery = Some(Arc::new(draft));
        }
    }

    pub(super) fn offer_workspace_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.saves.recovery.as_ref() else {
            return;
        };
        if self.saves.busy()
            || self.api.working()
            || !self.api.draft_captured_by(&draft.api)
            || !self.database.can_reload(&draft.database, cx)
        {
            self.status = tr("请先完成当前任务、提交或保存其它编辑，再恢复工作区。").into();
            self.status_error = true;
            cx.notify();
            return;
        }
        let draft = Arc::clone(draft);
        let current = self.workspace_snapshot(self.api.snapshot());
        let store = self.store.shared();
        self.saves.begin(WorkspaceWrite::Modal);
        cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_spawn(async move {
                    let combined = store.accumulate_recovery(&draft, &current)?;
                    let recovery = store.prepare_recovery(combined)?;
                    let conflicts = recovery.has_conflicts();
                    Ok::<_, anyhow::Error>((recovery, conflicts))
                })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.saves.write = None;
                match result {
                    Ok((recovery, conflicts)) => {
                        this.confirm_workspace_recovery(recovery, conflicts, window, cx)
                    }
                    Err(error) => this.workspace_recovery_failed(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_workspace_recovery(
        &mut self,
        recovery: Recovery,
        conflicts: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if conflicts {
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
        self.saves.begin(WorkspaceWrite::Modal);
        cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_spawn(async move { recovery.commit(keep_local, &[]) })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.saves.write = None;
                match result.and_then(|(store, workspace)| {
                    Self::with_store(store, Ok(workspace), window, cx)
                }) {
                    Ok(reloaded) => this.reload_workspace(reloaded, window, cx),
                    Err(error) => this.workspace_recovery_failed(error, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn reload_workspace(
        &mut self,
        mut reloaded: Self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        reloaded.workspace.module = self.workspace.module;
        let remembered = self.tool_draft_tabs();
        for (index, tab) in self.tabs.iter().enumerate() {
            let tool = tab.draft.tool;
            let draft = if remembered[&tool] == index {
                reloaded.new_tool_draft(tool)
            } else {
                tab.draft.clone()
            };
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

    fn workspace_recovery_failed(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.status = format!("{}：{error:#}", tr("恢复工作区失败"));
        self.status_error = true;
        cx.notify();
    }
}
