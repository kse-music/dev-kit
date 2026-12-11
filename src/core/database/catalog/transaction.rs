use super::{
    BrowseReply, BrowseRequest, TableRef,
    edit::{CommitOutcome, RowChange},
};
use crate::database::{ConnectionConfig, DatabaseDriver, DriverKind, connect_driver};
use anyhow::{Context, Result, ensure};
use futures::channel::oneshot;
use std::sync::{atomic::AtomicBool, mpsc};

type Reply = oneshot::Receiver<Result<BrowseReply>>;

enum Job {
    Read(BrowseRequest, oneshot::Sender<Result<BrowseReply>>),
    Finish {
        batch: Option<(Vec<String>, Vec<RowChange>)>,
        response: oneshot::Sender<CommitOutcome>,
    },
}

/// One server session for a single editable table tab. Dropping the handle
/// disconnects the session, which rolls back any still-open transaction.
pub struct TableTransaction {
    sender: mpsc::Sender<Job>,
    table: TableRef,
}

impl TableTransaction {
    pub fn start(
        mut config: ConnectionConfig,
        password: String,
        table: TableRef,
    ) -> Result<(Self, oneshot::Receiver<Result<()>>)> {
        let kind = config.kind();
        ensure!(kind.language() == "sql", "此驱动不支持表事务");
        if let ConnectionConfig::Postgres { server, .. }
        | ConnectionConfig::Kingbase { server, .. }
        | ConnectionConfig::Dameng { server, .. } = &mut config
        {
            server.database = table.database.clone();
        }
        let (sender, jobs) = mpsc::channel();
        let (opened, ready) = oneshot::channel();
        let target = table.clone();
        std::thread::Builder::new()
            .name("devkit-table-transaction".into())
            .spawn(move || {
                let driver = (|| {
                    let (mut driver, _, _) = connect_driver(&config, &password)?;
                    control(
                        &mut *driver,
                        if kind == DriverKind::Mysql {
                            "START TRANSACTION"
                        } else if kind == DriverKind::Oracle {
                            "SET TRANSACTION READ WRITE"
                        } else {
                            "BEGIN"
                        },
                    )?;
                    Ok::<_, anyhow::Error>(driver)
                })();
                let mut driver = match driver {
                    Ok(driver) => {
                        if opened.send(Ok(())).is_err() {
                            return;
                        }
                        driver
                    }
                    Err(error) => {
                        let _ = opened.send(Err(error));
                        return;
                    }
                };
                let mut failed_read = false;
                for job in jobs {
                    match job {
                        Job::Read(request, response) => {
                            if !response.is_canceled() {
                                let result = driver.browse(&request);
                                failed_read |= result.is_err();
                                let _ = response.send(result);
                            }
                        }
                        Job::Finish { batch, response } => {
                            let outcome = match batch {
                                Some(_) if failed_read => match control(&mut *driver, "ROLLBACK") {
                                    Ok(()) => super::edit::rejected(anyhow::anyhow!(
                                        "事务中的读取失败，请重新开始事务"
                                    )),
                                    Err(error) => CommitOutcome::Unknown {
                                        message: format!("无法确认回滚：{error:#}"),
                                    },
                                },
                                Some((columns, changes)) if !changes.is_empty() => driver
                                    .commit_open_table_transaction(&target, &columns, &changes),
                                choice => {
                                    let sql = if choice.is_some() {
                                        "COMMIT"
                                    } else {
                                        "ROLLBACK"
                                    };
                                    match control(&mut *driver, sql) {
                                        Ok(()) => CommitOutcome::Committed { rows: 0 },
                                        Err(error) => CommitOutcome::Unknown {
                                            message: format!("事务结果未确认：{error:#}"),
                                        },
                                    }
                                }
                            };
                            drop(driver);
                            let _ = response.send(outcome);
                            break;
                        }
                    }
                }
            })
            .context("无法启动表事务线程")?;
        Ok((Self { sender, table }, ready))
    }

    pub fn load(&self, request: BrowseRequest) -> Result<Reply> {
        let table = match &request {
            BrowseRequest::Data { table, .. }
            | BrowseRequest::PgFind { table, .. }
            | BrowseRequest::SqliteFind { table, .. }
            | BrowseRequest::SqlSeek { table, .. }
            | BrowseRequest::Mysql(super::mysql_catalog::Request::Find { table, .. }) => table,
            _ => anyhow::bail!("表事务只允许读取当前表"),
        };
        ensure!(table == &self.table, "表事务只允许读取当前表");
        let (send, response) = oneshot::channel();
        self.sender
            .send(Job::Read(request, send))
            .map_err(|_| anyhow::anyhow!("表事务会话已关闭"))?;
        Ok(response)
    }

    pub fn finish(
        &self,
        batch: Option<(Vec<String>, Vec<RowChange>)>,
    ) -> Result<oneshot::Receiver<CommitOutcome>> {
        let (send, response) = oneshot::channel();
        self.sender
            .send(Job::Finish {
                batch,
                response: send,
            })
            .map_err(|_| anyhow::anyhow!("表事务会话已关闭"))?;
        Ok(response)
    }
}

fn control(driver: &mut dyn DatabaseDriver, command: &str) -> Result<()> {
    let result = driver.execute(command, &AtomicBool::new(false));
    if let Some(error) = result.error {
        anyhow::bail!("{error}");
    }
    ensure!(!result.cancelled && !result.disconnected, "事务控制未完成");
    Ok(())
}
