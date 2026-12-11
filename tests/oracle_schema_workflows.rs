use anyhow::{Context, Result, ensure};
use devkit::database::{
    Cell, ConnectionConfig, DriverKind, ServerConfig, Session,
    catalog::{
        BrowseReply as Reply, BrowseRequest as Req, Browser, PgObjectKind, RoutineAction,
        TableChange, TableRef,
        design::{DesignEdit, FieldDesign, TableDefinition},
        edit::{CommitOutcome, EditValue, RowChange},
        transaction::TableTransaction,
        transfer::{Format, Transfer},
        view_editor::SqlView,
    },
};
use futures::executor::block_on;
use std::env;

#[test]
#[ignore = "requires an explicitly designated disposable Oracle test schema"]
fn oracle_schema_workflows() -> Result<()> {
    let setting = |k| {
        env::var(format!("DEVKIT_TEST_ORACLE_{k}"))
            .with_context(|| format!("缺少 Oracle 测试配置 {k}"))
    };
    let owner = setting("WRITE_SCHEMA")?;
    ensure!(
        owner == setting("USER")?
            && !["SYS", "SYSTEM"].contains(&owner.to_ascii_uppercase().as_str()),
        "写入验收须登录指定的独立测试模式"
    );
    let db = setting("DATABASE")?;
    let cfg = ConnectionConfig::Oracle {
        server: ServerConfig {
            host: setting("HOST")?,
            port: setting("PORT")?.parse()?,
            user: owner.clone(),
            database: db.clone(),
            tls: env::var("DEVKIT_TEST_ORACLE_TLS").is_ok_and(|v| v == "true"),
        },
        show_system_objects: false,
    };
    let password = setting("PASSWORD")?;
    let (session, ready) =
        Session::connect_in_schema(cfg.clone(), password.clone(), Some(owner.clone()))?;
    block_on(ready)??;
    let browser = Browser::new(cfg.clone(), password.clone())?;
    let load = |r| -> Result<Reply> { block_on(browser.load(r)?)? };
    let execute = |sql: String| -> Result<_> {
        let result = block_on(session.execute(sql)?)?;
        ensure!(result.error.is_none(), "Oracle 执行失败 {:?}", result.error);
        Ok(result)
    };
    let prefix = format!(
        "DK{}",
        &uuid::Uuid::new_v4().simple().to_string().to_uppercase()[..14]
    );
    let obj = |suffix: &str| TableRef {
        database: db.clone(),
        schema: Some(owner.clone()),
        name: format!("{prefix}{suffix}"),
    };
    let table = obj("T");
    let name = table.qualified_name(DriverKind::Oracle)?;
    let change = |t: &TableRef, change| {
        load(Req::ChangeTable {
            table: t.clone(),
            change,
        })
    };
    let count = |t: &TableRef| -> Result<String> {
        Ok(execute(format!(
            "SELECT COUNT(*) FROM {}",
            t.qualified_name(DriverKind::Oracle)?
        ))?
        .results[0]
            .rows[0][0]
            .text())
    };
    ensure!(
        execute(format!(
            "SELECT COUNT(*) FROM USER_OBJECTS WHERE SUBSTR(OBJECT_NAME,1,{})='{prefix}'",
            prefix.len()
        ))?
        .results[0]
            .rows[0][0]
            .text()
            == "0",
        "测试对象重名"
    );
    let result = (|| -> Result<()> {
        let id = FieldDesign {
            name: "ID".into(),
            data_type: "number".into(),
            length: String::new(),
            key: Some(1),
            not_null: true,
            ..Default::default()
        };
        let value = FieldDesign {
            name: "VAL".into(),
            data_type: "varchar2".into(),
            length: "40".into(),
            comment: "field 'note'".into(),
            ..Default::default()
        };
        change(
            &table,
            TableChange::Design(Box::new(DesignEdit {
                before: None,
                after: TableDefinition {
                    fields: vec![id, value],
                    comment: "table note".into(),
                    ..Default::default()
                },
            })),
        )?;
        let Reply::Design(d) = load(Req::Design {
            table: table.clone(),
        })?
        else {
            anyhow::bail!("未返回表设计")
        };
        ensure!(
            d.snapshot.definition.fields[0].key == Some(1)
                && d.snapshot.definition.fields[1].comment == "field 'note'"
        );
        let mut after = d.snapshot.definition.clone();
        after.fields[1].comment = "updated note".into();
        change(
            &table,
            TableChange::Design(Box::new(DesignEdit {
                before: Some(d.snapshot),
                after,
            })),
        )?;
        let columns = vec!["ID".to_owned(), "VAL".to_owned()];
        let values = |id: &str, val: &str| {
            vec![id, val]
                .into_iter()
                .map(|s| EditValue::Value(Cell::Text(s.into())))
                .collect()
        };
        let (tx, ready) = TableTransaction::start(cfg.clone(), password.clone(), table.clone())?;
        block_on(ready)??;
        let outcome = block_on(tx.finish(Some((
            columns.clone(),
            vec![RowChange::Insert {
                values: values("1", "fixture"),
            }],
        )))?)?;
        ensure!(
            matches!(outcome, CommitOutcome::Committed { rows: 1 }),
            "表格提交失败 {outcome:?}"
        );
        let original = vec![Cell::Text("1".into()), Cell::Text("fixture".into())];
        let commit = |changes| {
            load(Req::Commit {
                table: table.clone(),
                columns: columns.clone(),
                changes,
            })
        };
        ensure!(matches!(
            commit(vec![RowChange::Update {
                original: original.clone(),
                values: values("1", "changed")
            }])?,
            Reply::Commit(CommitOutcome::Committed { rows: 1 })
        ));
        ensure!(matches!(
            commit(vec![RowChange::Delete { original }])?,
            Reply::Commit(CommitOutcome::Rejected { .. })
        ));
        execute(format!("DELETE FROM {name}; ROLLBACK;"))?;
        ensure!(count(&table)? == "1", "回滚后行数不符");
        let plan = block_on(session.explain(format!("SELECT * FROM {name}"))?)?;
        ensure!(
            plan.error.is_none() && plan.results.iter().any(|r| !r.rows.is_empty()),
            "执行计划失败 {:?}",
            plan.error
        );
        let fun = obj("F");
        let f = fun.qualified_name(DriverKind::Oracle)?;
        execute(format!(
            "CREATE FUNCTION {f}(X NUMBER) RETURN NUMBER AS BEGIN RETURN NVL(X,1); END;\n/"
        ))?;
        let Reply::Tables(functions) = load(Req::PgObjects {
            database: db.clone(),
            schema: owner.clone(),
            kind: PgObjectKind::Function,
        })?
        else {
            anyhow::bail!("缺少函数目录")
        };
        ensure!(functions.iter().any(|r| r.table == fun));
        let routine = |action| {
            load(Req::OracleRoutine {
                table: fun.clone(),
                action,
            })
        };
        let Reply::Definition(ddl) = routine(RoutineAction::Definition)? else {
            anyhow::bail!("缺少函数定义")
        };
        ensure!(ddl.contains(&fun.name));
        let Reply::Definition(call) = routine(RoutineAction::Call)? else {
            anyhow::bail!("缺少函数调用")
        };
        ensure!(execute(call)?.results[0].rows[0][0].text() == "1");
        execute(format!(
            "CREATE OR REPLACE FUNCTION {f}(X OUT NUMBER) RETURN NUMBER AS BEGIN X:=1; RETURN X; END;\n/"
        ))?;
        let Reply::Definition(call) = routine(RoutineAction::Call)? else {
            anyhow::bail!("缺少带 OUT 参数的调用")
        };
        execute(call)?;
        let Reply::Data { result, .. } = load(Req::PgFind {
            table: table.clone(),
            page: 0,
            view: false,
            find: devkit::database::catalog::mysql_catalog::Find {
                filters: vec![(
                    "VAL".into(),
                    devkit::database::catalog::mysql_catalog::Operator::Contains,
                    Cell::Text("hang".into()),
                )],
                order: vec![("ID".into(), true)],
                ..Default::default()
            },
        })?
        else {
            anyhow::bail!("缺少筛选结果")
        };
        ensure!(result.rows.len() == 1 && result.rows[0][1].text() == "changed");
        for (mv, suffix, kind) in [
            (false, "V", PgObjectKind::View),
            (true, "M", PgObjectKind::MaterializedView),
        ] {
            let t = obj(suffix);
            let v = SqlView {
                query: format!("SELECT * FROM {name}"),
                materialized: mv,
                options: devkit::database::catalog::view_editor::ViewOptions {
                    check: (!mv)
                        .then_some(devkit::database::catalog::view_editor::ViewCheck::Cascaded),
                    ..Default::default()
                },
            };
            let Reply::ViewPreview(result) = load(Req::PreviewSqlView {
                table: t.clone(),
                view: v.clone(),
                explain: false,
            })?
            else {
                anyhow::bail!("缺少预览")
            };
            ensure!(result.rows.len() == 1);
            load(Req::CreateSqlView {
                table: t.clone(),
                view: v,
                replace: false,
            })?;
            let Reply::Tables(rows) = load(Req::PgObjects {
                database: db.clone(),
                schema: owner.clone(),
                kind,
            })?
            else {
                anyhow::bail!("缺少视图目录")
            };
            ensure!(rows.iter().any(|r| r.table == t));
            let Reply::Definition(ddl) = load(Req::PgViewDefinition {
                table: t.clone(),
                materialized: mv,
            })?
            else {
                anyhow::bail!("缺少视图定义")
            };
            ensure!(ddl.contains(&t.name));
            let Reply::Data {
                result, editing, ..
            } = load(Req::PgRelation {
                table: t.clone(),
                page: 0,
            })?
            else {
                anyhow::bail!("视图未返回数据")
            };
            ensure!(result.rows.len() == 1 && editing.read_only_reason.is_some());
            load(Req::DropView {
                table: t,
                materialized: mv,
            })?;
        }
        routine(RoutineAction::Drop)?;
        let temp = tempfile::tempdir()?;
        for format in [Format::Csv, Format::Tsv, Format::Xlsx] {
            let path = temp.path().join(format!("data.{}", format.extension()));
            load(Req::PgTransfer {
                table: table.clone(),
                transfer: Transfer::Export {
                    path: path.clone(),
                    format,
                },
            })?;
            change(&table, TableChange::DeleteRows)?;
            ensure!(matches!(
                load(Req::PgTransfer {
                    table: table.clone(),
                    transfer: Transfer::Import { path, format }
                })?,
                Reply::PgImported(1)
            ));
            ensure!(count(&table)? == "1");
        }
        let bad = temp.path().join("duplicate.csv");
        std::fs::write(&bad, "ID,VAL\n2,ok\n1,duplicate\n")?;
        ensure!(
            load(Req::PgTransfer {
                table: table.clone(),
                transfer: Transfer::Import {
                    path: bad,
                    format: Format::Csv
                }
            })
            .is_err()
                && count(&table)? == "1"
        );
        execute(format!(
            "CREATE INDEX {} ON {name}(VAL);\nCREATE TRIGGER {} BEFORE INSERT ON {name} FOR EACH ROW BEGIN NULL; END;\n/",
            obj("IX").name,
            obj("TR").name
        ))?;
        let dump = temp.path().join("table.sql");
        load(Req::PgDump {
            table: table.clone(),
            path: dump.clone(),
            data: true,
        })?;
        let script = std::fs::read_to_string(dump)?;
        ensure!(
            script.contains("INSERT INTO")
                && script.contains("updated note")
                && script.contains(&obj("TR").name)
        );
        for (suffix, include) in [("C", true), ("E", false)] {
            let dest = obj(suffix);
            let op = if include {
                TableChange::Copy(dest.name.clone())
            } else {
                TableChange::CopyStructure(dest.name.clone())
            };
            change(&table, op)?;
            ensure!(count(&dest)? == if include { "1" } else { "0" });
            let Reply::Design(d) = load(Req::Design {
                table: dest.clone(),
            })?
            else {
                anyhow::bail!("目标表缺少设计")
            };
            use devkit::database::catalog::design::ItemGroup;
            ensure!(
                d.snapshot.definition.fields[0].key == Some(1)
                    && d.snapshot.definition.fields[1].comment == "updated note"
            );
            let indexes = d.snapshot.definition.objects.items(ItemGroup::Index);
            let triggers = d.snapshot.definition.objects.items(ItemGroup::Trigger);
            ensure!(
                indexes.len() == 1 && indexes[0].definition.contains("VAL") && triggers.len() == 1,
                "复制后的索引和触发器不符，索引数 {}、触发器数 {}",
                indexes.len(),
                triggers.len()
            );
            change(&dest, TableChange::Drop)?;
        }
        change(&table, TableChange::Drop)?;
        execute(script)?;
        ensure!(count(&table)? == "1", "SQL 转储恢复后行数不符");
        Ok(())
    })();
    // The prefix was absent before setup. Only remove objects named by this run.
    for (ty, suffix) in [
        ("MATERIALIZED VIEW", "M"),
        ("VIEW", "V"),
        ("FUNCTION", "F"),
        ("TABLE", "C"),
        ("TABLE", "E"),
        ("TABLE", "T"),
    ] {
        let t = obj(suffix);
        let exists = execute(format!(
            "SELECT COUNT(*) FROM USER_OBJECTS WHERE OBJECT_NAME='{}' AND OBJECT_TYPE='{ty}'",
            t.name
        ))?;
        if exists.results[0].rows[0][0].text() != "0" {
            execute(format!(
                "DROP {ty} {}",
                t.qualified_name(DriverKind::Oracle)?
            ))?;
        }
    }
    result
}
