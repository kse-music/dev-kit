use super::{Workspace, api_requests::PLAIN_JSON_PREFIX};
use anyhow::{Context, Result, ensure};
use changes::WorkspaceChanges;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

mod changes;
mod history;
mod location;
mod read;
mod recovery;

pub use history::{
    HistoryChange, HistoryCursor, HistoryPage, HistoryRange, HistoryReader, HistoryWriter,
};
pub use recovery::{Recovery, SaveConflict};

const DATABASE_FILE: &str = "workspace.sqlite3";
const SCHEMA_VERSION: i64 = 9;
const JWT_DRAFT_BINDING: &[u8] = b"DevKit/tool-draft/jwt";

enum State {
    Unloaded,
    Ready {
        revision: Option<i64>,
        workspace: Box<Workspace>,
    },
    Unavailable,
}

pub struct Store {
    path: PathBuf,
    location: Option<location::Location>,
    state: Arc<Mutex<State>>,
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
            state: Arc::new(Mutex::new(State::Unloaded)),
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
        matches!(self.state.try_lock().as_deref(), Ok(State::Unavailable))
    }
    fn lock_state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("工作区状态锁已中毒")
    }
    pub fn load(&self) -> Result<Workspace> {
        self.load_locked(&mut self.lock_state())
    }

    fn load_locked(&self, state: &mut State) -> Result<Workspace> {
        *state = State::Unavailable;
        self.check_location()?;
        let (revision, workspace) = if self.path.try_exists().context("检查工作区路径失败")?
        {
            let (mut revision, workspace, discard_jwt_draft) = self.read_snapshot()?;
            if discard_jwt_draft {
                let changes = WorkspaceChanges::discard_jwt_draft();
                match self.apply(&changes, &[], Some(revision)) {
                    Ok(saved_revision) => revision = saved_revision,
                    Err(error) => log::warn!("未能清理无法解密的 JWT 草稿：{error:#}"),
                }
            }
            (Some(revision), workspace)
        } else {
            (None, Workspace::default())
        };
        *state = State::Ready {
            revision,
            workspace: Box::new(workspace.clone()),
        };
        Ok(workspace)
    }

    fn read_snapshot(&self) -> Result<(i64, Workspace, bool)> {
        let mut db = connect(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tx = db.transaction()?;
        check_schema(&tx)?;
        ensure!(
            !tx.prepare("PRAGMA foreign_key_check")?.exists([])?,
            "工作区对象关联无效"
        );
        let revision = revision(&tx)?;
        let (workspace, discard_jwt_draft) = read::workspace(&tx, &self.path)?;
        tx.commit()?;
        Ok((revision, workspace, discard_jwt_draft))
    }

    pub fn save(&self, workspace: &Workspace) -> Result<()> {
        self.save_with_history(workspace, &[])
    }

    pub fn save_with_history(
        &self,
        workspace: &Workspace,
        history: &[HistoryChange<'_>],
    ) -> Result<()> {
        self.save_changes(workspace, history, None, None)
    }

    /// Run draft persistence off the UI thread using the same revision baseline as manual saves.
    pub fn prepare_autosave(
        &self,
    ) -> impl FnOnce(&Workspace, &AtomicBool) -> Result<()> + Send + 'static + use<> {
        let store = Self {
            path: self.path.clone(),
            location: self.location.clone(),
            state: self.state.clone(),
        };
        move |workspace, superseded| store.save_changes(workspace, &[], None, Some(superseded))
    }

    pub fn save_api_request(&self, workspace: &Workspace, id: &str) -> Result<()> {
        ensure!(
            workspace
                .api
                .requests
                .iter()
                .any(|request| request.id == id),
            "请求不存在"
        );
        ensure!(
            !workspace.api.request_is_unreadable(id),
            "{}",
            crate::api::UNREADABLE_REQUEST
        );
        self.save_changes(workspace, &[], Some(id), None)
    }

    fn save_changes(
        &self,
        workspace: &Workspace,
        history: &[HistoryChange<'_>],
        saved_request: Option<&str>,
        superseded: Option<&AtomicBool>,
    ) -> Result<()> {
        let mut state = self.lock_state();
        if superseded.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Ok(());
        }
        if matches!(*state, State::Unloaded) {
            self.load_locked(&mut state)?;
        }
        let State::Ready {
            revision,
            workspace: previous,
        } = &mut *state
        else {
            anyhow::bail!("工作空间无法保存，原文件保留");
        };
        let parent = self.path.parent().context("配置路径无效")?;
        if revision.is_none() {
            fs::create_dir_all(parent).context("创建配置目录失败")?;
        }
        let legacy_request = if let Some(id) = saved_request.filter(|_| revision.is_some()) {
            let db = connect(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let legacy: Option<bool> = db.query_row(
                "SELECT substr(ciphertext, 1, ?1) != ?2 FROM api_request_snapshots WHERE request_id=?3",
                params![PLAIN_JSON_PREFIX.len() as i64, PLAIN_JSON_PREFIX, id],
                |row| row.get(0),
            ).optional()?;
            legacy.unwrap_or(false).then_some(id)
        } else {
            None
        };
        let changes = WorkspaceChanges::between(
            revision.map(|_| previous.as_ref()),
            workspace,
            &self.path,
            legacy_request,
        )?;
        if superseded.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Ok(());
        }
        let workspace_changed = !changes.is_empty();
        if workspace_changed || !history.is_empty() {
            *revision = Some(self.apply(&changes, history, *revision)?);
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
            history::create_date_index(&tx)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        changes.apply(&tx)?;
        for change in history {
            change.apply(&tx).context("写入执行历史失败")?;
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
