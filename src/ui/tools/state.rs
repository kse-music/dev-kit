use super::*;

pub(super) struct Job {
    pub(super) request: Request,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) response: oneshot::Sender<anyhow::Result<Output>>,
}
struct DocumentJob {
    job: Job,
    destination: Option<PathBuf>,
    dark: bool,
}

pub(in crate::ui) struct ToolState {
    pub(in crate::ui) tabs: Vec<Tab>,
    pub(in crate::ui) active: Option<String>,
    pub(super) preview_expanded: bool,
    pub(super) worker: mpsc::Sender<Job>,
    document_worker: mpsc::Sender<DocumentJob>,
}

impl ToolState {
    pub(in crate::ui) fn new(preview_directory: PathBuf) -> anyhow::Result<Self> {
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
                                &preview_directory,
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
        Ok(Self {
            tabs: vec![],
            active: None,
            preview_expanded: false,
            worker,
            document_worker,
        })
    }

    pub(super) fn submit(
        &self,
        request: Request,
        cancel: Arc<AtomicBool>,
        destination: Option<PathBuf>,
        dark: bool,
    ) -> anyhow::Result<oneshot::Receiver<anyhow::Result<Output>>> {
        let (response, receiver) = oneshot::channel();
        let job = Job {
            request,
            cancel,
            response,
        };
        if job.request.tool == Tool::Mermaid || job.request.action == "pdf" {
            self.document_worker
                .send(DocumentJob {
                    job,
                    destination,
                    dark,
                })
                .map_err(|_| anyhow::anyhow!("文档处理线程不可用"))?;
        } else {
            self.worker
                .send(job)
                .map_err(|_| anyhow::anyhow!("工具处理线程不可用"))?;
        }
        Ok(receiver)
    }

    pub(in crate::ui) fn index(&self) -> Option<usize> {
        let id = self.active.as_ref()?;
        self.tabs.iter().position(|tab| &tab.draft.id == id)
    }

    pub(in crate::ui) fn focus(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(index) = self.index() else {
            return false;
        };
        self.tabs[index]
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        true
    }

    pub(in crate::ui) fn expanded_index(&self) -> Option<usize> {
        if self.preview_expanded {
            self.index()
        } else {
            None
        }
    }

    pub(in crate::ui) fn close_preview(&mut self, window: &mut Window) {
        if self.preview_expanded {
            self.preview_expanded = false;
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
        }
    }

    pub(in crate::ui) fn invalidate_previews(&mut self, window: &mut Window, cx: &mut App) -> bool {
        for tab in &mut self.tabs {
            if tab.draft.tool == Tool::Mermaid {
                tab.preview_ready = false;
                tab.clear_result(window, cx);
                tab.cancel_job();
            }
        }
        self.index().is_some_and(|i| {
            self.tabs[i].draft.tool == Tool::Mermaid && !self.tabs[i].draft.input.trim().is_empty()
        })
    }

    fn draft_tabs(&self) -> BTreeMap<Tool, usize> {
        let mut tabs = BTreeMap::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            tabs.entry(tab.draft.tool).or_insert(index);
        }
        if let Some(active) = self.index() {
            tabs.insert(self.tabs[active].draft.tool, active);
        }
        tabs
    }

    pub(in crate::ui) fn remember_drafts(&self, workspace: &mut Workspace) {
        for index in self.draft_tabs().into_values() {
            workspace.remember_tool_draft(self.tabs[index].draft.clone());
        }
    }

    fn draft(workspace: &Workspace, tool: Tool) -> Draft {
        let draft = Draft::new(tool);
        match workspace.tool_draft(tool) {
            Some(last) => Draft {
                id: draft.id,
                ..last.clone()
            },
            None => draft,
        }
    }

    pub(in crate::ui) fn restore_tabs(
        &mut self,
        previous: &Self,
        workspace: &Workspace,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let remembered = previous.draft_tabs();
        self.tabs = previous
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let tool = tab.draft.tool;
                let draft = if remembered[&tool] == index {
                    Self::draft(workspace, tool)
                } else {
                    tab.draft.clone()
                };
                Tab::new(draft, window, cx)
            })
            .collect();
        self.active = previous
            .index()
            .map(|index| self.tabs[index].draft.id.clone());
    }

    pub(super) fn open(
        &mut self,
        tool: Tool,
        workspace: &Workspace,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let current = self
            .index()
            .filter(|&index| self.tabs[index].draft.tool == tool);
        if let Some(tab) = current
            .map(|index| &self.tabs[index])
            .or_else(|| self.tabs.iter().find(|t| t.draft.tool == tool))
        {
            self.active = Some(tab.draft.id.clone());
        } else {
            let draft = Self::draft(workspace, tool);
            self.active = Some(draft.id.clone());
            self.tabs.push(Tab::new(draft, window, cx));
        }
    }

    pub(super) fn close(
        &mut self,
        id: &str,
        close: TabClose,
        workspace: &mut Workspace,
        cx: &App,
    ) -> Option<bool> {
        let index = self.tabs.iter().position(|tab| tab.draft.id == id)?;
        let range = match close {
            TabClose::This => index..index + 1,
            TabClose::Right => index + 1..self.tabs.len(),
            TabClose::Others | TabClose::All => 0..self.tabs.len(),
        };
        let mut active_draft = None;
        for mut tab in self
            .tabs
            .extract_if(range, |tab| close != TabClose::Others || tab.draft.id != id)
        {
            tab.cancel.store(true, Ordering::Relaxed);
            tab.sync_draft(cx);
            if Some(&tab.draft.id) == self.active.as_ref() {
                active_draft = Some(tab.draft);
            } else {
                workspace.remember_tool_draft(tab.draft);
            }
        }
        if let Some(draft) = active_draft {
            workspace.remember_tool_draft(draft);
        }
        let active_changed = self.index().is_none();
        if active_changed {
            self.active = self.tabs.last().map(|t| t.draft.id.clone());
        }
        Some(active_changed)
    }
}

impl Drop for ToolState {
    fn drop(&mut self) {
        for tab in &self.tabs {
            tab.cancel.store(true, Ordering::Relaxed);
        }
    }
}
