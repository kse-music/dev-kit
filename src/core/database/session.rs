use super::{
    CancelAction, Cell, ConnectionConfig, DriverKind, Execution, QueryPreview, ResultSet, catalog,
    connect_driver,
};
use anyhow::{Context, Result, ensure};
use futures::channel::oneshot;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Instant;

struct Query {
    command: String,
    explain: bool,
    preview: QueryPreview,
    response: oneshot::Sender<Execution>,
}
pub struct Session {
    sender: mpsc::Sender<Query>,
    cancel_action: Arc<Mutex<Option<CancelAction>>>,
    cancel: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}
impl Session {
    pub fn connect(
        config: ConnectionConfig,
        password: String,
    ) -> Result<(Self, oneshot::Receiver<Result<String>>)> {
        Self::connect_in_schema(config, password, None)
    }

    pub fn connect_in_schema(
        config: ConnectionConfig,
        password: String,
        schema: Option<String>,
    ) -> Result<(Self, oneshot::Receiver<Result<String>>)> {
        config.validate()?;
        ensure!(
            schema.is_none() || matches!(config.kind(), DriverKind::Postgres | DriverKind::Oracle),
            "此驱动不支持指定查询模式"
        );
        let (sender, receiver) = mpsc::channel::<Query>();
        let (ready, response) = oneshot::channel();
        let cancel_action = Arc::new(Mutex::new(None));
        let cancel = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(false));
        let action = cancel_action.clone();
        let cancelled = cancel.clone();
        let busy = running.clone();
        std::thread::Builder::new()
            .name("devkit-database".into())
            .spawn(move || {
                let (mut driver, description, cancel_query) =
                    match connect_driver(&config, &password) {
                        Ok(connection) => connection,
                        Err(error) => {
                            let _ = ready.send(Err(error));
                            return;
                        }
                    };
                if let Some(schema) = schema {
                    let name = catalog::quote_identifier(config.kind(), &schema);
                    let command = if config.kind() == DriverKind::Oracle {
                        let set = driver.execute(
                            &format!("ALTER SESSION SET CURRENT_SCHEMA = {name}"),
                            &cancelled,
                        );
                        if let Some(error) = set.error {
                            let _ = ready.send(Err(anyhow::anyhow!("无法设置查询模式：{error}")));
                            return;
                        }
                        "SELECT SYS_CONTEXT('USERENV','CURRENT_SCHEMA') FROM DUAL".into()
                    } else {
                        format!("SET search_path TO {name}; SELECT current_schema()")
                    };
                    let result = driver.execute(&command, &cancelled);
                    let active = result
                        .results
                        .last()
                        .and_then(|result| result.rows.first())
                        .and_then(|row| row.first());
                    if let Some(error) = result.error {
                        let _ = ready.send(Err(anyhow::anyhow!("无法设置查询模式：{error}")));
                        return;
                    }
                    if !matches!(active, Some(Cell::Text(name)) if name == &schema) {
                        let _ = ready.send(Err(anyhow::anyhow!("查询模式不存在或没有访问权限")));
                        return;
                    }
                }
                *action.lock().expect("database cancellation lock poisoned") = Some(cancel_query);
                if ready.send(Ok(description)).is_err() {
                    return;
                }
                for mut request in receiver {
                    let started = Instant::now();
                    let mut result = if cancelled.load(Ordering::Relaxed) {
                        Execution {
                            cancelled: true,
                            ..Default::default()
                        }
                    } else if request.explain {
                        driver.explain(&request.command, &cancelled)
                    } else {
                        driver.execute_with_preview(
                            &request.command,
                            &cancelled,
                            &mut request.preview,
                        )
                    };
                    drop(request.preview);
                    result.elapsed = started.elapsed();
                    result.cancelled |= cancelled.load(Ordering::Relaxed);
                    let disconnected = result.disconnected;
                    busy.store(false, Ordering::Release);
                    if request.response.send(result).is_err() || disconnected {
                        break;
                    }
                }
            })
            .context("无法启动数据库后台线程")?;
        Ok((
            Self {
                sender,
                cancel_action,
                cancel,
                running,
            },
            response,
        ))
    }
    pub fn execute(&self, command: String) -> Result<oneshot::Receiver<Execution>> {
        self.submit(command, false, None)
    }
    /// The preview may arrive once before completion. Counts and errors come from the final reply.
    pub fn execute_with_preview(
        &self,
        command: String,
    ) -> Result<(oneshot::Receiver<ResultSet>, oneshot::Receiver<Execution>)> {
        let (preview, receiver) = oneshot::channel();
        let response = self.submit(command, false, Some(preview))?;
        Ok((receiver, response))
    }
    pub fn explain(&self, command: String) -> Result<oneshot::Receiver<Execution>> {
        self.submit(command, true, None)
    }
    fn submit(
        &self,
        command: String,
        explain: bool,
        preview: Option<oneshot::Sender<ResultSet>>,
    ) -> Result<oneshot::Receiver<Execution>> {
        ensure!(!command.trim().is_empty(), "请输入命令");
        ensure!(
            !self.running.swap(true, Ordering::AcqRel),
            "当前连接正在执行查询"
        );
        self.cancel.store(false, Ordering::Relaxed);
        let (response, receiver) = oneshot::channel();
        if self
            .sender
            .send(Query {
                command,
                explain,
                preview: QueryPreview(preview),
                response,
            })
            .is_err()
        {
            self.running.store(false, Ordering::Release);
            anyhow::bail!("数据库连接已关闭，请重新连接");
        }
        Ok(receiver)
    }
    pub fn can_show_preview(&self) -> bool {
        self.running.load(Ordering::Acquire) && !self.cancel.load(Ordering::Relaxed)
    }
    pub fn cancel(&self) -> Result<oneshot::Receiver<Result<()>>> {
        self.cancel.store(true, Ordering::Relaxed);
        let action = self
            .cancel_action
            .lock()
            .map_err(|_| anyhow::anyhow!("无法获取查询取消句柄"))?
            .clone();
        let (response, receiver) = oneshot::channel();
        std::thread::Builder::new()
            .name("devkit-database-cancel".into())
            .spawn(move || {
                let result = action.context("连接尚未就绪").and_then(|action| action());
                let _ = response.send(result);
            })
            .context("无法启动查询取消线程")?;
        Ok(receiver)
    }
}
