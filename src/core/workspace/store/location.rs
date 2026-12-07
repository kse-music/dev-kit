use super::{DATABASE_FILE, SaveConflict, State, Store, check_schema, connect, revision};
use anyhow::{Context, Result, ensure};
use rusqlite::{
    OpenFlags, TransactionBehavior,
    backup::{Backup, StepResult},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};

#[derive(Clone)]
pub(super) struct Location(PathBuf);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Locator {
    directory: PathBuf,
}

impl Location {
    pub(super) fn new(config_dir: PathBuf) -> Self {
        Self(config_dir)
    }

    pub(super) fn config_dir(&self) -> &Path {
        &self.0
    }

    pub(super) fn default_path(&self) -> PathBuf {
        self.0.join(DATABASE_FILE)
    }

    fn locator(&self) -> PathBuf {
        self.0.join("storage-location.json")
    }

    pub(super) fn path(&self) -> Result<PathBuf> {
        Ok(self
            .configured_path()?
            .unwrap_or_else(|| self.default_path()))
    }

    fn configured_path(&self) -> Result<Option<PathBuf>> {
        let Some(locator) = self.read_locator()? else {
            return Ok(None);
        };
        Ok(Some(locator.directory.join(DATABASE_FILE)))
    }

    fn read_locator(&self) -> Result<Option<Locator>> {
        let bytes = match fs::read(self.locator()) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("无法读取数据目录设置"),
        };
        let locator: Locator = serde_json::from_slice(&bytes).context("数据目录设置无效")?;
        ensure!(locator.directory.is_absolute(), "数据目录设置无效");
        Ok(Some(locator))
    }

    pub(super) fn check_current(&self, path: &Path) -> Result<()> {
        let configured = self.configured_path()?;
        if configured.as_deref().unwrap_or(&self.default_path()) != path {
            return Err(SaveConflict::Location.into());
        }
        if configured.is_some() {
            ensure!(
                path.try_exists().context("无法访问已设置的数据目录")?,
                "已设置的数据目录中缺少工作区数据库"
            );
        }
        Ok(())
    }

    fn save(&self, directory: &Path) -> Result<()> {
        fs::create_dir_all(&self.0).context("创建配置目录失败")?;
        let mut file = NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer(
            &mut file,
            &Locator {
                directory: directory.to_owned(),
            },
        )?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(self.locator()).map_err(|error| error.error)?;
        Ok(())
    }
}

impl Store {
    /// Prepare a move after saving any pending changes. Run the returned operation off the UI thread.
    pub fn prepare_move(
        &self,
        directory: PathBuf,
    ) -> Result<impl FnOnce() -> Result<Option<Self>> + Send + 'static + use<>> {
        let location = self
            .location
            .clone()
            .context("当前工作区不支持更改数据目录")?;
        let source = self.path.clone();
        let state = self.lock_state();
        let State::Ready {
            revision: Some(expected),
            workspace,
            opened_outputs,
        } = &*state
        else {
            anyhow::bail!("请先保存工作区，再更改数据目录");
        };
        let expected = *expected;
        let workspace = workspace.clone();
        let opened_outputs = opened_outputs.clone();
        Ok(move || {
            let Some(path) = move_workspace(&location, &source, expected, &directory)? else {
                return Ok(None);
            };
            let next = Self {
                location: Some(location),
                ..Self::at(path)
            };
            *next.lock_state() = State::Ready {
                revision: Some(expected),
                workspace,
                opened_outputs,
            };
            Ok(Some(next))
        })
    }
}

fn move_workspace(
    location: &Location,
    source: &Path,
    expected: i64,
    directory: &Path,
) -> Result<Option<PathBuf>> {
    location.check_current(source)?;
    let directory = std::path::absolute(directory).context("目标数据目录无效")?;
    ensure!(directory.is_dir(), "目标数据目录不可访问");
    let source_dir = source.parent().context("当前数据目录无效")?;
    if directory.canonicalize()? == source_dir.canonicalize()? {
        return Ok(None);
    }
    for name in [
        DATABASE_FILE,
        "workspace.sqlite3-journal",
        "workspace.sqlite3-wal",
        "workspace.sqlite3-shm",
        "workspace.key",
    ] {
        match fs::symlink_metadata(directory.join(name)) {
            Ok(_) => anyhow::bail!("目标目录已有工作区文件，请选择其他目录"),
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(error) => return Err(error).context("无法检查目标数据目录"),
        }
    }
    let mut source_db = connect(source, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    // Hold the writer lock across both the backup and the locator change.
    let tx = source_db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .context("无法锁定当前工作区")?;
    location.check_current(source)?;
    check_schema(&tx)?;
    ensure!(
        revision(&tx)? == expected,
        "工作区已被其他实例修改，请重新启动 DevKit"
    );

    let stage = tempfile::tempdir_in(&directory).context("无法在目标目录创建暂存区")?;
    let staged_db = stage.path().join(DATABASE_FILE);
    {
        let reader = connect(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut copy = connect(
            &staged_db,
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
    }
    #[cfg(unix)]
    let staged_key = stage_key(source, &staged_db)?;

    {
        let copy = connect(&staged_db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let integrity: String = copy.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        ensure!(
            integrity == "ok" && revision(&copy)? == expected,
            "工作区副本校验失败"
        );
    }
    let (_, loaded) = Store::at(staged_db.clone())
        .read_snapshot()
        .context("无法重新打开工作区副本")?;
    #[cfg(unix)]
    for model in &loaded.models.remote {
        model
            .connection_key(&staged_db)
            .context("工作区副本无法读取模型凭据")?;
    }
    #[cfg(not(unix))]
    drop(loaded);

    let target = directory.join(DATABASE_FILE);
    #[cfg(unix)]
    let mut published_key = staged_key
        .map(|key| publish(key, target.with_file_name("workspace.key")))
        .transpose()?;
    let mut published_db = publish(staged_db, target.clone())?;
    location
        .save(&directory)
        .context("无法保存新的数据目录设置")?;
    published_db.disable_cleanup(true);
    #[cfg(unix)]
    if let Some(key) = &mut published_key {
        key.disable_cleanup(true);
    }
    Ok(Some(target))
}

#[cfg(unix)]
fn stage_key(source: &Path, staged_db: &Path) -> Result<Option<PathBuf>> {
    let path = staged_db.with_file_name("workspace.key");
    if !source.with_file_name("workspace.key").try_exists()? {
        return Ok(None);
    }
    let key = zeroize::Zeroizing::new(super::super::protected::workspace_key(source, false)?);
    let mut file = NamedTempFile::new_in(path.parent().context("工作区密钥目录无效")?)?;
    file.write_all(&*key)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(&path).map_err(|error| error.error)?;
    Ok(Some(path))
}

fn publish(staged: PathBuf, target: PathBuf) -> Result<TempPath> {
    File::options().write(true).open(&staged)?.sync_all()?;
    TempPath::try_from_path(staged)?
        .persist_noclobber(&target)
        .map_err(|error| error.error)
        .context("无法在目标数据目录启用工作区文件")?;
    // If saving the locator fails, clean up only the file published by this move.
    Ok(TempPath::try_from_path(target)?)
}
