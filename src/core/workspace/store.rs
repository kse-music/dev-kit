use super::Workspace;
use anyhow::{Context, Result, ensure};
use changes::WorkspaceChanges;
use rusqlite::{
    Connection, OpenFlags, TransactionBehavior,
    backup::{Backup, StepResult},
};
use std::{
    collections::BTreeMap,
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
mod migration;
mod read;
mod recovery;

pub use history::{
    HistoryChange, HistoryCursor, HistoryPage, HistoryRange, HistoryReader, HistoryWriter,
};
pub use recovery::{Recovery, SaveConflict};

const DATABASE_FILE: &str = "workspace.sqlite3";
const APPLICATION_ID: i64 = 0x4445_564b; // DEVK
const SCHEMA_VERSION: i64 = 1;
const API_SCHEMA: &str = include_str!("api_schema.sql");
const JWT_DRAFT_BINDING: &[u8] = b"DevKit/tool-draft/jwt";

enum Schema {
    V9,
    Current,
}

enum State {
    Unloaded,
    Ready {
        revision: Option<i64>,
        workspace: Box<Workspace>,
        opened_outputs: BTreeMap<String, Arc<crate::api::RequestOutput>>,
    },
    Unavailable,
}

pub struct Store {
    path: PathBuf,
    location: Option<location::Location>,
    state: Arc<Mutex<State>>,
    history_labels: Arc<Mutex<history::HistoryLabels>>,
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
            history_labels: Arc::default(),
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
        self.load_locked(&mut self.lock_state(), false)
    }

    pub fn load_for_workbench(&self) -> Result<Workspace> {
        self.load_locked(&mut self.lock_state(), true)
    }

    fn load_locked(&self, state: &mut State, defer_outputs: bool) -> Result<Workspace> {
        *state = State::Unavailable;
        self.check_location()?;
        let (revision, workspace) = if self.path.try_exists().context("检查工作区路径失败")?
        {
            let (revision, workspace) = self.read_snapshot_with_outputs(defer_outputs)?;
            (Some(revision), workspace)
        } else {
            (None, Workspace::default())
        };
        *state = State::Ready {
            revision,
            workspace: Box::new(workspace.clone()),
            opened_outputs: BTreeMap::new(),
        };
        Ok(workspace)
    }

    fn read_snapshot(&self) -> Result<(i64, Workspace)> {
        self.read_snapshot_with_outputs(false)
    }

    fn read_snapshot_with_outputs(&self, defer_outputs: bool) -> Result<(i64, Workspace)> {
        let mut db = connect(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tx = db.transaction()?;
        if matches!(schema(&tx)?, Schema::V9) {
            drop(tx);
            drop(db);
            return self.upgrade_v9(defer_outputs).context("升级旧版工作区失败");
        }
        let snapshot = self.read_workspace(&tx, defer_outputs)?;
        tx.commit()?;
        Ok(snapshot)
    }

    fn read_workspace(&self, db: &Connection, defer_outputs: bool) -> Result<(i64, Workspace)> {
        check_links(db)?;
        Ok((
            revision(db)?,
            read::workspace(db, &self.path, defer_outputs)?,
        ))
    }

    pub fn save(&self, workspace: &Workspace) -> Result<()> {
        self.save_with_history(workspace, &[])
    }

    pub fn save_with_history(
        &self,
        workspace: &Workspace,
        history: &[HistoryChange<'_>],
    ) -> Result<()> {
        self.save_changes(workspace, history, None)
    }

    /// Run draft persistence off the UI thread using the same revision baseline as manual saves.
    pub fn prepare_autosave(
        &self,
    ) -> impl FnOnce(&Workspace, &AtomicBool) -> Result<()> + Send + 'static + use<> {
        let store = self.shared();
        move |workspace, superseded| store.save_changes(workspace, &[], Some(superseded))
    }

    pub fn prepare_save(&self) -> impl FnOnce(&Workspace) -> Result<()> + Send + 'static + use<> {
        let store = self.shared();
        move |workspace| store.save(workspace)
    }

    pub fn prepare_request_output(
        &self,
    ) -> impl FnOnce(&str) -> Result<crate::api::RequestOutput> + Send + 'static + use<> {
        let store = self.shared();
        move |id| {
            let mut db = connect(&store.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let tx = db.transaction()?;
            let expected = {
                let state = store.lock_state();
                store.check_location()?;
                check_schema(&tx)?;
                let State::Ready {
                    revision: Some(expected),
                    ..
                } = &*state
                else {
                    anyhow::bail!("工作区尚未加载");
                };
                if revision(&tx)? != *expected {
                    return Err(SaveConflict::Revision.into());
                }
                *expected
            };
            let data = read::request_output_data(&tx, id)?.context("缺少 API 请求输出")?;
            tx.commit()?;
            let output = super::api_requests::decode_output(data)
                .context("恢复已保存的 API 请求输出失败")?;
            if let State::Ready {
                revision: Some(current),
                workspace,
                opened_outputs,
            } = &mut *store.lock_state()
                && *current == expected
                && workspace.api.deferred_outputs.contains(id)
            {
                opened_outputs.insert(id.to_owned(), Arc::new(output.clone()));
            }
            Ok(output)
        }
    }

    fn shared(&self) -> Self {
        Self {
            path: self.path.clone(),
            location: self.location.clone(),
            state: self.state.clone(),
            history_labels: self.history_labels.clone(),
        }
    }

    fn save_changes(
        &self,
        workspace: &Workspace,
        history: &[HistoryChange<'_>],
        superseded: Option<&AtomicBool>,
    ) -> Result<()> {
        let mut state = self.lock_state();
        if superseded.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Ok(());
        }
        if matches!(*state, State::Unloaded) {
            self.load_locked(&mut state, false)?;
        }
        let State::Ready {
            revision,
            workspace: previous,
            opened_outputs,
        } = &mut *state
        else {
            anyhow::bail!("工作空间无法保存，原文件保留");
        };
        let parent = self.path.parent().context("配置路径无效")?;
        if revision.is_none() {
            fs::create_dir_all(parent).context("创建配置目录失败")?;
        }
        let changes =
            WorkspaceChanges::between(revision.map(|_| previous.as_ref()), workspace, &self.path)?;
        if superseded.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Ok(());
        }
        let workspace_changed = !changes.is_empty();
        if workspace_changed || !history.is_empty() {
            *revision = Some(self.apply(&changes, history, *revision)?);
        }
        if workspace_changed {
            opened_outputs.retain(|id, _| workspace.api.deferred_outputs.contains(id));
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
            tx.execute_batch(API_SCHEMA)?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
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
        if history
            .iter()
            .any(|change| !matches!(change, HistoryChange::Append(_)))
        {
            self.history_labels
                .lock()
                .expect("执行历史摘要缓存锁已中毒")
                .clear();
        }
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
fn schema(db: &Connection) -> Result<Schema> {
    let application: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if application == 0 && version == 9 {
        return Ok(Schema::V9);
    }
    ensure!(application == APPLICATION_ID, "工作区数据库标识无效");
    ensure!(version == SCHEMA_VERSION, "工作区数据库版本无效");
    Ok(Schema::Current)
}

fn check_schema(db: &Connection) -> Result<()> {
    ensure!(
        matches!(schema(db)?, Schema::Current),
        "工作区数据库需要升级"
    );
    Ok(())
}

fn check_links(db: &Connection) -> Result<()> {
    ensure!(
        !db.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "工作区对象关联无效"
    );
    Ok(())
}

fn backup_database(source: &Path, destination: &Path) -> Result<()> {
    let reader = connect(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut copy = connect(
        destination,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    let backup = Backup::new(&reader, &mut copy).context("无法开始复制工作区")?;
    ensure!(
        backup.step(-1).context("复制工作区数据库失败")? == StepResult::Done,
        "无法读取一致的工作区副本"
    );
    drop(backup);
    let journal: String = copy.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
    ensure!(journal == "delete", "工作区副本仍在使用外部日志文件");
    Ok(())
}
fn revision(db: &Connection) -> Result<i64> {
    Ok(
        db.query_row("SELECT revision FROM workspace_state WHERE id=1", [], |r| {
            r.get(0)
        })?,
    )
}
