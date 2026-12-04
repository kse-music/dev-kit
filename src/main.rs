#![cfg_attr(
    all(target_os = "windows", not(debug_assertions), not(test)),
    windows_subsystem = "windows"
)]

extern crate gpui_kit as gpui;
mod ui;
use devkit::workspace::Store;
use gpui_kit::*;

fn main() {
    env_logger::init();
    application()
        .with_assets(assets::AllAssets)
        .with_http_client(ui::image_http::client())
        .run(|cx| {
            ui::runtime_status::start_application_clock(cx);
            init(cx);
            cx.set_app_identity("local.devkit.Desktop", "DevKit");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let store = Store::standard().expect("无法定位工作空间");
            ui::Workbench::open(store, cx).expect("无法创建 DevKit 窗口");
            cx.activate(true);
        });
}
