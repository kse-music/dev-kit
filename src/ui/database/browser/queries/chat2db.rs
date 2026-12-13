#[cfg(test)]
mod tests;
mod view;

use super::super::*;
use chrono::{DateTime, Utc};
use devkit::database::{
    catalog::ChatSchema, is_simple_elasticsearch_read_query, is_simple_redis_read_query,
    mongo_script,
};
use devkit::models::{
    RemoteModel,
    chat2db::{self, Answer, Turn},
};
use std::time::{Duration, Instant};

pub(in crate::ui::database) struct Sidebar {
    pub(super) open: bool,
    question: Entity<TextareaState>,
    model: Option<RemoteModel>,
    turns: Vec<ChatTurn>,
    scroll: ScrollHandle,
    pending: Option<Pending>,
    status: Option<(String, bool)>,
    _submit: Subscription,
}

struct ChatTurn {
    question: String,
    sent_at: DateTime<Utc>,
    reply: Reply,
}

enum Reply {
    Waiting,
    Answered { answer: Answer, elapsed: Duration },
    Failed(String),
    Cancelled,
}

struct Pending {
    _cancel: oneshot::Sender<()>,
    _task: Task<()>,
}

impl Sidebar {
    fn new(query: usize, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let question = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .submit_on_enter(true)
                .placeholder(tr("用自然语言描述要查询的数据"))
        });
        let submit = cx.subscribe_in(
            &question,
            window,
            move |view, input, event: &InputEvent, window, cx| {
                if !matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    return;
                }
                let Some(index) = view.database.index() else {
                    return;
                };
                let connection = &view.database.connections[index];
                if let Some(target) = Target::new(connection, query)
                    && connection.query_tabs[&query]
                        .chat2db
                        .as_ref()
                        .is_some_and(|chat| &chat.question == input)
                {
                    target.send(
                        &mut view.database,
                        view.workspace.module,
                        &view.workspace.models.remote,
                        window,
                        cx,
                    );
                }
            },
        );
        Self {
            open: true,
            question,
            model: None,
            turns: Vec::new(),
            scroll: ScrollHandle::new(),
            pending: None,
            status: None,
            _submit: submit,
        }
    }

    pub(in crate::ui::database) fn cancel(&mut self) {
        if self.pending.take().is_some()
            && let Some(turn) = self.turns.last_mut()
            && matches!(turn.reply, Reply::Waiting)
        {
            turn.reply = Reply::Cancelled;
        }
    }

    pub(in crate::ui::database) fn reset_scope(&mut self, window: &mut Window, cx: &mut App) {
        self.cancel();
        self.reset_conversation();
        self.question
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn reset_conversation(&mut self) {
        self.turns.clear();
        self.status = None;
    }

    fn send_ready(&self) -> bool {
        self.open && self.pending.is_none() && self.model.is_some()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    connection: String,
    generation: u64,
    query: usize,
    editor: EntityId,
    kind: DriverKind,
    database: String,
    schema: Option<String>,
}

impl Target {
    fn new(connection: &DatabaseConnection, query: usize) -> Option<Self> {
        let pane = connection.query_tabs.get(&query)?;
        let draft = connection.queries.current.get(&query)?;
        let kind = connection.profile.config.kind();
        chat2db::supports(kind).then(|| Self {
            connection: connection.profile.id.clone(),
            generation: connection.generation,
            query,
            editor: pane.editor.entity_id(),
            kind,
            database: if kind == DriverKind::Sqlite {
                "main".into()
            } else {
                draft.database.clone()
            },
            schema: if kind == DriverKind::Dameng {
                Some(draft.database.clone())
            } else if matches!(
                kind,
                DriverKind::Postgres | DriverKind::SqlServer | DriverKind::Oracle
            ) {
                draft.schema.clone()
            } else {
                None
            },
        })
    }

    fn index(&self, state: &DatabaseState) -> Option<usize> {
        let index = state.connection_index(&self.connection)?;
        (Self::new(&state.connections[index], self.query).as_ref() == Some(self)).then_some(index)
    }

    fn ready(&self, connection: &DatabaseConnection) -> bool {
        (self.kind == DriverKind::Elasticsearch || !self.database.is_empty())
            && connection.main.connected
            && !connection.browse.changing_database(&self.database)
            && connection
                .query_tabs
                .get(&self.query)
                .is_some_and(|pane| pane.connected && !pane.switching_database)
    }

    fn active_index(&self, state: &DatabaseState, module: Module) -> Option<usize> {
        let index = self.index(state)?;
        (module == Module::Database
            && state.index() == Some(index)
            && state.connections[index].browse.page == DatabasePage::Query(Some(self.query)))
        .then_some(index)
    }

    fn sidebar_mut<'a>(
        &self,
        state: &'a mut DatabaseState,
        index: usize,
    ) -> Option<&'a mut Sidebar> {
        state.connections[index]
            .query_tabs
            .get_mut(&self.query)?
            .chat2db
            .as_mut()
    }
}

