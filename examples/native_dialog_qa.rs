//! Manual Windows acceptance with the production Workbench and an isolated store.
extern crate gpui_kit as gpui;
#[cfg(not(test))]
#[allow(dead_code)]
#[path = "../tests/support/api_server.rs"]
mod api_server;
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
    let compact = std::env::args().any(|arg| arg == "--compact");
    let api_fixture = std::env::args()
        .any(|arg| arg == "--api")
        .then(api_server::Server::new);
    if let Some(server) = &api_fixture {
        use devkit::api::{
            self,
            assertions::{Assertion, Target},
        };
        let mut workspace = devkit::workspace::Workspace::default();
        workspace.module = devkit::workspace::Module::Http;
        workspace.api.environments.push(api::Environment {
            id: "local".into(),
            name: "本地合成服务".into(),
            variables: vec![api::Field::new("base", server.url(""))],
        });
        workspace.api.active_environment = Some("local".into());
        let scenario = api::Container {
            name: "本地场景".into(),
            kind: api::ContainerKind::Scenario,
            ..api::Container::default()
        };
        let parent = scenario.id.clone();
        workspace.api.containers.push(scenario);
        let create = api::Request {
            name: "创建".into(),
            parent: Some(parent.clone()),
            method: "POST".into(),
            url: "${\"base\"}/create".into(),
            body: api::Body {
                kind: api::BodyKind::Json,
                text: r#"{"name":"demo"}"#.into(),
                ..api::Body::default()
            },
            assertions: vec![Assertion {
                expected: "201".into(),
                ..Assertion::default()
            }],
            ..api::Request::default()
        };
        let verify = api::Request {
            name: "验证".into(),
            parent: Some(parent),
            url: "${\"base\"}/items/${\"本地场景\".\"创建\".\"response\".\"body\".\"id\"}".into(),
            assertions: vec![Assertion {
                target: Target::JsonPath,
                selector: "$.verified".into(),
                expected: "true".into(),
                ..Assertion::default()
            }],
            ..api::Request::default()
        };
        workspace.api.containers[0].order = vec![create.id.clone(), verify.id.clone()];
        workspace.api.active_request = Some(create.id.clone());
        workspace.api.open_tabs.push(create.id.clone());
        workspace.api.requests = vec![create, verify];
        for (name, path) in [
            ("请求回显", "/echo"),
            ("HTML / 表单预览", "/html"),
            ("XML 断言", "/xml"),
            ("二进制下载", "/binary"),
            ("重定向", "/redirect"),
            ("Cookie 会话", "/cookie"),
            ("取消 / 超时", "/stall"),
        ] {
            workspace.api.requests.push(api::Request {
                name: name.into(),
                url: format!("${{\"base\"}}{path}"),
                ..api::Request::default()
            });
        }
        store.save(&workspace)?;
    }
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
            let dimensions = if compact {
                size(px(1050.), px(700.))
            } else {
                size(px(1440.), px(940.))
            };
            let bounds = Bounds::centered(None, dimensions, cx);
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
