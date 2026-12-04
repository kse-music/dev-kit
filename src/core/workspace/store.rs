use super::Workspace;
use anyhow::{Context, Result, ensure};
use changes::WorkspaceChanges;
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

mod changes;
mod history;
mod location;
mod read;
mod recovery;

pub use history::{HistoryChange, HistoryCursor, HistoryPage, HistoryRange, HistoryReader};
pub use recovery::{Recovery, SaveConflict};

const DATABASE_FILE: &str = "workspace.sqlite3";
const SCHEMA_VERSION: i64 = 8;
const JWT_DRAFT_BINDING: &[u8] = b"DevKit/tool-draft/jwt";

enum State {
    Unloaded,
    Ready {
        revision: Option<i64>,
        workspace: Box<Workspace>,
        legacy_tool_tabs: bool,
    },
    Unavailable,
}

pub struct Store {
    path: PathBuf,
    location: Option<location::Location>,
    state: RefCell<State>,
}

impl Store {
    pub fn standard() -> Result<Self> {
        #[cfg(windows)]
        let directory = {
            let dirs = directories::ProjectDirs::from_path(PathBuf::from("DevKit"))
                .context("无法定位本地配置目录")?;
            dirs.config_dir().to_owned()
        };
        #[cfg(not(windows))]
        let directory = {
            let dirs = directories::ProjectDirs::from("local", "DevKit", "DevKit")
                .context("无法定位本地配置目录")?;
            dirs.config_dir().to_owned()
        };
        Ok(Self::in_config_dir(directory))
    }
    pub fn in_config_dir(directory: PathBuf) -> Self {
        let location = location::Location::new(directory);
        let path = location.path().unwrap_or_else(|_| location.default_path());
        Self {
            location: Some(location),
            ..Self::at(path)
        }
    }
    pub fn at(path: PathBuf) -> Self {
        Self {
            path,
            location: None,
            state: RefCell::new(State::Unloaded),
        }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn data_directory(&self) -> &Path {
        self.path.parent().unwrap_or_else(|| Path::new("."))
    }
    pub fn local_tools_directory(&self) -> PathBuf {
        self.location
            .as_ref()
            .map_or_else(|| self.data_directory(), location::Location::config_dir)
            .join("local-model-tools")
    }
    pub fn can_move(&self) -> bool {
        self.location.is_some() && !self.unavailable()
    }
    pub fn unavailable(&self) -> bool {
        matches!(*self.state.borrow(), State::Unavailable)
    }

    pub fn load(&self) -> Result<Workspace> {
        *self.state.borrow_mut() = State::Unavailable;
        self.check_location()?;
        let (revision, workspace, legacy_tool_tabs) =
            if self.path.try_exists().context("检查工作区路径失败")? {
                let mut db = connect(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                let tx = db.transaction()?;
                check_schema(&tx)?;
                ensure!(
                    !tx.prepare("PRAGMA foreign_key_check")?.exists([])?,
                    "工作区对象关联无效"
                );
                let revision = revision(&tx)?;
                let (workspace, legacy_tool_tabs) = read::workspace(&tx, &self.path)?;
                tx.commit()?;
                (Some(revision), workspace, legacy_tool_tabs)
            } else {
                (None, Workspace::default(), false)
            };
        *self.state.borrow_mut() = State::Ready {
            revision,
            workspace: Box::new(workspace.clone()),
            legacy_tool_tabs,
        };
        Ok(workspace)
    }

    pub fn save(&self, workspace: &Workspace) -> Result<()> {
        self.save_with_history(workspace, &[])
    }

    pub fn save_with_history(
        &self,
        workspace: &Workspace,
        history: &[HistoryChange<'_>],
    ) -> Result<()> {
        if matches!(*self.state.borrow(), State::Unloaded) {
            self.load()?;
        }
        let mut state = self.state.borrow_mut();
        let State::Ready {
            revision,
            workspace: previous,
            legacy_tool_tabs,
        } = &mut *state
        else {
            anyhow::bail!("工作空间无法保存，原文件保留");
        };
        let parent = self.path.parent().context("配置路径无效")?;
        if revision.is_none() {
            fs::create_dir_all(parent).context("创建配置目录失败")?;
        }
        let changes = WorkspaceChanges::between(
            revision.map(|_| previous.as_ref()),
            workspace,
            &self.path,
            *legacy_tool_tabs,
        )?;
        let workspace_changed = *legacy_tool_tabs || !changes.is_empty();
        if workspace_changed || !history.is_empty() {
            *revision = Some(self.apply(&changes, history, *revision, *legacy_tool_tabs)?);
            *legacy_tool_tabs = false;
        }
        if workspace_changed {
            **previous = workspace.clone();
        }
        Ok(())
    }

    fn check_location(&self) -> Result<()> {
        if let Some(location) = &self.location {
            location.check_current(&self.path)?;
        }
        Ok(())
    }

    fn apply(
        &self,
        changes: &WorkspaceChanges,
        history: &[HistoryChange<'_>],
        expected: Option<i64>,
        legacy_tool_tabs: bool,
    ) -> Result<i64> {
        let temporary = if expected.is_none() {
            Some(
                tempfile::NamedTempFile::new_in(self.path.parent().context("配置路径无效")?)?
                    .into_temp_path(),
            )
        } else {
            None
        };
        let path = temporary.as_deref().unwrap_or(self.path());
        let mut db = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("无法锁定工作区以保存更改")?;
        self.check_location()?;
        if let Some(expected) = expected {
            check_schema(&tx)?;
            if revision(&tx)? != expected {
                return Err(SaveConflict::Revision.into());
            }
        } else {
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        changes.apply(&tx)?;
        if legacy_tool_tabs {
            tx.execute_batch(
                "UPDATE workspace_state SET active_tab=NULL WHERE id=1; DELETE FROM tool_tabs;",
            )
            .context("清理已迁移的工具页签失败")?;
        }
        for change in history {
            change.apply(&tx, &self.path).context("写入执行历史失败")?;
        }
        let rev: i64 = tx.query_row(
            "UPDATE workspace_state SET revision=revision+1 WHERE id=1 RETURNING revision",
            [],
            |r| r.get(0),
        )?;
        tx.commit().context("提交工作区更改失败")?;
        drop(db);
        if let Some(file) = temporary {
            file.persist_noclobber(&self.path).map_err(|error| {
                if error.error.kind() == std::io::ErrorKind::AlreadyExists {
                    SaveConflict::Revision.into()
                } else {
                    anyhow::Error::new(error.error).context("无法启用新工作区")
                }
            })?;
        }
        Ok(rev)
    }
}

fn connect(path: &Path, flags: OpenFlags) -> Result<Connection> {
    let db = Connection::open_with_flags(path, flags).context("打开工作区数据库失败")?;
    db.busy_timeout(Duration::from_millis(150))?;
    db.pragma_update(None, "foreign_keys", true)?;
    Ok(db)
}
fn check_schema(db: &Connection) -> Result<()> {
    let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    ensure!(version == SCHEMA_VERSION, "工作区数据库版本无效");
    Ok(())
}
fn revision(db: &Connection) -> Result<i64> {
    Ok(
        db.query_row("SELECT revision FROM workspace_state WHERE id=1", [], |r| {
            r.get(0)
        })?,
    )
}
