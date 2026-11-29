use super::{
    BrowseRequest, Browser, ConnectionConfig, ConnectionProfile, DatabaseConnection, Format,
    Module, Node, Object, ServerConfig, Session, TableRef, Tool, Transfer,
};
use crate::ui::database::test_support::{choose_connection_menu, choose_tree_menu};
use crate::ui::database::test_support::{
    choose_transfer_format, finish_transfer, review_transfer_import, save_transfer_export,
};
use crate::ui::test_support::Harness;
use futures::executor::block_on;
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};
use std::fs;

#[gpui_kit::test]
#[ignore = "requires two disposable PostgreSQL databases"]
fn real_postgres_excel_preserves_types_and_rolls_back_import_errors(cx: &mut TestAppContext) {
    use calamine::{Data, Reader, Xlsx};
    use chrono::NaiveDate;
    use rust_xlsxwriter::{Format as CellFormat, Formula, Workbook};
    let setting = |name| std::env::var(format!("DEVKIT_TEST_POSTGRES_{name}")).unwrap();
    let database = setting("OTHER_DATABASE");
    let password = setting("PASSWORD");
    let main = ServerConfig {
        host: setting("HOST"),
        port: setting("PORT").parse().unwrap(),
        user: setting("USER"),
        database: setting("DATABASE"),
        tls: false,
    };
    assert_ne!(main.database, database);
    let mut server = main.clone();
    server.database = database.clone();
    let (session, ready) =
        Session::connect(ConnectionConfig::Postgres(server), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let sql = |command: &str| {
        let result = block_on(session.execute(command.to_owned()).unwrap()).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
        result.results
    };
    sql(r#"
        CREATE SCHEMA "Excel 验收";
        CREATE TABLE "Excel 验收".source (
            id bigint PRIMARY KEY, label text, active boolean, day date, n int, amount numeric,
            derived int GENERATED ALWAYS AS (n+1) STORED
        );
        CREATE TABLE "Excel 验收".destination (LIKE "Excel 验收".source INCLUDING ALL);
        INSERT INTO "Excel 验收".source (id, label, active, day, n, amount) VALUES
            (9007199254740993, '=1+2', true, '2024-02-29', 15, 1234567890.1234567890123456789),
            (2, '', false, '2025-01-02', 4, 11.4),
            (3, NULL, NULL, NULL, NULL, NULL);
    "#);
    let h = Harness::new(cx, Tool::Base64, "");
    h.update(cx, |view, window, cx| {
        let profile = ConnectionProfile {
            id: "pg-xlsx".into(),
            name: "Excel fixture".into(),
            config: ConnectionConfig::Postgres(main),
            command: String::new(),
            group: None,
        };
        let mut connection = DatabaseConnection::new(profile, window, cx);
        connection.password = password;
        view.database.connections.push(connection);
        cx.notify();
    });
    h.click(cx, ("module", Module::Database as usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, object: &Object| {
        h.update(cx, |view, _, _| {
            Node::find(&view.database.connections[0].browse.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let database_id = find(cx, &Object::Database(database.clone()));
    choose_tree_menu(&h, cx, database_id, "打开数据库");
    let schema = "Excel 验收";
    let schema_id = find(
        cx,
        &Object::Schema {
            database: database.clone(),
            name: schema.into(),
        },
    );
    choose_tree_menu(&h, cx, schema_id, "打开模式");
    let folder = Object::pg_tables(&database, schema);
    let folder_id = find(cx, &folder);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.double_click(folder_id, cx)
    })
    .unwrap();
    h.settle(cx);
    let source = find(
        cx,
        &Object::Table(TableRef {
            database: database.clone(),
            schema: Some(schema.into()),
            name: "source".into(),
        }),
    );
    let destination_row = h.update(cx, |view, _, _| {
        let tree = &view.database.connections[0].browse.nodes;
        let list = &Node::find(tree, &folder).unwrap().children;
        (
            "database-object-list-row",
            list.iter()
                .position(|node| node.object.name() == "destination")
                .unwrap(),
        )
    });
    let exported = h.directory.path().join("exported.xlsx");
    choose_tree_menu(&h, cx, source.clone(), "导出数据…");
    choose_transfer_format(&h, cx, "pg-transfer-xlsx");
    save_transfer_export(&h, cx, &exported);
    let mut workbook: Xlsx<_> = calamine::open_workbook(&exported).unwrap();
    let range = workbook.worksheet_range("数据").unwrap();
    assert_eq!(range.width(), 6);
    let record = range
        .rows()
        .find(|row| row[0] == Data::String("9007199254740993".into()))
        .unwrap();
    assert_eq!(record[1], Data::String("=1+2".into()));
    assert_eq!(record[2], Data::Bool(true));
    assert!(
        matches!(record[3], Data::DateTime(date) if date.as_datetime().unwrap().date() == NaiveDate::from_ymd_opt(2024, 2, 29).unwrap())
    );
    assert_eq!(record[4], Data::Float(15.0));
    assert_eq!(
        record[5],
        Data::String("1234567890.1234567890123456789".into())
    );

    let import = |cx: &mut TestAppContext, path: &std::path::Path| {
        choose_tree_menu(&h, cx, destination_row, "导入数据…");
        choose_transfer_format(&h, cx, "pg-transfer-xlsx");
        review_transfer_import(&h, cx, path);
        finish_transfer(&h, cx);
        h.settle(cx);
    };
    import(cx, &exported);
    h.update(cx, |view, _, _| assert_eq!(view.status, "已导入 3 行"));
    let count = sql(r#"SELECT
        (SELECT count(*) FROM "Excel 验收".destination),
        (SELECT count(*) FROM ((SELECT * FROM "Excel 验收".source)
          EXCEPT ALL (SELECT * FROM "Excel 验收".destination)) AS missing)"#);
    assert_eq!(
        [count[0].rows[0][0].text(), count[0].rows[0][1].text()],
        ["3", "0"]
    );

    let input = h.directory.path().join("inputs.xlsx");
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet
        .write_row(0, 0, ["day", "label", "id", "active", "amount", "n"])
        .unwrap();
    sheet
        .write_date_with_format(
            1,
            0,
            NaiveDate::from_ymd_opt(2025, 1, 2).unwrap(),
            &CellFormat::new().set_num_format("yyyy-mm-dd"),
        )
        .unwrap();
    sheet.write_string(1, 1, "中文内容").unwrap();
    sheet.write_string(1, 2, "9007199254740995").unwrap();
    sheet.write_boolean(1, 3, true).unwrap();
    sheet.write_string(1, 4, "0.12345678901234567890").unwrap();
    sheet
        .write_formula(1, 5, Formula::new("=6*7").set_result("42"))
        .unwrap();
    workbook
        .add_worksheet()
        .write_string(0, 0, "ignore this sheet")
        .unwrap();
    workbook.save(&input).unwrap();
    import(cx, &input);
    let inserted = sql(
        r#"SELECT day, "label", active, amount, n FROM "Excel 验收".destination WHERE id = 9007199254740995"#,
    );
    assert_eq!(
        inserted[0].rows[0]
            .iter()
            .map(|cell| cell.text())
            .collect::<Vec<_>>(),
        [
            "2025-01-02",
            "中文内容",
            "t",
            "0.12345678901234567890",
            "42"
        ]
    );

    let invalid = h.directory.path().join("duplicate.xlsx");
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet.write_string(0, 0, "id").unwrap();
    sheet.write_number(1, 0, 25).unwrap();
    sheet.write_number(2, 0, 2).unwrap();
    workbook.save(&invalid).unwrap();
    import(cx, &invalid);
    h.update(cx, |view, _, _| {
        assert!(
            view.status_error && view.status.contains("23505"),
            "{}",
            view.status
        )
    });
    assert_eq!(
        sql(r#"SELECT count(*) FROM "Excel 验收".destination WHERE id=25"#)[0].rows[0][0].text(),
        "0"
    );

    let before = fs::read(&exported).unwrap();
    sql(r#"UPDATE "Excel 验收".source SET label=repeat('x', 32768) WHERE id=2"#);
    choose_tree_menu(&h, cx, source, "导出数据…");
    choose_transfer_format(&h, cx, "pg-transfer-xlsx");
    save_transfer_export(&h, cx, &exported);
    h.update(cx, |view, _, _| {
        assert!(
            view.status_error && view.status.contains("长度限制"),
            "{}",
            view.status
        )
    });
    assert_eq!(fs::read(exported).unwrap(), before);
}

#[gpui_kit::test]
#[ignore = "requires two disposable PostgreSQL databases"]
fn real_postgres_table_files_round_trip_from_both_right_click_menus(cx: &mut TestAppContext) {
    let value = |name| std::env::var(format!("DEVKIT_TEST_POSTGRES_{name}")).unwrap();
    let default_db = value("DATABASE");
    let target_db = value("OTHER_DATABASE");
    assert_ne!(default_db, target_db);
    let password = value("PASSWORD");
    let profile = ServerConfig {
        host: value("HOST"),
        port: value("PORT").parse().unwrap(),
        user: value("USER"),
        database: default_db,
        tls: false,
    };
    let mut target_profile = profile.clone();
    target_profile.database = target_db.clone();
    let config = ConnectionConfig::Postgres(profile);
    let (session, ready) =
        Session::connect(ConnectionConfig::Postgres(target_profile), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let sql = |command: &str| {
        let result = block_on(session.execute(command.to_owned()).unwrap()).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
        result.results
    };
    sql(r#"CREATE SCHEMA "文件测试";
            CREATE TABLE "文件测试"."源""表" (
                id integer PRIMARY KEY, "中文,列" text, note text DEFAULT 'default',
                bytes bytea, derived integer GENERATED ALWAYS AS (id + 1) STORED
            ) PARTITION BY RANGE (id);
            CREATE TABLE "文件测试".source_partition PARTITION OF "文件测试"."源""表" DEFAULT;
            CREATE TABLE "文件测试".csv_target (LIKE "文件测试"."源""表" INCLUDING ALL);
            CREATE TABLE "文件测试".tsv_target (LIKE "文件测试"."源""表" INCLUDING ALL);
            INSERT INTO "文件测试"."源""表" (id, "中文,列", note, bytes)
            VALUES (1, '中文,"双引号"', E'带\t制表符\r\n换行', decode('00ff','hex')),
                   (2, '', NULL, NULL), (3, NULL, '', NULL);
            INSERT INTO "文件测试"."源""表" (id, "中文,列")
            SELECT n, n::text FROM generate_series(4, 153) AS n;"#);
    let schema = Object::Schema {
        database: target_db.clone(),
        name: "文件测试".into(),
    };
    let table = |name: &str| TableRef {
        database: target_db.clone(),
        schema: Some("文件测试".into()),
        name: name.into(),
    };
    let source = Object::Table(table("源\"表"));
    let h = Harness::new(cx, Tool::Base64, "");
    h.update(cx, |view, window, cx| {
        let mut connection = DatabaseConnection::new(
            ConnectionProfile {
                id: "pg-files".into(),
                name: "PostgreSQL transfer fixture".into(),
                config: config.clone(),
                command: String::new(),
                group: None,
            },
            window,
            cx,
        );
        connection.password = password.clone();
        view.database.connections.push(connection);
        cx.notify();
    });
    h.click(cx, ("module", Module::Database as usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, object: &Object| {
        h.update(cx, |view, _, _| {
            Node::find(&view.database.connections[0].browse.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let database = find(cx, &Object::Database(target_db.clone()));
    choose_tree_menu(&h, cx, database, "打开数据库");
    let schema_id = find(cx, &schema);
    choose_tree_menu(&h, cx, schema_id, "打开模式");
    let tables = find(cx, &Object::pg_tables(&target_db, "文件测试"));
    cx.update_window(h.window.into(), |_, window, cx| {
        window.double_click(tables, cx)
    })
    .unwrap();
    h.settle(cx);

    let path = h.directory.path().join("export.csv");
    let source_id = find(cx, &source);
    choose_tree_menu(&h, cx, source_id.clone(), "导出数据…");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    save_transfer_export(&h, cx, &path);
    let exported = fs::read_to_string(&path).unwrap();
    assert!(exported.starts_with("id,\"中文,列\",note,bytes\n"));
    assert!(exported.contains(r#""中文,""双引号""""#));
    assert!(exported.contains("\n2,\"\",,\n") && exported.contains("\n3,,\"\",\n"));

    let list_row = |cx: &mut TestAppContext, name: &str| {
        h.update(cx, |view, _, _| {
            let folder = Node::find(
                &view.database.connections[0].browse.nodes,
                &Object::pg_tables(&target_db, "文件测试"),
            )
            .unwrap();
            (
                "database-object-list-row",
                folder
                    .children
                    .iter()
                    .position(|node| node.object.name() == name)
                    .unwrap(),
            )
        })
    };
    let import = |cx: &mut TestAppContext, target, format, path: &std::path::Path| {
        choose_tree_menu(&h, cx, target, "导入数据…");
        choose_transfer_format(&h, cx, format);
        review_transfer_import(&h, cx, path);
    };
    let csv_row = list_row(cx, "csv_target");
    import(cx, csv_row, "pg-transfer-csv", &path);
    assert_eq!(
        sql(r#"SELECT count(*) FROM "文件测试".csv_target"#)[0].rows[0][0].text(),
        "0"
    );
    h.click(cx, "transfer-close");
    h.settle(cx);
    assert_eq!(
        sql(r#"SELECT count(*) FROM "文件测试".csv_target"#)[0].rows[0][0].text(),
        "0"
    );
    import(cx, csv_row, "pg-transfer-csv", &path);
    finish_transfer(&h, cx);
    h.settle(cx);
    h.update(cx, |view, _, _| assert_eq!(view.status, "已导入 153 行"));

    let tsv = h.directory.path().join("export.tsv");
    choose_tree_menu(&h, cx, source_id, "导出数据…");
    choose_transfer_format(&h, cx, "pg-transfer-tsv");
    save_transfer_export(&h, cx, &tsv);
    let tsv_row = list_row(cx, "tsv_target");
    import(cx, tsv_row, "pg-transfer-tsv", &tsv);
    finish_transfer(&h, cx);
    h.settle(cx);
    for target in ["csv_target", "tsv_target"] {
        let result = sql(&format!(
            r#"SELECT (SELECT count(*) FROM "文件测试".{target}),
                (SELECT count(*) FROM ((SELECT * FROM "文件测试"."源""表")
                 EXCEPT ALL (SELECT * FROM "文件测试".{target})) AS missing)"#
        ));
        assert_eq!(
            [result[0].rows[0][0].text(), result[0].rows[0][1].text()],
            ["153", "0"]
        );
    }

    let reordered = h.directory.path().join("reordered.csv");
    fs::write(&reordered, "\u{feff}\"中文,列\",id\r\n带默认值,200\r\n").unwrap();
    import(cx, csv_row, "pg-transfer-csv", &reordered);
    finish_transfer(&h, cx);
    h.settle(cx);
    let result =
        sql(r#"SELECT "中文,列", note, derived FROM "文件测试".csv_target WHERE id = 200"#);
    let row = &result[0].rows[0];
    assert_eq!(
        [row[0].text(), row[1].text(), row[2].text()],
        ["带默认值", "default", "201"]
    );

    let duplicate = h.directory.path().join("duplicate.csv");
    fs::write(&duplicate, "id\n201\n200\n").unwrap();
    import(cx, csv_row, "pg-transfer-csv", &duplicate);
    finish_transfer(&h, cx);
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(
            view.status_error && view.status.contains("23505"),
            "{}",
            view.status
        )
    });
    assert_eq!(
        sql(r#"SELECT count(*) FROM "文件测试".csv_target WHERE id = 201"#)[0].rows[0][0].text(),
        "0"
    );

    let existing = h.directory.path().join("existing.csv");
    fs::write(&existing, "原内容").unwrap();
    let browser = Browser::new(config, password).unwrap();
    let fail = browser
        .load(BrowseRequest::PgTransfer {
            table: table("missing"),
            transfer: Transfer::Export {
                path: existing.clone(),
                format: Format::Csv,
            },
        })
        .unwrap();
    assert!(block_on(fail).unwrap().is_err());
    assert_eq!(fs::read_to_string(existing).unwrap(), "原内容");
}
