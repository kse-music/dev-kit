use crate::catalog::Tool;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod api_requests;
mod store;
pub use store::Store;
pub(crate) mod protected;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Module {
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolMemory {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_closed: Option<Draft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_sizes: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_sizes: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub tabs: Vec<Draft>,
    pub active_tab: Option<String>,
    pub tool_memory: BTreeMap<Tool, ToolMemory>,
    pub module: Module,
    pub dark: bool,
    pub follow_system_theme: bool,
    pub general: crate::preferences::GeneralPreferences,
    pub shortcuts: crate::preferences::Shortcuts,
    pub models: crate::models::ModelCatalog,
    pub window_size: Option<WindowSize>,
    pub database: crate::database::SavedDatabase,
    pub api: crate::api::SavedApi,
}
impl Default for Workspace {
    fn default() -> Self {
        Self {
            active_tab: None,
            tool_memory: BTreeMap::new(),
            tabs: vec![],
            module: Module::Home,
            dark: true,
            follow_system_theme: false,
            general: crate::preferences::GeneralPreferences::reset_defaults(),
            shortcuts: Default::default(),
            models: Default::default(),
            window_size: None,
            database: Default::default(),
            api: Default::default(),
        }
    }
}
impl Workspace {
    pub fn tool_memory(&self, tool: Tool) -> Option<&ToolMemory> {
        self.tool_memory.get(&tool)
    }

    pub fn tool_memory_mut(&mut self, tool: Tool) -> &mut ToolMemory {
        self.tool_memory.entry(tool).or_default()
    }
}