impl DatabaseState {
    pub(in crate::ui) fn reconcile_chat2db_models(&mut self, models: &[RemoteModel]) {
        for connection in &mut self.connections {
            for chat in connection
                .query_tabs
                .values_mut()
                .filter_map(|pane| pane.chat2db.as_mut())
            {
                if chat
                    .model
                    .as_ref()
                    .is_some_and(|selected| !models.contains(selected))
                {
                    chat.cancel();
                    chat.model = None;
                    chat.reset_conversation();
                    chat.status = Some(("模型配置已变更，请重新选择模型".into(), false));
                }
            }
        }
    }
}

impl Workbench {
    pub(super) fn toggle_chat2db(
        &mut self,
        query: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        if Target::new(&self.database.connections[index], query)
            .and_then(|target| target.active_index(&self.database, self.workspace.module))
            .is_none()
        {
            return;
        }
        let remembered = self.workspace.chat2db_model_id.as_ref().and_then(|id| {
            self.workspace
                .models
                .remote
                .iter()
                .find(|model| &model.id == id)
                .cloned()
        });
        let pane = self.database.connections[index]
            .query_tabs
            .get_mut(&query)
            .unwrap();
        match &mut pane.chat2db {
            Some(chat) if chat.open => {
                chat.open = false;
                chat.cancel();
                pane.editor.read(cx).focus_handle(cx).focus(window, cx);
            }
            chat => {
                let chat = chat.get_or_insert_with(|| Sidebar::new(query, window, cx));
                if chat.model.is_none() {
                    chat.model = remembered;
                }
                chat.open = true;
                chat.question.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
        cx.notify();
    }

    fn choose_chat2db_model(&mut self, target: &Target, id: &str, cx: &mut Context<Self>) {
        let Some(index) = target.active_index(&self.database, self.workspace.module) else {
            return;
        };
        let Some(model) = self
            .workspace
            .models
            .remote
            .iter()
            .find(|model| model.id == id)
            .cloned()
        else {
            return;
        };
        if let Some(chat) = target.sidebar_mut(&mut self.database, index)
            && chat.open
            && chat.pending.is_none()
        {
            if chat.model.as_ref() != Some(&model) {
                chat.model = Some(model);
                chat.reset_conversation();
            }
            if self.workspace.chat2db_model_id.as_deref() != Some(id) {
                self.workspace.chat2db_model_id = Some(id.to_owned());
                self.persist(cx);
            }
            cx.notify();
        }
    }
}
impl Target {
    fn send(
        &self,
        state: &mut DatabaseState,
        module: Module,
        models: &[RemoteModel],
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.active_index(state, module) else {
            return;
        };
        let connection = &state.connections[index];
        let pane = &connection.query_tabs[&self.query];
        let Some(chat) = pane.chat2db.as_ref() else {
            return;
        };
        if !chat.send_ready() || !self.ready(connection) {
            return;
        }
        let Some(model) = chat
            .model
            .as_ref()
            .filter(|model| models.contains(model))
            .cloned()
        else {
            return;
        };
        let question = chat.question.read(cx).value().trim().to_owned();
        if question.is_empty() {
            self.sidebar_mut(state, index).unwrap().status = Some(("请输入查询问题".into(), true));
            cx.notify();
            return;
        }
        let started = Instant::now();
        let history: Vec<_> = chat
            .turns
            .iter()
            .filter_map(|turn| match &turn.reply {
                Reply::Answered { answer, .. } => Some(Turn {
                    question: turn.question.clone(),
                    answer: answer.clone(),
                }),
                _ => None,
            })
            .collect();
        let kind = self.kind;
        let database = self.database.clone();
        let catalog_reply = (kind != DriverKind::Redis).then(|| {
            connection
                .browse
                .session
                .as_ref()
                .context("数据库目录会话已关闭")
                .and_then(|browser| {
                    browser.load(
                        if kind == DriverKind::Oracle
                            && let Some(schema) = &self.schema
                        {
                            BrowseRequest::SchemaChat {
                                database: database.clone(),
                                schema: schema.clone(),
                            }
                        } else {
                            BrowseRequest::ChatSchema {
                                database: database.clone(),
                            }
                        },
                    )
                })
        });
        let schema = self.schema.clone();
        let (cancel, cancelled) = oneshot::channel();
        let ask = question.clone();
        let chat = self.sidebar_mut(state, index).unwrap();
        let turn_index = chat.turns.len();
        chat.turns.push(ChatTurn {
            question,
            sent_at: Utc::now(),
            reply: Reply::Waiting,
        });
        chat.question
            .update(cx, |input, cx| input.set_value("", window, cx));
        chat.scroll.scroll_to_bottom();
        chat.status = None;
        cx.notify();

        let schema_error = tr("读取数据库结构失败");
        let generate = async move {
            let metadata = if let Some(reply) = catalog_reply {
                let reply = async { reply?.await.context("数据库目录会话已关闭")? }
                    .await
                    .context(schema_error)?;
                let BrowseReply::ChatSchema(metadata) = reply else {
                    anyhow::bail!("数据库目录返回了非预期的查询结构");
                };
                metadata
            } else {
                ChatSchema::Redis {
                    database: database.parse().context("无效的 Redis 库号")?,
                }
            };
            chat2db::generate(&model, kind, schema.as_deref(), &metadata, &history, &ask).await
        };
        let (reply, outcome) = oneshot::channel();
        let worker = std::thread::Builder::new()
            .name("devkit-chat2db".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .context("无法启动模型后台任务")
                    .and_then(|runtime| {
                        runtime.block_on(async move {
                            tokio::select! {
                                biased;
                                _ = cancelled => Ok(None),
                                result = generate => result.map(Some),
                            }
                        })
                    });
                let _ = reply.send(result);
            });
        if let Err(error) = worker {
            self.sidebar_mut(state, index).unwrap().turns[turn_index].reply =
                Reply::Failed(format!("{}: {error}", tr("无法启动模型后台任务")));
            cx.notify();
            return;
        }
        let request_target = self.clone();
        let task = cx.spawn_in(window, async move |view, cx| {
            let result = outcome
                .await
                .context("模型后台线程意外退出")
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(index) = request_target.index(&this.database)
                    && let Some(chat) = request_target.sidebar_mut(&mut this.database, index)
                    && let Some(turn) = chat.turns.get_mut(turn_index)
                    && matches!(turn.reply, Reply::Waiting)
                {
                    chat.pending = None;
                    turn.reply = match result {
                        Ok(Some(answer)) => Reply::Answered {
                            answer,
                            elapsed: started.elapsed(),
                        },
                        Ok(None) => Reply::Cancelled,
                        Err(error) => Reply::Failed(format!("{error:#}")),
                    };
                    chat.scroll.scroll_to_bottom();
                    cx.notify();
                }
            });
        });
        let chat = self.sidebar_mut(state, index).unwrap();
        chat.pending = Some(Pending {
            _cancel: cancel,
            _task: task,
        });
        cx.notify();
    }

    fn active_sidebar<'a>(
        &self,
        state: &'a mut DatabaseState,
        module: Module,
    ) -> Option<&'a mut Sidebar> {
        let index = self.active_index(state, module)?;
        self.sidebar_mut(state, index)
    }

    fn command<'a>(
        &self,
        state: &'a DatabaseState,
        module: Module,
        turn: usize,
    ) -> Option<&'a str> {
        let index = self.active_index(state, module)?;
        let connection = &state.connections[index];
        let pane = &connection.query_tabs[&self.query];
        let chat = pane.chat2db.as_ref()?;
        if !self.ready(connection) || pane.working() || !chat.open {
            return None;
        }
        match &chat.turns.get(turn)?.reply {
            Reply::Answered { answer, .. } => answer.command.as_deref(),
            _ => None,
        }
    }
}

