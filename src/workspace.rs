use crate::catalog::Tool;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

mod api_requests;
pub(crate) mod protected;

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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub comparison_cleared: bool,
}
impl Draft {
    pub fn new(tool: Tool) -> Self {
        Self {
            id: format!("tab-{:016x}", rand::random::<u64>()),
            tool,
            input: String::new(),
            secondary: String::new(),
            options: tool
                .fields()
                .into_iter()
                .map(|f| (f.key.into(), f.default.into()))
                .collect(),
            comparison_cleared: false,
        }
    }
    pub fn option(&self, key: &str) -> &str {
        self.options.get(key).map(String::as_str).unwrap_or("")
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ToolMemory {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_closed: Option<Draft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_sizes: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_sizes: Option<[f32; 2]>,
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
    // Missing in workspaces that could contain the old starter drafts.
    #[serde(default)]
    pub tool_memory: Option<BTreeMap<Tool, ToolMemory>>,
    #[serde(default)]
    pub module: Module,
    #[serde(default = "default_dark")]
    pub dark: bool,
    #[serde(default)]
    pub follow_system_theme: bool,
    #[serde(default)]
    pub general: crate::preferences::GeneralPreferences,
    #[serde(default)]
    pub models: crate::models::ModelCatalog,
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
            tool_memory: Some(BTreeMap::new()),
            tabs: vec![],
            module: Module::Home,
            dark: true,
            follow_system_theme: false,
            general: crate::preferences::GeneralPreferences::reset_defaults(),
            models: Default::default(),
            window_size: None,
            database: Default::default(),
            api: Default::default(),
        }
    }
}
impl Workspace {
    pub fn tool_memory(&self, tool: Tool) -> Option<&ToolMemory> {
        self.tool_memory.as_ref()?.get(&tool)
    }

    pub fn tool_memory_mut(&mut self, tool: Tool) -> &mut ToolMemory {
        self.tool_memory
            .get_or_insert_default()
            .entry(tool)
            .or_default()
    }

    pub fn disk_snapshot(&self) -> Self {
        let mut snapshot = self.clone();
        if snapshot.module == Module::Settings {
            snapshot.module = Module::Home;
        }
        snapshot.remove_sensitive_tool_drafts();
        snapshot.api = self.api.disk_snapshot();
        snapshot
    }

    fn remove_sensitive_tool_drafts(&mut self) {
        self.tabs.retain(|tab| !tab.tool.sensitive());
        if let Some(memory) = &mut self.tool_memory {
            for (&tool, entry) in memory {
                if tool.sensitive()
                    || entry
                        .last_closed
                        .as_ref()
                        .is_some_and(|draft| draft.tool != tool)
                {
                    entry.last_closed = None;
                }
            }
        }
        if !self
            .tabs
            .iter()
            .any(|tab| Some(&tab.id) == self.active_tab.as_ref())
        {
            self.active_tab = self.tabs.first().map(|t| t.id.clone());
        }
    }
}

fn clear_legacy_starter_drafts(tabs: &mut [Draft]) {
    use serde_json::Value;

    let samples: Value = serde_json::from_str(include_str!("../assets/tool-samples.json"))
        .expect("内置示例格式无效");
    let templates: Value = serde_json::from_str(include_str!("../assets/mermaid-templates.json"))
        .expect("内置模板格式无效");
    let flowchart = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "flowchart");
    for tab in tabs {
        let starter = match tab.tool {
            Tool::Markdown => samples["markdown"].as_str(),
            Tool::Mermaid if matches!(tab.option("template"), "" | "flowchart") => {
                flowchart.and_then(|t| t["source"].as_str())
            }
            _ => None,
        };
        if tab.secondary.is_empty() && starter == Some(tab.input.as_str()) {
            tab.input.clear();
        }
    }
}
pub struct Store {
    path: PathBuf,
}

