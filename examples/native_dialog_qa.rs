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
#[path = "../tests/support/nosql_crud_server.rs"]
mod nosql_crud_server;
#[cfg(not(test))]
#[allow(dead_code)]
#[path = "../tests/support/nosql_server.rs"]
mod nosql_server;
#[cfg(not(test))]
#[allow(dead_code)]
#[path = "../src/ui/mod.rs"]
mod ui;
#[cfg(not(test))]
use devkit::workspace::Store;
#[cfg(not(test))]
use gpui_kit::*;

#[cfg(not(test))]
fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_default_env()
        .format_file(true)
        .format_line_number(true)
        .init();
    let directory = tempfile::Builder::new()
        .prefix("devkit-native-dialog-qa-")
        .tempdir()?;
    let store = Store::at(directory.path().join("workspace.json"));
    let compact = std::env::args().any(|arg| arg == "--compact");
    let real_nosql = std::env::args().any(|arg| arg == "--real-nosql");
    let real_sql = std::env::args().any(|arg| arg == "--real-sql");
    let nosql_fixture = std::env::args().any(|arg| arg == "--nosql").then(|| {
        (
            nosql_crud_server::MongoFixture::new(),
            nosql_crud_server::RedisFixture::new(),
            nosql_crud_server::EsFixture::new(),
        )
    });
    anyhow::ensure!(
        !real_nosql || nosql_fixture.is_none(),
        "不能同时使用 --nosql 和 --real-nosql"
    );
    anyhow::ensure!(
        !real_sql || (!real_nosql && nosql_fixture.is_none()),
        "--real-sql 不能与 NoSQL 验收模式同时使用"
    );
    let nosql_configs = if real_nosql {
        use devkit::database::{ConnectionConfig, ElasticsearchConfig, MongoConfig, RedisConfig};
        let get = |prefix: &str, field: &str| -> anyhow::Result<String> {
            std::env::var(format!("DEVKIT_TEST_{prefix}_{field}"))
                .map_err(|_| anyhow::anyhow!("缺少 DEVKIT_TEST_{prefix}_{field}"))
        };
        Some([
            ConnectionConfig::Mongodb(MongoConfig {
                host: get("MONGODB", "HOST")?,
                port: get("MONGODB", "PORT")?.parse()?,
                user: get("MONGODB", "USER").unwrap_or_default(),
                database: get("MONGODB", "DATABASE")?,
                auth_database: get("MONGODB", "AUTH_DATABASE")?,
                tls: get("MONGODB", "TLS")?.parse()?,
            }),
            ConnectionConfig::Redis(RedisConfig {
                topology: Default::default(),
                host: get("REDIS", "HOST")?,
                port: get("REDIS", "PORT")?.parse()?,
                user: get("REDIS", "USER").unwrap_or_default(),
                database: get("REDIS", "DATABASE")?.parse()?,
                tls: get("REDIS", "TLS")?.parse()?,
            }),
            ConnectionConfig::Elasticsearch(ElasticsearchConfig {
                host: get("ES", "HOST")?,
                port: get("ES", "PORT")?.parse()?,
                user: get("ES", "USER").unwrap_or_default(),
                tls: get("ES", "TLS")?.parse()?,
            }),
        ])
    } else {
        nosql_fixture
            .as_ref()
            .map(|(mongo, redis, es)| [mongo.config(), redis.config(), es.config()])
    };
    if let Some(configs) = nosql_configs {
        let mut workspace = devkit::workspace::Workspace::default();
        for config in configs {
            workspace
                .database
                .connections
                .push(devkit::database::ConnectionProfile {
                    id: format!("qa-{}", config.kind().name()),
                    name: format!(
                        "{} {}验收",
                        config.kind().name(),
                        if real_nosql { "真实实例" } else { "界面" }
                    ),
                    config,
                    command: String::new(),
                    group: None,
                });
        }
        workspace.database.active_connection = Some(workspace.database.connections[0].id.clone());
        store.save(&workspace)?;
    }
    if real_sql {
        use devkit::database::{ConnectionConfig, ConnectionProfile, ServerConfig};
        let mut workspace = devkit::workspace::Workspace::default();
        for (prefix, postgres) in [("MYSQL", false), ("POSTGRES", true)] {
            let get = |field: &str| -> anyhow::Result<String> {
                std::env::var(format!("DEVKIT_TEST_{prefix}_{field}"))
                    .map_err(|_| anyhow::anyhow!("缺少 DEVKIT_TEST_{prefix}_{field}"))
            };
            let server = ServerConfig {
                host: get("HOST")?,
                port: get("PORT")?.parse()?,
                user: get("USER")?,
                database: get("DATABASE")?,
                tls: false,
            };
            let config = if postgres {
                ConnectionConfig::Postgres(server)
            } else {
                ConnectionConfig::Mysql(server)
            };
            let profile = ConnectionProfile {
                id: format!("qa-{prefix}"),
                name: format!("{} 真实实例验收", config.kind().name()),
                config,
                command: String::new(),
                group: None,
            };
            let password =
                std::env::var(format!("DEVKIT_TEST_{prefix}_PASSWORD")).unwrap_or_default();
            if let Some(protected) = devkit::database::ProtectedPassword::seal(&profile, &password)?
            {
                workspace
                    .database
                    .protected_passwords
                    .insert(profile.id.clone(), protected);
            }
            workspace.database.connections.push(profile);
        }
        workspace.database.active_connection = Some(workspace.database.connections[0].id.clone());
        store.save(&workspace)?;
    }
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
            variables: vec![
                api::Field::new("base", server.url("")),
                api::Field::new("id", "42"),
            ],
        });
        workspace.api.active_environment = Some("local".into());
        let project = api::Container {
            name: "本地项目".into(),
            kind: api::ContainerKind::Project,
            ..api::Container::default()
        };
        let project_id = project.id.clone();
        workspace.api.containers.push(project);
        let service = api::Container {
            name: "数据接口".into(),
            kind: api::ContainerKind::Service,
            parent: Some(project_id),
            ..api::Container::default()
        };
        let parent = service.id.clone();
        workspace.api.containers.push(service);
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
            url: "${\"base\"}/items/${id}".into(),
            assertions: vec![Assertion {
                target: Target::JsonPath,
                selector: "$.verified".into(),
                expected: "true".into(),
                ..Assertion::default()
            }],
            ..api::Request::default()
        };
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
                parent: Some(workspace.api.containers[0].id.clone()),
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
            ui::bind_keys(cx);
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
                    let loaded = store.load();
                    cx.new(|cx| ui::Workbench::with_store(store, loaded, window, cx).unwrap())
                },
            )
            .expect("无法创建原生验收窗口");
            cx.activate(true);
        });
    Ok(())
}

#[cfg(test)]
fn main() {}
