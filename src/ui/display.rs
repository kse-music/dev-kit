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

pub(super) fn devkit_logo(size: Pixels) -> Img {
    static LOGO: std::sync::LazyLock<Arc<Image>> = std::sync::LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Ico,
            include_bytes!("../../assets/devkit.ico").to_vec(),
        ))
    });
    img(LOGO.clone()).size(size).flex_none()
}

pub(super) fn action_icon(icon: assets::IconName, enabled: bool) -> Icon {
    let color = action_icon_color(icon, is_dark());
    Icon::new(icon).text_color(if enabled { color } else { color.opacity(0.45) })
}

pub(super) fn action_icon_color(icon: assets::IconName, dark_surface: bool) -> Hsla {
    use assets::IconName as I;

    let (light, dark) = match icon {
        I::Check
        | I::CircleArrowLeft
        | I::CirclePlus
        | I::FilePlus
        | I::FolderPlus
        | I::Play
        | I::Plus => (0x21834e, 0x5ccd91),
        I::CircleAlert | I::CircleMinus | I::Eraser | I::Minus | I::Square | I::Trash | I::X => {
            (0xc24148, 0xf48387)
        }
        I::FolderPen | I::KeyRound | I::Server | I::Shuffle | I::SquarePen | I::Undo2 => {
            (0x9c5b15, 0xf1af62)
        }
        I::Binary
        | I::Braces
        | I::Copy
        | I::Download
        | I::FileCode
        | I::List
        | I::PanelRightOpen
        | I::SquareFunction => (0x6f4ab5, 0xbca2f6),
        I::Link2 | I::RefreshCw | I::RotateCcw | I::Search | I::Upload => (0x087b82, 0x5cc9ce),
        _ => (0x2769b5, 0x83b8f5),
    };
    rgb(if dark_surface { dark } else { light }).into()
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
