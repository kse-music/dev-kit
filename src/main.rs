extern crate gpui_kit as gpui;
mod image_http;
mod ui;
use gpui_kit::*;

fn main() {
    env_logger::init();
    application()
        .with_assets(assets::AllAssets)
        .with_http_client(image_http::client())
        .run(|cx| {
            init(cx);
            cx.set_app_identity("local.devkit.Desktop", "DevKit");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            // Override the input's own submit/newline bindings at its context depth.
            for context in ["DevKit", "DevKit > Input"] {
                cx.bind_keys([
                    KeyBinding::new("ctrl-k", ui::OpenCommand, Some(context)),
                    KeyBinding::new("ctrl-enter", ui::RunTool, Some(context)),
                    KeyBinding::new("escape", ui::CloseOverlay, Some(context)),
                    KeyBinding::new("ctrl-shift-a", ui::OpenHidden, Some(context)),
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
                    window.set_window_title("DevKit");
                    cx.new(|cx| ui::Workbench::new(window, cx).expect("初始化工作空间失败"))
                },
            )
            .expect("无法创建 DevKit 窗口");
            cx.activate(true);
        });
}
