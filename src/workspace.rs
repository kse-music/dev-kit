use crate::catalog::Tool;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Module {
    #[serde(alias = "Elasticsearch")]
    Tools,
    Database,
    Http,
    #[default]
    Home,
    Settings,
}

impl Module {
    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "首页",
            Self::Tools => "工具",
            Self::Database => "数据库",
            Self::Http => "API",
            Self::Settings => "设置",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Draft {
    pub id: String,
    pub tool: Tool,
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub secondary: String,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
}
impl Draft {
    pub fn new(tool: Tool) -> Self {
        Self {
            id: format!("tab-{:016x}", rand::random::<u64>()),
            tool,
            input: match tool {
                Tool::Markdown => serde_json::from_str::<serde_json::Value>(include_str!(
                    "../assets/tool-samples.json"
                ))
                .unwrap()["markdown"]
                    .as_str()
                    .unwrap()
                    .into(),
                Tool::Mermaid => serde_json::from_str::<serde_json::Value>(include_str!(
                    "../assets/mermaid-templates.json"
                ))
                .unwrap()[0]["source"]
                    .as_str()
                    .unwrap()
                    .into(),
                _ => String::new(),
            },
            secondary: String::new(),
            options: tool
                .fields()
                .into_iter()
                .map(|f| (f.key.into(), f.default.into()))
                .collect(),
        }
    }
    pub fn option(&self, key: &str) -> &str {
        self.options.get(key).map(String::as_str).unwrap_or("")
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Workspace {
    pub version: u32,
    #[serde(default, deserialize_with = "deserialize_supported_tabs")]
    pub tabs: Vec<Draft>,
    #[serde(default)]
    pub active_tab: Option<String>,
    #[serde(default)]
    pub module: Module,
    #[serde(default = "default_dark")]
    pub dark: bool,
    #[serde(default)]
    pub follow_system_theme: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_size: Option<WindowSize>,
    #[serde(default)]
    pub database: crate::database::SavedDatabase,
    #[serde(default)]
    pub api: crate::api::SavedApi,
}
fn deserialize_supported_tabs<'de, D>(deserializer: D) -> std::result::Result<Vec<Draft>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let saved = Vec::<serde_json::Value>::deserialize(deserializer)?;
    let mut tabs = Vec::new();
    for tab in saved {
        if tab.get("tool").is_some_and(|tool| {
            tool.is_string() && serde_json::from_value::<Tool>(tool.clone()).is_err()
        }) {
            continue;
        }
        let mut draft: Draft = serde_json::from_value(tab).map_err(serde::de::Error::custom)?;
        if draft.tool == Tool::Json {
            // Drop the retired mode while preserving any text from the former editable result.
            draft.options.remove("mode");
        }
        tabs.push(draft);
    }
    Ok(tabs)
}
fn default_dark() -> bool {
    true
}
impl Default for Workspace {
    fn default() -> Self {
        Self {
            version: 3,
            active_tab: None,
            tabs: vec![],
            module: Module::Home,
            dark: true,
            follow_system_theme: false,
            window_size: None,
            database: Default::default(),
            api: Default::default(),
        }
    }
}
impl Workspace {
    pub fn disk_snapshot(&self) -> Self {
        let mut snapshot = self.clone();
        if snapshot.module == Module::Settings {
            snapshot.module = Module::Home;
        }
        snapshot.tabs.retain(|tab| !tab.tool.sensitive());
        snapshot.api = self.api.disk_snapshot();
        if !snapshot
            .tabs
            .iter()
            .any(|tab| Some(&tab.id) == snapshot.active_tab.as_ref())
        {
            snapshot.active_tab = snapshot.tabs.first().map(|t| t.id.clone());
        }
        snapshot
    }
}
pub struct Store {
    path: PathBuf,
}
impl Store {
    pub fn standard() -> Result<Self> {
        let dirs = directories::ProjectDirs::from("local", "DevKit", "DevKit")
            .context("无法定位本地配置目录")?;
        Ok(Self {
            path: dirs.config_dir().join("workspace.json"),
        })
    }
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn load(&self) -> Result<Workspace> {
        if !self.path.exists() {
            return Ok(Workspace::default());
        }
        let data = fs::read(&self.path).context("读取工作空间失败")?;
        let mut workspace: Workspace =
            serde_json::from_slice(&data).context("工作空间文件损坏，原文件已保留")?;
        ensure!(
            matches!(workspace.version, 1 | 2 | 3),
            "不支持此工作空间版本"
        );
        workspace.version = 3;
        workspace
            .api
            .normalize_hierarchy()
            .context("API 工作空间资源关系无效")?;
        workspace.tabs.retain(|tab| !tab.tool.sensitive());
        if !workspace
            .tabs
            .iter()
            .any(|tab| Some(&tab.id) == workspace.active_tab.as_ref())
        {
            workspace.active_tab = workspace.tabs.first().map(|tab| tab.id.clone());
        }
        Ok(workspace)
    }
    pub fn save(&self, workspace: &Workspace) -> Result<()> {
        let parent = self.path.parent().context("配置路径无效")?;
        fs::create_dir_all(parent).context("创建配置目录失败")?;
        let data = serde_json::to_vec_pretty(&workspace.disk_snapshot())?;
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&data)?;
        file.as_file().sync_all()?;
        file.persist(&self.path)
            .map_err(|e| e.error)
            .context("原子保存工作空间失败")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_workspace_starts_on_home_without_tool_drafts() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        let workspace = store.load().unwrap();
        assert_eq!(workspace.module, Module::Home);
        assert!(workspace.tabs.is_empty());
        assert!(workspace.active_tab.is_none());
        assert!(!store.path().exists());
    }

