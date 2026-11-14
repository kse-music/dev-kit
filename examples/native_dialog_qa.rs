//! Manual Windows acceptance with the production Workbench and an isolated store.
extern crate gpui_kit as gpui;
#[cfg(not(test))]
#[path = "../src/image_http.rs"]
mod image_http;
#[cfg(not(test))]
#[allow(dead_code)]
#[path = "../src/ui.rs"]
mod ui;
#[cfg(not(test))]
use devkit::workspace::Store;
#[cfg(not(test))]
use gpui_kit::*;

#[cfg(not(test))]
fn main() -> anyhow::Result<()> {
    env_logger::init();
    let directory = tempfile::Builder::new()
        .prefix("devkit-native-dialog-qa-")
        .tempdir()?;
    let store = Store::at(directory.path().join("workspace.json"));
    application()
        .with_assets(assets::AllAssets)
        .with_http_client(image_http::client())
        .run(move |cx| {
            init(cx);
            cx.set_app_identity("local.devkit.NativeDialogQA", "DevKit 原生验收");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            for context in ["DevKit", "DevKit > Input"] {
                cx.bind_keys([
                    KeyBinding::new("ctrl-k", ui::OpenCommand, Some(context)),
                    KeyBinding::new("ctrl-enter", ui::RunTool, Some(context)),
                    KeyBinding::new("escape", ui::CloseOverlay, Some(context)),
                    KeyBinding::new("ctrl-shift-l", ui::SwitchTheme, Some(context)),
                ]);
            }
            let bounds = Bounds::centered(None, size(px(1440.), px(940.)), cx);
            open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1050.), px(700.))),
                    ..gpui_kit::component::TitleBar::window_options()
                },
                cx,
                |window, cx| {
                    window.set_window_title("DevKit 原生验收 · 独立临时工作空间");
                    cx.new(|cx| ui::Workbench::with_store(store, window, cx).unwrap())
                },
            )
            .expect("无法创建原生验收窗口");
            cx.activate(true);
        });
    Ok(())
}

#[cfg(test)]
fn main() {}
