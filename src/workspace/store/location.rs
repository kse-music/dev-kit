use super::{DATABASE_FILE, State, Store, connect, revision, schema_version};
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
struct Locator {
    directory: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relative_directory: Option<PathBuf>,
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
        let directory = match locator.relative_directory {
            Some(relative) => {
                ensure!(
                    relative
                        .components()
                        .all(|part| matches!(part, std::path::Component::Normal(_))),
                    "数据目录设置无效"
                );
                self.0.join(relative)
            }
            None => locator.directory,
        };
        Ok(Some(directory.join(DATABASE_FILE)))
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
        ensure!(
            configured.as_deref().unwrap_or(&self.default_path()) == path,
            "数据目录已由其他实例更改，请重新启动 DevKit"
        );
        if configured.is_some() {
            ensure!(
                path.try_exists().context("无法访问已设置的数据目录")?,
                "已设置的数据目录中缺少工作区数据库"
            );
        }
        Ok(())
    }

    fn save(&self, directory: &Path) -> Result<()> {
        self.write_locator(&Locator {
            directory: directory.to_owned(),
            relative_directory: None,
        })
    }

    fn write_locator(&self, locator: &Locator) -> Result<()> {
        fs::create_dir_all(&self.0).context("创建配置目录失败")?;
        let mut file = NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer(&mut file, locator)?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(self.locator()).map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(windows)]
pub(super) fn legacy_windows_config(config: &Path) -> PathBuf {
    config.with_file_name("DevKit").join("config")
}

#[cfg(windows)]
pub(super) fn normalize_windows_config(config: &Path) -> Result<()> {
    use std::os::windows::fs::MetadataExt;

    let source = legacy_windows_config(config);
    if !source.try_exists()? {
        return Ok(());
    }
    let previous = Location::new(source.clone());
    let next = Location::new(config.to_owned());
    if next.default_path().try_exists()? || next.locator().try_exists()? {
        return Ok(());
    }
    ensure!(!config.try_exists()?, "新的配置目录已存在");
    let parent = source.parent().context("原配置目录无效")?;
    const REPARSE_POINT: u32 = 0x400;
    for path in [config.parent().context("新配置目录无效")?, parent, &source] {
        let metadata = fs::symlink_metadata(path)?;
        ensure!(
            metadata.is_dir() && metadata.file_attributes() & REPARSE_POINT == 0,
            "配置目录不能通过重解析点迁移"
        );
    }

    if let Some(mut locator) = previous.read_locator()?
        && locator.relative_directory.is_none()
    {
        let relative = locator
            .directory
            .strip_prefix(&source)
            .ok()
            .map(Path::to_owned)
            .or_else(|| {
                locator
                    .directory
                    .canonicalize()
                    .ok()?
                    .strip_prefix(source.canonicalize().ok()?)
                    .ok()
                    .map(Path::to_owned)
            });
        if let Some(relative) = relative {
            // Keep the custom path inside the configuration directory usable across the rename.
            locator.relative_directory = Some(relative);
            previous.write_locator(&locator)?;
        }
    }

    if let Err(error) = fs::rename(&source, config) {
        // Another startup can finish the migration between the existence checks and the rename.
        if config.is_dir() && !source.try_exists()? {
            return Ok(());
        }
        return Err(error).context("迁移原配置目录失败");
    }
    if let Err(error) = fs::remove_dir(parent)
        && !matches!(
            error.kind(),
            ErrorKind::DirectoryNotEmpty | ErrorKind::NotFound
        )
    {
        log::warn!("无法移除旧的空配置目录：{error}");
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn normalizing_config_preserves_existing_files_and_a_nested_data_directory() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        let legacy = legacy_windows_config(&config);
        let custom = legacy.join("自定义数据");
        let tools = legacy.join("local-model-tools");
        fs::create_dir_all(&custom).unwrap();
        fs::create_dir(&tools).unwrap();
        fs::write(tools.join("fixture.txt"), b"tool").unwrap();
        fs::write(legacy.join("workspace.json"), b"backup").unwrap();
        let mut workspace = super::super::Workspace::default();
        workspace.dark = false;
        Store::at(custom.join(DATABASE_FILE))
            .save(&workspace)
            .unwrap();
        Location::new(legacy.clone()).save(&custom).unwrap();

        normalize_windows_config(&config).unwrap();
        normalize_windows_config(&config).unwrap();
        let store = Store::in_config_dir(config.clone());
        assert_eq!(store.data_directory(), config.join("自定义数据"));
        assert_eq!(store.load().unwrap(), workspace);
        assert_eq!(fs::read(config.join("workspace.json")).unwrap(), b"backup");
        assert_eq!(
            fs::read(store.local_tools_directory().join("fixture.txt")).unwrap(),
            b"tool"
        );
        assert!(!legacy.parent().unwrap().exists());
    }

    #[test]
    fn normalizing_config_preserves_external_storage_and_respects_existing_destination() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        let legacy = legacy_windows_config(&config);
        let workspace = super::super::Workspace::default();
        Store::at(external.path().join(DATABASE_FILE))
            .save(&workspace)
            .unwrap();
        Location::new(legacy.clone()).save(external.path()).unwrap();

        fs::create_dir(&config).unwrap();
        fs::write(config.join("keep.txt"), b"existing").unwrap();
        assert!(normalize_windows_config(&config).is_err());
        assert_eq!(fs::read(config.join("keep.txt")).unwrap(), b"existing");
        assert_eq!(
            Store::in_config_dir(legacy.clone()).load().unwrap(),
            workspace
        );

        let alternate = root.path().join("alternate");
        fs::rename(&config, alternate).unwrap();
        normalize_windows_config(&config).unwrap();
        let store = Store::in_config_dir(config);
        assert_eq!(store.data_directory(), external.path());
        assert_eq!(store.load().unwrap(), workspace);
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
        let state = self.state.borrow();
        let State::Ready {
            revision: Some(expected),
            workspace,
        } = &*state
        else {
            anyhow::bail!("请先保存工作区，再更改数据目录");
        };
        let expected = *expected;
        let workspace = workspace.clone();
        Ok(move || {
            let Some(path) = move_workspace(&location, &source, expected, &directory)? else {
                return Ok(None);
            };
            let next = Self {
                location: Some(location),
                ..Self::at(path)
            };
            *next.state.borrow_mut() = State::Ready {
                revision: Some(expected),
                workspace,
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
    schema_version(&tx)?;
    ensure!(
        revision(&tx)? == expected,
        "工作区已被其他实例修改，请重新启动 DevKit"
    );

    let stage = tempfile::tempdir_in(&directory).context("无法在目标目录创建暂存区")?;
    let staged_db = stage.path().join(DATABASE_FILE);
    let reader = connect(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    {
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
    let loaded = Store::at(staged_db.clone())
        .load()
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