#[derive(Serialize)]
struct WorkspaceFile {
    #[serde(flatten)]
    workspace: Workspace,
    #[serde(skip_serializing_if = "Option::is_none")]
    api_request_snapshots: Option<String>,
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
        #[derive(Deserialize)]
        struct RequestSnapshots<'a> {
            #[serde(borrow)]
            api_request_snapshots: Option<std::borrow::Cow<'a, str>>,
        }
        let snapshots: RequestSnapshots<'_> =
            serde_json::from_slice(&data).context("工作空间文件损坏，原文件已保留")?;
        ensure!(
            matches!(workspace.version, 1 | 2 | 3),
            "不支持此工作空间版本"
        );
        if let Some(snapshots) = snapshots.api_request_snapshots {
            api_requests::open(&self.path, &mut workspace.api, &snapshots)
                .context("恢复已保存的 API 请求快照失败")?;
        }
        workspace.version = 3;
        workspace.general.clamp_sizes();
        workspace
            .api
            .normalize_hierarchy()
            .context("API 工作空间资源关系无效")?;
        if workspace.tool_memory.is_none() {
            clear_legacy_starter_drafts(&mut workspace.tabs);
            workspace.tool_memory = Some(BTreeMap::new());
        }
        workspace.remove_sensitive_tool_drafts();
        Ok(workspace)
    }
    pub fn save(&self, workspace: &Workspace) -> Result<()> {
        let parent = self.path.parent().context("配置路径无效")?;
        fs::create_dir_all(parent).context("创建配置目录失败")?;
        let snapshot = workspace.disk_snapshot();
        let api_request_snapshots = api_requests::seal(&self.path, &workspace.api, &snapshot.api)
            .context("保护已保存的 API 请求快照失败")?;
        let data = serde_json::to_vec_pretty(&WorkspaceFile {
            workspace: snapshot,
            api_request_snapshots,
        })?;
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
        let memory = w.tool_memory_mut(Tool::Jwt);
        memory.last_closed = Some(draft.clone());
        memory.editor_sizes = Some([420., 380.]);
        w.tabs.push(draft);
        store.save(&w).unwrap();
        let bytes = fs::read_to_string(store.path()).unwrap();
        assert!(!bytes.contains("PRIVATE_TOKEN_DO_NOT_PERSIST"));
        let loaded = store.load().unwrap();
        assert_eq!(loaded.tabs.len(), 1);
        let memory = loaded.tool_memory(Tool::Jwt).unwrap();
        assert!(memory.last_closed.is_none());
        assert_eq!(memory.editor_sizes, Some([420., 380.]));
    }

    #[test]
    fn only_unchanged_legacy_starters_are_cleared_once() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        let markdown: serde_json::Value =
            serde_json::from_str(include_str!("../assets/tool-samples.json")).unwrap();
        let mermaid: serde_json::Value =
            serde_json::from_str(include_str!("../assets/mermaid-templates.json")).unwrap();
        let mut workspace = Workspace::default();
        for (tool, source) in [
            (Tool::Markdown, markdown["markdown"].as_str().unwrap()),
            (Tool::Mermaid, mermaid[0]["source"].as_str().unwrap()),
        ] {
            let mut starter = Draft::new(tool);
            starter.input = source.into();
            let mut edited = Draft::new(tool);
            edited.input = format!("{source}\n追加内容");
            workspace.tabs.extend([starter, edited]);
        }
        let mut saved = serde_json::to_value(&workspace).unwrap();
        saved.as_object_mut().unwrap().remove("tool_memory");
        let original = serde_json::to_vec(&saved).unwrap();
        fs::write(store.path(), &original).unwrap();

        let mut loaded = store.load().unwrap();
        for (index, (before, after)) in workspace.tabs.iter().zip(&loaded.tabs).enumerate() {
            assert_eq!(after.id, before.id);
            assert_eq!(after.input, if index % 2 == 0 { "" } else { &before.input });
            assert_eq!(after.options, before.options);
        }
        assert_eq!(fs::read(store.path()).unwrap(), original);
        loaded.tabs[0].input = workspace.tabs[0].input.clone();
        loaded.tabs[2].input = workspace.tabs[2].input.clone();
        store.save(&loaded).unwrap();
        let reloaded = store.load().unwrap();
        for (before, after) in workspace.tabs.iter().zip(&reloaded.tabs) {
            assert_eq!(after.input, before.input);
        }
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
    fn api_request_snapshot_protects_exact_body_uploads_and_binary_output() {
        use crate::api::{Body, BodyKind, Container, Field, Request, RequestOutput, Response};

        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.json"));
        let project = Container::default();
        let request = Request {
            parent: Some(project.id.clone()),
            headers: vec![Field::new("Authorization", "SYNTHETIC_AUTHORIZATION")],
            query: vec![Field::new("token", "SYNTHETIC_QUERY_TOKEN")],
            body: Body {
                kind: BodyKind::Json,
                text: "{\"password\": \"SYNTHETIC_UNFINISHED_JSON\"".into(),
                path: Some(tmp.path().join("synthetic-upload.bin")),
                binary: Some(vec![0, 255, 128, 42]),
                fields: vec![Field {
                    file: true,
                    path: Some(tmp.path().join("synthetic-form-upload.bin")),
                    ..Field::new("attachment", "")
                }],
                ..Body::default()
            },
            ..Request::default()
        };
        let bytes = vec![0, 255, 13, 10, 128, 42];
        let mut workspace = Workspace::default();
        workspace.api.containers.push(project);
        workspace.api.requests.push(request.clone());
        workspace.api.request_outputs.insert(
            request.id.clone(),
            std::sync::Arc::new(RequestOutput {
                response: Some(Response {
                    body: bytes.clone(),
                    headers: vec![("Set-Cookie".into(), "SYNTHETIC_RESPONSE_COOKIE".into())],
                    ..Response::default()
                }),
                ..RequestOutput::default()
            }),
        );
        store.save(&workspace).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded.api.requests[0], request);
        assert_eq!(
            loaded.api.request_outputs[&request.id]
                .response
                .as_ref()
                .unwrap()
                .body,
            bytes
        );
        let disk = fs::read_to_string(store.path()).unwrap();
        let export = crate::api::exchange::export(&loaded.api, None).unwrap();
        for private in [
            "SYNTHETIC_AUTHORIZATION",
            "SYNTHETIC_QUERY_TOKEN",
            "SYNTHETIC_UNFINISHED_JSON",
            "synthetic-upload.bin",
            "synthetic-form-upload.bin",
            "SYNTHETIC_RESPONSE_COOKIE",
        ] {
            assert!(!disk.contains(private));
            assert!(!export.contains(private));
        }
        let mut invalid: serde_json::Value = serde_json::from_str(&disk).unwrap();
        invalid["api_request_snapshots"] = "AAAA".into();
        let invalid = serde_json::to_vec(&invalid).unwrap();
        fs::write(store.path(), &invalid).unwrap();
        assert!(
            store
                .load()
                .unwrap_err()
                .to_string()
                .contains("恢复已保存的 API 请求快照失败")
        );
        assert_eq!(fs::read(store.path()).unwrap(), invalid);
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
            expected.tool_memory = Some(BTreeMap::new());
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
            expected.tool_memory = Some(BTreeMap::new());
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