    #[test]
    fn sensitive_drafts_never_reach_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        let mut w = Workspace::default();
        w.tabs.push(Draft::new(Tool::Json));
        let mut draft = Draft::new(Tool::Jwt);
        draft.input = "PRIVATE_TOKEN_DO_NOT_PERSIST".into();
        draft.secondary = "PRIVATE_TOKEN_DO_NOT_PERSIST".into();
        draft
            .options
            .insert("key".into(), "PRIVATE_TOKEN_DO_NOT_PERSIST".into());
        w.tabs.push(draft);
        store.save(&w).unwrap();
        let bytes = fs::read_to_string(store.path()).unwrap();
        assert!(!bytes.contains("PRIVATE_TOKEN_DO_NOT_PERSIST"));
        assert_eq!(store.load().unwrap().tabs.len(), 1);
    }
    fn legacy_workspace() -> serde_json::Value {
        serde_json::json!({
            "version": 1,
            "projects": [
                {"id": "personal", "name": "个人工作空间"},
                {"id": "orders", "name": "订单服务"}
            ],
            "active_project": "orders",
            "tabs": [
                {"id": "personal-json", "project": "personal", "tool": "json",
                 "input": "{\"draft\":1}", "secondary": "第一份草稿", "options": {"indent": "2"}},
                {"id": "orders-json", "project": "orders", "tool": "json",
                 "input": "{\"draft\":2}", "secondary": "第二份草稿", "options": {"indent": "4"}}
            ],
            "active_tab": "orders-json", "module": "Database", "dark": false
        })
    }

    #[test]
    fn unsupported_tabs_preserve_supported_drafts_and_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        let mut saved = legacy_workspace();
        let mut unsupported = saved["tabs"][1].clone();
        unsupported["id"] = "unsupported-tab".into();
        unsupported["tool"] = "unsupported-tool".into();
        saved["tabs"]
            .as_array_mut()
            .unwrap()
            .push(unsupported.clone());
        saved["active_tab"] = "unsupported-tab".into();
        let original = serde_json::to_vec_pretty(&saved).unwrap();
        fs::write(store.path(), &original).unwrap();

