use serde::{Deserialize, Serialize};

mod shortcuts;
pub use shortcuts::{Shortcut, ShortcutError, Shortcuts};

pub const DEFAULT_SIDEBAR_WIDTH: u16 = 248;
pub const SIDEBAR_WIDTH: std::ops::RangeInclusive<u16> = 200..=400;
pub const DATABASE_SIDEBAR_WIDTH: std::ops::RangeInclusive<u16> = 160..=u16::MAX;
pub const API_SIDEBAR_WIDTH: std::ops::RangeInclusive<u16> = 200..=401;
pub const DEFAULT_ES_INDEX_DETAILS_WIDTH: u16 = 510;
pub const MIN_ES_INDEX_DETAILS_WIDTH: u16 = 300;
pub const DEFAULT_CHAT2DB_WIDTH: u16 = 327;
pub const CHAT2DB_WIDTH: std::ops::RangeInclusive<u16> = 230..=460;
pub const FONT_STOPS: [u16; 5] = [95, 100, 115, 130, 145];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en-US")]
    English,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorPalette {
    Ion,
    Wisteria,
    InkGold,
    WarmSand,
}

impl ColorPalette {
    pub fn dark(self) -> bool {
        matches!(self, Self::Ion | Self::InkGold)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeneralPreferences {
    pub palette: Option<ColorPalette>,
    pub language: Language,
    pub sidebar_width: u16,
    pub font_scale: u16,
}

impl Default for GeneralPreferences {
    fn default() -> Self {
        Self {
            palette: None,
            language: Language::Chinese,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            font_scale: 100,
        }
    }
}

impl GeneralPreferences {
    pub fn clamp_sizes(&mut self) {
        self.sidebar_width = self
            .sidebar_width
            .clamp(*SIDEBAR_WIDTH.start(), *SIDEBAR_WIDTH.end());
        self.font_scale = self.font_scale.clamp(FONT_STOPS[0], FONT_STOPS[4]);
    }
}
