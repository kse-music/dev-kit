use anyhow::{Context, Result, ensure};
use devkit::database::{
    Cell, ConnectionConfig, DriverKind, ServerConfig, Session,
    catalog::{BrowseReply, BrowseRequest, Browser, PgObjectKind, TableRef},
};
use futures::executor::block_on;
use std::env;

fn login_and_browse(kind: DriverKind, prefix: &str, sql: &str) -> Result<()> {
    let setting = |name| {
        env::var(format!("DEVKIT_TEST_{prefix}_{name}"))
            .with_context(|| format!("缺少 {prefix} 测试配置 {name}"))
    };
    let server = ServerConfig {
        host: setting("HOST")?,
        port: setting("PORT")?.parse()?,
        user: setting("USER")?,
        database: setting("DATABASE")?,
        tls: env::var(format!("DEVKIT_TEST_{prefix}_TLS"))
            .ok()
            .map(|value| value.parse())
            .transpose()?
            .unwrap_or(false),
    };
    let database = server.database.clone();
    let config = match kind {
        DriverKind::SqlServer => ConnectionConfig::SqlServer {
            server,
            show_system_objects: false,
            trust_server_certificate: env::var("DEVKIT_TEST_SQLSERVER_TRUST_SERVER_CERTIFICATE")
                .ok()
                .map(|value| value.parse())
                .transpose()?
                .unwrap_or(false),
        },
        DriverKind::Oracle => ConnectionConfig::Oracle {
            server,
            show_system_objects: false,
        },
        _ => unreachable!(),
    };
    let password = setting("PASSWORD")?;
    let (session, ready) = Session::connect(config.clone(), password.clone())?;
    block_on(ready)??;
    for (suffix, expected) in [("", 1), (" WHERE 1=0", 0)] {
        let query = block_on(session.execute(format!("{sql}{suffix}"))?)?;
        ensure!(query.error.is_none(), "查询失败：{:?}", query.error);
        let result = query.results.first().context("缺少结果集")?;
        assert_eq!(result.columns, ["LABEL", "MISSING", "BYTES"]);
        assert_eq!(result.row_count, expected);
        if expected == 1 {
            assert_eq!(
                result.rows[0],
                [
                    Cell::Text("中文".into()),
                    Cell::Null,
                    Cell::Binary(vec![0, 255])
                ]
            );
        }
    }
    let browser = Browser::new(config, password)?;
    let BrowseReply::Names(names) = block_on(browser.load(BrowseRequest::Databases)?)?? else {
        anyhow::bail!("目录未返回数据库或服务");
    };
    assert!(names.contains(&database));
    let BrowseReply::Names(names) = block_on(browser.load(BrowseRequest::Schemas {
        database: database.clone(),
    })?)??
    else {
        anyhow::bail!("目录未返回模式");
    };
    assert!(!names.is_empty());
    if kind == DriverKind::Oracle {
        let BrowseReply::Namespaces(schemas) =
            block_on(browser.load(BrowseRequest::Namespaces {
                database: Some(database.clone()),
            })?)??
        else {
            anyhow::bail!("目录未返回模式属性")
        };
        assert!(schemas.iter().any(|s| s.name == "SYS" && s.system));
        assert_eq!(
            schemas.iter().map(|s| &s.name).collect::<Vec<_>>(),
            names.iter().collect::<Vec<_>>()
        );
        let dual = TableRef {
            database: database.clone(),
            schema: Some("SYS".into()),
            name: "DUAL".into(),
        };
        let BrowseReply::Data {
            result, editing, ..
        } = block_on(browser.load(BrowseRequest::Data {
            table: dual.clone(),
            page: 0,
        })?)??
        else {
            anyhow::bail!("DUAL 未返回数据")
        };
        assert_eq!(result.columns, ["DUMMY"]);
        assert_eq!(result.rows.len(), 1);
        assert!(editing.read_only_reason.is_some());
        let BrowseReply::Design(design) =
            block_on(browser.load(BrowseRequest::Design { table: dual })?)??
        else {
            anyhow::bail!("DUAL 未返回设计")
        };
        assert!(
            design
                .snapshot
                .definition
                .fields
                .iter()
                .any(|f| f.name == "DUMMY")
        );
        let view = TableRef {
            database: database.clone(),
            schema: Some("SYS".into()),
            name: "USER_TABLES".into(),
        };
        let BrowseReply::Definition(ddl) =
            block_on(browser.load(BrowseRequest::PgViewDefinition {
                table: view,
                materialized: false,
            })?)??
        else {
            anyhow::bail!("未返回视图定义")
        };
        assert!(ddl.contains("VIEW") && ddl.contains("USER_TABLES"));
        let script = block_on(session.execute(
            "SELECT q'[中文;一]' FROM DUAL;\nBEGIN NULL; END;\n/\nSELECT 2 FROM DUAL;".into(),
        )?)?;
        ensure!(
            script.error.is_none(),
            "Oracle 脚本执行失败 {:?}",
            script.error
        );
        assert_eq!(script.results.len(), 3);
        assert_eq!(script.results[0].rows[0][0].text(), "中文;一");
        assert_eq!(script.results[2].rows[0][0].text(), "2");
    }
    if kind == DriverKind::SqlServer {
        let schema = "dbo".to_owned();
        assert!(names.contains(&schema));
        for request in [
            BrowseRequest::Tables {
                database: database.clone(),
                schema: Some(schema.clone()),
            },
            BrowseRequest::PgObjects {
                database: database.clone(),
                schema,
                kind: PgObjectKind::View,
            },
        ] {
            ensure!(
                matches!(block_on(browser.load(request)?)??, BrowseReply::Tables(_)),
                "目录未返回对象"
            );
        }
        let query =
            block_on(session.execute("SELECT 1 AS FIRST_VALUE; SELECT 2 AS SECOND_VALUE".into())?)?;
        assert!(query.error.is_none());
        assert_eq!(query.results.len(), 2);
        assert_eq!(query.results[1].rows[0], [Cell::Text("2".into())]);
        let table = TableRef {
            database: database.clone(),
            schema: Some("INFORMATION_SCHEMA".into()),
            name: "SCHEMATA".into(),
        };
        let BrowseReply::Data {
            result, editing, ..
        } = block_on(browser.load(BrowseRequest::Data { table, page: 0 })?)??
        else {
            anyhow::bail!("系统视图未返回数据")
        };
        assert!(result.columns.iter().any(|c| c == "SCHEMA_NAME"));
        assert!(result.row_count > 0 && editing.read_only_reason.is_some());
        ensure!(
            matches!(
                block_on(browser.load(BrowseRequest::ChatSchema { database })?)??,
                BrowseReply::ChatSchema(_)
            ),
            "Chat2DB 未返回元数据"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a disposable SQL Server database"]
fn sql_server_login_and_browse() -> Result<()> {
    login_and_browse(
        DriverKind::SqlServer,
        "SQLSERVER",
        "SELECT N'中文' AS LABEL, CAST(NULL AS int) AS MISSING, 0x00ff AS BYTES",
    )
}

#[test]
#[ignore = "requires a disposable Oracle service and Oracle Client"]
fn oracle_login_and_browse() -> Result<()> {
    login_and_browse(
        DriverKind::Oracle,
        "ORACLE",
        "SELECT '中文' AS LABEL, CAST(NULL AS NUMBER) AS MISSING, HEXTORAW('00FF') AS BYTES FROM DUAL",
    )
}

#[test]
fn refused_endpoints_do_not_create_ready_sessions() -> Result<()> {
    for kind in [DriverKind::SqlServer, DriverKind::Oracle] {
        // A closed ephemeral port only ever targets this machine.
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?
            .local_addr()?
            .port();
        let server = ServerConfig {
            host: "127.0.0.1".into(),
            port,
            user: "fixture".into(),
            database: "TESTDB".into(),
            tls: false,
        };
        let config = if kind == DriverKind::Oracle {
            ConnectionConfig::Oracle {
                server,
                show_system_objects: false,
            }
        } else {
            ConnectionConfig::SqlServer {
                server,
                show_system_objects: false,
                trust_server_certificate: false,
            }
        };
        let serialized = serde_json::to_string(&config)?;
        assert_eq!(
            serde_json::from_str::<ConnectionConfig>(&serialized)?,
            config
        );
        let (_session, ready) = Session::connect(config, String::new())?;
        assert!(
            block_on(ready)?.is_err(),
            "{kind:?} accepted a closed endpoint"
        );
    }
    Ok(())
}
