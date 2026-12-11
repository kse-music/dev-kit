use gpui_kit::{Keystroke, OperatingSystem};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shortcut {
    Run,
    Theme,
    Close,
    SaveQuery,
    Rename,
    Refresh,
    Delete,
    NextCell,
    PreviousCell,
}

impl Shortcut {
    pub const ALL: [Self; 9] = [
        Self::Run,
        Self::Theme,
        Self::Close,
        Self::SaveQuery,
        Self::Rename,
        Self::Refresh,
        Self::Delete,
        Self::NextCell,
        Self::PreviousCell,
    ];

    pub fn default_key(self) -> &'static str {
        match self {
            Self::Run => "ctrl-enter",
            Self::Theme => "ctrl-shift-l",
            Self::Close => "escape",
            Self::SaveQuery => "ctrl-s",
            Self::Rename => "f2",
            Self::Refresh => "f5",
            Self::Delete => "delete",
            Self::NextCell => "tab",
            Self::PreviousCell => "shift-tab",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Run => "运行当前工具、数据库命令或 API 请求",
            Self::Theme => "切换到当前深浅色的另一种固定主题",
            Self::Close => "关闭弹层或取消当前编辑",
            Self::SaveQuery => "保存当前数据库查询或设计",
            Self::Rename => "重命名选中的表、查询或连接分组",
            Self::Refresh => "刷新当前数据库目录或数据列表",
            Self::Delete => "删除选中的表、查询、连接或连接分组",
            Self::NextCell => "暂存当前单元格并编辑下一格",
            Self::PreviousCell => "暂存当前单元格并编辑上一格",
        }
    }

    fn accepts(self, stroke: &Keystroke) -> bool {
        let key = stroke.key.as_str();
        let m = stroke.modifiers;
        if key.is_empty()
            || key.chars().any(char::is_whitespace)
            || stroke.is_modifier_key()
            || m.function
        {
            return false;
        }
        if stroke.unparse(OperatingSystem::Unknown) == self.default_key() {
            return true;
        }
        if key == "tab" && matches!(self, Self::NextCell | Self::PreviousCell) {
            return true;
        }
        if key
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n))
        {
            return true;
        }
        let editing = (m.control || m.platform)
            && !m.alt
            && matches!(key, "a" | "c" | "v" | "x" | "y" | "z")
            && (!m.shift || matches!(key, "v" | "z"));
        (m.control || m.alt || m.platform) && !editing
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ShortcutError {
    Invalid,
    Conflict(Shortcut),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "StoredShortcuts")]
pub struct Shortcuts(BTreeMap<Shortcut, String>);

#[derive(Deserialize)]
struct StoredShortcuts {
    // Older workspaces may still contain a binding for the removed tool search.
    #[serde(rename = "search")]
    _retired_search: Option<serde::de::IgnoredAny>,
    #[serde(flatten)]
    bindings: BTreeMap<Shortcut, String>,
}

impl TryFrom<StoredShortcuts> for Shortcuts {
    type Error = &'static str;

    fn try_from(stored: StoredShortcuts) -> Result<Self, Self::Error> {
        stored.bindings.try_into()
    }
}

impl Shortcuts {
    pub fn key(&self, action: Shortcut) -> &str {
        self.0
            .get(&action)
            .map(String::as_str)
            .unwrap_or(action.default_key())
    }

    pub fn set(&mut self, action: Shortcut, stroke: &Keystroke) -> Result<(), ShortcutError> {
        if !action.accepts(stroke) {
            return Err(ShortcutError::Invalid);
        }
        // Use the same modifier spelling in storage on every OS.
        let key = stroke.unparse(OperatingSystem::Unknown);
        if !Keystroke::parse_with_os(&key, OperatingSystem::Unknown)
            .is_ok_and(|parsed| parsed.key == stroke.key && parsed.modifiers == stroke.modifiers)
        {
            return Err(ShortcutError::Invalid);
        }
        if let Some(other) = Shortcut::ALL
            .into_iter()
            .find(|&other| other != action && self.key(other) == key)
        {
            return Err(ShortcutError::Conflict(other));
        }
        if key == action.default_key() {
            self.0.remove(&action);
        } else {
            self.0.insert(action, key);
        }
        Ok(())
    }
}

impl TryFrom<BTreeMap<Shortcut, String>> for Shortcuts {
    type Error = &'static str;

    fn try_from(values: BTreeMap<Shortcut, String>) -> Result<Self, Self::Error> {
        let mut shortcuts = Self(values);
        // Check the complete map so two actions can exchange their default keys.
        for action in Shortcut::ALL {
            let key = shortcuts.key(action);
            let stroke = Keystroke::parse_with_os(key, OperatingSystem::Unknown)
                .map_err(|_| "快捷键格式无效")?;
            if stroke.unparse(OperatingSystem::Unknown) != key {
                return Err("快捷键格式无效");
            }
            shortcuts
                .set(action, &stroke)
                .map_err(|_| "快捷键无效或冲突")?;
        }
        Ok(shortcuts)
    }
}
