use crate::{
    catalog::Tool,
    preferences::{DEFAULT_ES_INDEX_DETAILS_WIDTH, DEFAULT_SIDEBAR_WIDTH},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod api_requests;
mod store;
pub use store::{
    HistoryChange, HistoryCursor, HistoryPage, HistoryRange, HistoryReader, HistoryWriter,
    Recovery, SaveConflict, Store,
};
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
    pub input: String,
    pub secondary: String,
    pub options: BTreeMap<String, String>,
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolMemory {
    pub last_draft: Option<Draft>,
    pub editor_sizes: Option<[f32; 2]>,
    pub diff_sizes: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub tool_memory: BTreeMap<Tool, ToolMemory>,
    pub module: Module,
    pub dark: bool,
    pub follow_system_theme: bool,
    pub general: crate::preferences::GeneralPreferences,
    pub database_sidebar_width: u16,
    pub api_sidebar_width: u16,
    pub es_index_details_width: u16,
    pub chat2db_width: u16,
    pub chat2db_model_id: Option<String>,
    pub shortcuts: crate::preferences::Shortcuts,
    pub models: crate::models::ModelCatalog,
    pub window_size: Option<WindowSize>,
    pub database: crate::database::SavedDatabase,
    pub api: crate::api::SavedApi,
}
impl Default for Workspace {
    fn default() -> Self {
        Self {
            tool_memory: BTreeMap::new(),
            module: Module::Home,
            dark: true,
            follow_system_theme: true,
            general: Default::default(),
            database_sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            api_sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            es_index_details_width: DEFAULT_ES_INDEX_DETAILS_WIDTH,
            chat2db_width: crate::preferences::DEFAULT_CHAT2DB_WIDTH,
            chat2db_model_id: None,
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

    pub fn tool_draft(&self, tool: Tool) -> Option<&Draft> {
        self.tool_memory(tool)?.last_draft.as_ref()
    }

    pub fn remember_tool_draft(&mut self, mut draft: Draft) {
        draft.id.clear();
        let memory = self.tool_memory_mut(draft.tool);
        memory.last_draft = Some(draft);
    }
}
