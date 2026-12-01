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
mod location;
mod read;

const DATABASE_FILE: &str = "workspace.sqlite3";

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
    state: RefCell<State>,
}

impl Store {
    pub fn standard() -> Result<Self> {
        #[cfg(windows)]
        let directory = {
            let dirs = directories::ProjectDirs::from_path(PathBuf::from("DevKit"))
                .context("无法定位本地配置目录")?;
            let config = dirs.config_dir();
            match location::normalize_windows_config(config) {
                Ok(()) => config.to_owned(),
                Err(error) => {
                    log::warn!("无法整理 DevKit 配置目录，将继续使用原目录：{error:#}");
                    location::legacy_windows_config(config)
                }
            }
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
        let (revision, workspace) = if self.path.try_exists().context("检查工作区路径失败")?
        {
            let mut db = connect(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let tx = db.transaction()?;
            let version = schema_version(&tx)?;
            ensure!(
                !tx.prepare("PRAGMA foreign_key_check")?.exists([])?,
                "工作区对象关联无效"
            );
            let revision = revision(&tx)?;
            let workspace = read::workspace(&tx, &self.path, version)?;
            tx.commit()?;
            (Some(revision), workspace)
        } else {
            (None, Workspace::default())
        };
        *self.state.borrow_mut() = State::Ready {
            revision,
            workspace: Box::new(workspace.clone()),
        };
        Ok(workspace)
    }

    pub fn save(&self, workspace: &Workspace) -> Result<()> {
        if matches!(*self.state.borrow(), State::Unloaded) {
            self.load()?;
        }
        let mut state = self.state.borrow_mut();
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
        let changes =
            WorkspaceChanges::between(revision.map(|_| previous.as_ref()), workspace, &self.path)?;
        if !changes.is_empty() {
            *revision = Some(self.apply(&changes, *revision)?);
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

    fn apply(&self, changes: &WorkspaceChanges, expected: Option<i64>) -> Result<i64> {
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
            let version = schema_version(&tx)?;
            ensure!(
                revision(&tx)? == expected,
                "工作区已被其他实例修改，请重新载入后保存"
            );
            if version == 1 {
                tx.execute_batch(
                    "ALTER TABLE workspace_state ADD COLUMN shortcuts TEXT NOT NULL DEFAULT '{}';",
                )?;
            }
            if version < 3 {
                tx.execute_batch(
                    "CREATE TABLE api_history_snapshots (
                        history_id TEXT PRIMARY KEY NOT NULL REFERENCES api_history(id) DEFERRABLE INITIALLY DEFERRED,
                        ciphertext BLOB NOT NULL
                    );
                    PRAGMA user_version = 3;",
                )?;
            }
        } else {
            tx.execute_batch(include_str!("schema.sql"))?;
        }
        changes.apply(&tx)?;
        let rev: i64 = tx.query_row(
            "UPDATE workspace_state SET revision=revision+1 WHERE id=1 RETURNING revision",
            [],
            |r| r.get(0),
        )?;
        tx.commit().context("提交工作区更改失败")?;
        drop(db);
        if let Some(file) = temporary {
            file.persist_noclobber(&self.path)
                .map_err(|e| e.error)
                .context("无法启用新工作区，请检查目标路径并重新载入")?;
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
fn schema_version(db: &Connection) -> Result<i64> {
    let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    ensure!(matches!(version, 1..=3), "不支持此工作区数据库版本");
    Ok(version)
}
fn revision(db: &Connection) -> Result<i64> {
    Ok(
        db.query_row("SELECT revision FROM workspace_state WHERE id=1", [], |r| {
            r.get(0)
        })?,
    )
}
