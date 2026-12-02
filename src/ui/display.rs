use super::*;
use devkit::preferences::{ColorPalette, GeneralPreferences, Language};
use std::cell::Cell;

thread_local! {
    static DISPLAY: Cell<GeneralPreferences> = const { Cell::new(GeneralPreferences {
        palette: None, language: Language::Chinese, sidebar_width: 248, font_scale: 100,
    }) };
    static DARK: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn activate(display: GeneralPreferences) {
    DISPLAY.set(display);
}

pub(super) fn set_dark(dark: bool) {
    DARK.set(dark);
}

pub(super) fn is_dark() -> bool {
    DARK.get()
}

pub(super) fn tr<'a>(original: &'a str) -> &'a str {
    if DISPLAY.get().language == Language::English {
        english().get(original).copied().unwrap_or(original)
    } else {
        original
    }
}

pub(super) fn bilingual<'a>(chinese: &'a str, english: &'a str) -> &'a str {
    match DISPLAY.get().language {
        Language::Chinese => chinese,
        Language::English => english,
    }
}

pub(super) fn ui_px(size: f32) -> Pixels {
    px(size * f32::from(DISPLAY.get().font_scale) / 100.)
}

pub(super) fn tool_matches(tool: Tool, query: &str) -> bool {
    tool.matches(query) || tr(tool.name()).to_ascii_lowercase().contains(query)
}

fn english() -> &'static std::collections::HashMap<&'static str, &'static str> {
    static WORDS: std::sync::LazyLock<std::collections::HashMap<&str, &str>> =
        std::sync::LazyLock::new(|| {
            include_str!("../../assets/ui-en.tsv")
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .collect()
        });
    &WORDS
}

pub(super) fn custom_palette(dark: bool) -> Option<Palette> {
    let theme = DISPLAY
        .get()
        .palette
        .filter(|palette| palette.dark() == dark)?;
    let values = match theme {
        ColorPalette::Ion => [
            0x101826, 0x172233, 0x202f43, 0x324961, 0xe6f2ff, 0xa4bad3, 0x62d4eb, 0x234154,
        ],
        ColorPalette::Wisteria => [
            0xf0edf7, 0xfbf9ff, 0xece5f6, 0xd8cce6, 0x392b49, 0x6e5d7d, 0x704a9c, 0xe7dcf5,
        ],
        ColorPalette::InkGold => [
            0x181612, 0x242019, 0x312a1e, 0x4e412b, 0xf8edda, 0xbeb094, 0xe8b35d, 0x47381f,
        ],
        ColorPalette::WarmSand => [
            0xeee8dc, 0xfaf6eb, 0xede4d3, 0xd9cbb5, 0x3f3326, 0x71604e, 0x38634f, 0xdde8d6,
        ],
    };
    let [background, panel, soft, border, text, muted, accent, tint] =
        values.map(|color| rgb(color).into());
    Some(Palette {
        background,
        panel,
        soft,
        border,
        text,
        muted,
        accent,
        tint,
    })
}