impl Workbench {
    fn execute_chat2db_command(
        &mut self,
        target: &Target,
        turn: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(command) = target
            .command(&self.database, self.workspace.module, turn)
            .map(str::to_owned)
        else {
            return;
        };
        let (read_only, title) = match target.kind {
            DriverKind::Mongodb => (
                mongo_script::is_simple_read_query(&command),
                "执行生成的 MongoDB 命令？",
            ),
            DriverKind::Elasticsearch => (
                is_simple_elasticsearch_read_query(&command),
                "执行生成的 Elasticsearch 请求？",
            ),
            DriverKind::Redis => (
                is_simple_redis_read_query(&command),
                "执行生成的 Redis 命令？",
            ),
            // T-SQL permits adjacent statements without separators and PL/SQL has procedural expressions.
            DriverKind::SqlServer | DriverKind::Oracle => (false, "执行生成的 SQL？"),
            kind => (
                super::completion::is_simple_read_query(&command, kind),
                "执行生成的 SQL？",
            ),
        };
        if read_only {
            self.run_database_command(QueryAction::RunGenerated(command), window, cx);
            return;
        }
        let target = target.clone();
        let warning = if matches!(
            target.kind,
            DriverKind::Mongodb | DriverKind::Elasticsearch | DriverKind::Redis
        ) {
            "此草稿可能修改数据库或执行管理操作，请核对后执行。"
        } else {
            "此草稿可能修改数据库或包含多条语句，请核对后执行。"
        };
        let confirmed = dialogs::confirm(
            tr(title),
            format!("{}\n\n{command}", tr(warning)),
            Some("取消"),
            "执行",
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if confirmed.await.unwrap_or(false) {
                let _ = view.update_in(cx, |view, window, cx| {
                    if target.command(&view.database, view.workspace.module, turn)
                        == Some(command.as_str())
                    {
                        view.run_database_command(QueryAction::RunGenerated(command), window, cx);
                    }
                });
            }
        })
        .detach();
    }
}