        let loaded = store.load().unwrap();
        assert_eq!(loaded.tabs.len(), 2);
        assert_eq!(loaded.active_tab.as_deref(), Some("personal-json"));
        assert_eq!(loaded.tabs[1].input, "{\"draft\":2}");
        assert_eq!(loaded.tabs[1].secondary, "第二份草稿");
        assert_eq!(loaded.tabs[1].option("indent"), "4");
        assert_eq!(loaded.module, Module::Database);
        assert!(!loaded.dark);
        assert!(!loaded.follow_system_theme);
        assert_eq!(fs::read(store.path()).unwrap(), original);
        store.save(&loaded).unwrap();
        assert!(
            !fs::read_to_string(store.path())
                .unwrap()
                .contains("unsupported-tool")
        );

        saved["tabs"] = serde_json::json!([unsupported]);
        fs::write(store.path(), serde_json::to_vec(&saved).unwrap()).unwrap();
        let loaded = store.load().unwrap();
        assert!(loaded.tabs.is_empty());
        assert!(loaded.active_tab.is_none());
    }
    #[test]
    fn invalid_api_parent_is_reported_without_rewriting_the_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        let mut saved = serde_json::to_value(Workspace::default()).unwrap();
        saved["api"] = serde_json::json!({"requests":[{"id":"get","parent":"missing"}]});
        let original = serde_json::to_vec(&saved).unwrap();
        fs::write(store.path(), &original).unwrap();
        let error = store.load().unwrap_err();
        assert!(format!("{error:#}").contains("父级不存在"));
        assert_eq!(fs::read(store.path()).unwrap(), original);
    }

    #[test]
    fn removed_es_workspace_restores_tools_without_losing_saved_data() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        for version in [1, 2, 3] {
            let mut saved = legacy_workspace();
            saved["version"] = version.into();
            saved["database"] = serde_json::json!({
                "connections": [{
                    "id": "saved-connection", "name": "测试连接", "command": "SELECT 1",
                    "config": {"driver": "mysql", "settings": {
                        "host": "localhost", "port": 3306, "user": "test", "database": "test"
                    }}
                }],
                "active_connection": "saved-connection"
            });
            saved["api"] = serde_json::json!({
                "requests": [{
                    "id": "saved-request", "name": "测试请求", "url": "https://example.com/check"
                }],
                "active_request": "saved-request", "open_tabs": ["saved-request"]
            });
            let mut expected: Workspace = serde_json::from_value(saved.clone()).unwrap();
            expected.version = 3;
            expected.module = Module::Tools;
            saved["module"] = "Elasticsearch".into();
            let original = serde_json::to_vec(&saved).unwrap();
            fs::write(store.path(), &original).unwrap();

            let loaded = store.load().unwrap();
            assert_eq!(loaded.api.containers.len(), 1);
            let project = &loaded.api.containers[0];
            assert_eq!(project.name, "历史请求");
            assert_eq!(project.kind, crate::api::ContainerKind::Project);
            assert!(project.parent.is_none());
            expected.api.containers.push(project.clone());
            expected.api.requests[0].parent = Some(project.id.clone());
            assert_eq!(
                serde_json::to_value(&loaded).unwrap(),
                serde_json::to_value(&expected).unwrap()
            );
            assert_eq!(fs::read(store.path()).unwrap(), original);
            store.save(&loaded).unwrap();
            let persisted: serde_json::Value =
                serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
            assert_eq!(persisted["module"], "Tools");
            assert_eq!(
                serde_json::to_value(store.load().unwrap()).unwrap(),
                serde_json::to_value(&expected).unwrap()
            );
        }
    }

    #[test]
    fn removed_tool_drafts_do_not_block_workspace_loading() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        for version in [1, 2] {
            let mut saved = legacy_workspace();
            saved["version"] = version.into();
            saved["active_tab"] = "personal-json".into();
            let mut expected: Workspace = serde_json::from_value(saved.clone()).unwrap();
            expected.version = 3;
            let removed = serde_json::json!({
                "id": "removed-tab", "tool": "attendance",
                "input": "OLD_REMOVED_TOOL_DRAFT", "options": {}
            });
            saved["tabs"].as_array_mut().unwrap().push(removed.clone());
            saved["active_tab"] = "removed-tab".into();
            let original = serde_json::to_vec_pretty(&saved).unwrap();
            fs::write(store.path(), &original).unwrap();

            let loaded = store.load().unwrap();
            assert_eq!(
                serde_json::to_value(&loaded).unwrap(),
                serde_json::to_value(&expected).unwrap()
            );
            assert_eq!(fs::read(store.path()).unwrap(), original);
            store.save(&loaded).unwrap();
            let persisted = fs::read_to_string(store.path()).unwrap();
            assert!(!persisted.contains("OLD_REMOVED_TOOL_DRAFT"));
            assert!(!persisted.contains("attendance"));

            saved["tabs"] = serde_json::json!([removed]);
            fs::write(store.path(), serde_json::to_vec(&saved).unwrap()).unwrap();
            let loaded = store.load().unwrap();
            assert!(loaded.tabs.is_empty());
            assert!(loaded.active_tab.is_none());
        }
    }

    #[test]
    fn malformed_supported_tabs_are_reported_and_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        let mut workspace = Workspace::default();
        workspace.tabs.push(Draft::new(Tool::Json));
        let saved = serde_json::to_value(workspace).unwrap();
        for tool in [serde_json::json!("json"), serde_json::Value::Null] {
            let mut malformed = saved.clone();
            malformed["tabs"][0]["tool"] = tool;
            malformed["tabs"][0]["input"] = serde_json::json!(42);
            let original = serde_json::to_vec(&malformed).unwrap();
            fs::write(store.path(), &original).unwrap();
            assert!(store.load().is_err());
            assert_eq!(fs::read(store.path()).unwrap(), original);
        }
    }
    #[test]
    fn legacy_projects_merge_without_losing_distinct_drafts() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        let original = serde_json::to_vec_pretty(&legacy_workspace()).unwrap();
        fs::write(store.path(), &original).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded.version, 3);
        assert_eq!(loaded.active_tab.as_deref(), Some("orders-json"));
        assert_eq!(loaded.tabs.len(), 2);
        assert_eq!(loaded.tabs[0].tool, loaded.tabs[1].tool);
        assert_eq!(loaded.tabs[0].input, "{\"draft\":1}");
        assert_eq!(loaded.tabs[1].input, "{\"draft\":2}");
        assert_eq!(loaded.tabs[0].option("indent"), "2");
        assert_eq!(loaded.tabs[1].option("indent"), "4");
        assert_eq!(fs::read(store.path()).unwrap(), original);
        store.save(&loaded).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        assert_eq!(saved["version"], 3);
        assert!(saved.get("projects").is_none());
        assert!(saved.get("active_project").is_none());
        assert!(
            saved["tabs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|tab| tab.get("project").is_none())
        );
        let reloaded = store.load().unwrap();
        assert_eq!(
            serde_json::to_value(&reloaded).unwrap(),
            serde_json::to_value(&loaded).unwrap()
        );
        fs::write(store.path(), "broken").unwrap();
        assert!(store.load().is_err());
        assert_eq!(fs::read_to_string(store.path()).unwrap(), "broken");
    }

    #[test]
    fn unknown_workspace_versions_are_reported_and_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        let mut saved = serde_json::to_value(Workspace::default()).unwrap();
        saved["version"] = 99.into();
        let original = serde_json::to_vec(&saved).unwrap();
        fs::write(store.path(), &original).unwrap();
        assert!(store.load().is_err());
        assert_eq!(fs::read(store.path()).unwrap(), original);
    }
}
