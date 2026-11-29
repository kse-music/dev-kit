use devkit::database::catalog::{
    BrowseReply as Reply, BrowseRequest as Req, Browser, SqliteObjectKind as Kind, TABLE_PAGE_SIZE,
    TableChange, TableRef,
    edit::{CommitOutcome, EditValue, RowChange},
    mysql_catalog::{Find, Operator},
};
use devkit::database::{Cell, ConnectionConfig, Session, SqliteConfig};
use futures::executor::block_on;
use std::path::Path;

fn config(path: &Path, read_only: bool) -> ConnectionConfig {
    ConnectionConfig::Sqlite(SqliteConfig {
        path: path.into(),
        read_only,
    })
}
fn connect(config: ConnectionConfig) -> Session {
    let (session, ready) = Session::connect(config, String::new()).unwrap();
    block_on(ready).unwrap().unwrap();
    session
}
fn browse(browser: &Browser, req: Req) -> Reply {
    block_on(browser.load(req).unwrap()).unwrap().unwrap()
}
fn sql(session: &Session, sql: &str) -> devkit::database::Execution {
    block_on(session.execute(sql.into()).unwrap()).unwrap()
}

#[test]
fn sqlite_existing_files_read_only_modes_and_cancellation() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("带 空格.sqlite3");
    for ro in [true, false] {
        let (_, ready) = Session::connect(config(&path, ro), String::new()).unwrap();
        assert!(block_on(ready).unwrap().is_err());
        assert!(!path.exists());
    }
    std::fs::write(&path, b"this is not a database").unwrap();
    let (_, ready) = Session::connect(config(&path, true), String::new()).unwrap();
    assert!(block_on(ready).unwrap().is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"this is not a database");
    let path = tmp.path().join("只读.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE sample(id INTEGER); INSERT INTO sample VALUES(42)")
        .unwrap();
    let before = std::fs::read(&path).unwrap();
    let s = connect(config(&path, true));
    assert_eq!(
        sql(&s, "SELECT id FROM sample").results[0].rows[0][0].text(),
        "42"
    );
    for denied in [
        "DELETE FROM sample",
        "PRAGMA query_only=OFF",
        "CREATE TABLE other(n)",
    ] {
        assert!(sql(&s, denied).error.is_some(), "{denied}");
    }
    let slow = s
        .execute(
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n) SELECT sum(x) FROM n"
                .into(),
        )
        .unwrap();
    block_on(s.cancel().unwrap()).unwrap().unwrap();
    assert!(block_on(slow).unwrap().cancelled);
    assert!(sql(&s, "SELECT 1").error.is_none());
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn sqlite_catalog_filters_transactions_and_safe_table_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("局部验收.sqlite");
    SqliteConfig::create_file(&path).unwrap();
    assert!(
        std::fs::read(&path)
            .unwrap()
            .starts_with(b"SQLite format 3\0")
    );
    let profile = config(&path, false);
    let s = connect(profile.clone());
    let schema = sql(
        &s,
        r#"CREATE TABLE "表""名" (id INTEGER PRIMARY KEY, name TEXT NOT NULL, data BLOB, derived AS (length(name)));
        CREATE INDEX name_ix ON "表""名"(name);
        CREATE VIEW v AS SELECT id,name FROM "表""名";
        CREATE TRIGGER tr AFTER INSERT ON "表""名" BEGIN SELECT ';'; SELECT 1; END;
        WITH RECURSIVE s(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM s WHERE n<102)
        INSERT INTO "表""名"(id,name,data) SELECT n, CASE WHEN n=7 THEN 'a%;_中文' ELSE 'other' END, CASE WHEN n=7 THEN X'00ff' ELSE NULL END FROM s;
        SELECT 9; SELECT 'two;statements';"#,
    );
    assert!(schema.error.is_none(), "{:?}", schema.error);
    assert!(SqliteConfig::create_file(&path).is_err());
    assert_eq!(schema.results.len(), 7);
    assert_eq!(schema.results[4].affected_rows, Some(102));
    let b = Browser::new(profile, String::new()).unwrap();
    let table = TableRef {
        database: "main".into(),
        schema: None,
        name: "表\"名".into(),
    };
    assert!(matches!(browse(&b, Req::Databases),Reply::Names(n) if n==["main"]));
    assert!(
        matches!(browse(&b,Req::Tables {database:"main".into(),schema:None}),Reply::Tables(n) if n.len()==1 && n[0].table==table && n[0].details[..2]==["是","是"])
    );
    for (kind, name) in [
        (Kind::View, "v"),
        (Kind::Index, "name_ix"),
        (Kind::Trigger, "tr"),
    ] {
        assert!(matches!(browse(&b,Req::SqliteObjects(kind)),Reply::Names(n) if n==[name]));
        assert!(
            matches!(browse(&b,Req::SqliteDefinition {kind,name:name.into()}),Reply::Definition(def) if def.contains(name))
        );
    }
    assert!(
        matches!(browse(&b, Req::Structure { table:table.clone() }),Reply::Structure {columns,indexes} if columns.rows.len()==4 && indexes.rows[0][0].text()=="name_ix")
    );
    assert!(
        matches!(browse(&b,Req::Data {table:table.clone(),page:0}), Reply::Data {result,has_more:true,..} if result.rows.len()==TABLE_PAGE_SIZE)
    );
    assert!(
        matches!(browse(&b,Req::Data {table:table.clone(),page:1}), Reply::Data {result,has_more:false,..} if result.rows[0][0].text()=="101")
    );
    let filter = Find {
        filters: vec![("name".into(), Operator::Contains, Cell::Text("%;_".into()))],
        order: vec![("id".into(), true)],
        match_any: false,
    };
    let Reply::Data {
        result, editing, ..
    } = browse(
        &b,
        Req::SqliteFind {
            table: table.clone(),
            page: 0,
            find: filter,
        },
    )
    else {
        panic!()
    };
    assert_eq!(result.row_count, 1);
    assert_eq!(result.rows[0][2], Cell::Binary(vec![0, 255]));
    assert!(editing.columns[3].generated);
    let columns = result.columns;
    let original = result.rows[0].clone();
    let edit = |label: &str| {
        let mut values: Vec<_> = original.iter().cloned().map(EditValue::Value).collect();
        values[1] = EditValue::Value(Cell::Text(label.into()));
        RowChange::Update {
            original: original.clone(),
            values,
        }
    };
    let commit = |changes| {
        browse(
            &b,
            Req::Commit {
                table: table.clone(),
                columns: columns.clone(),
                changes,
            },
        )
    };
    assert!(matches!(
        commit(vec![edit("修改"), edit("旧快照")]),
        Reply::Commit(CommitOutcome::Rejected { .. })
    ));
    assert_eq!(
        sql(&s, r#"SELECT name FROM "表""名" WHERE id=7"#).results[0].rows[0][0].text(),
        "a%;_中文"
    );
    assert!(matches!(
        commit(vec![edit("修改")]),
        Reply::Commit(CommitOutcome::Committed { rows: 1 })
    ));
    assert!(
        matches!(browse(&b,Req::Data {table:TableRef{name:"v".into(),..table.clone()},page:0}),Reply::Data{editing,..} if editing.read_only_reason.is_some())
    );
    assert!(
        sql(&s, "BEGIN; CREATE TABLE pending(n); ROLLBACK;")
            .error
            .is_none()
    );
    assert!(sql(&s, "SELECT * FROM pending").error.is_some());
    assert!(matches!(
        browse(
            &b,
            Req::ChangeTable {
                table: table.clone(),
                change: TableChange::Rename("renamed".into())
            }
        ),
        Reply::TableChanged
    ));
    let table = TableRef {
        name: "renamed".into(),
        ..table
    };
    assert!(matches!(
        browse(
            &b,
            Req::ChangeTable {
                table: table.clone(),
                change: TableChange::DeleteRows
            }
        ),
        Reply::TableChanged
    ));
    assert_eq!(
        sql(&s, "SELECT count(*) FROM v").results[0].rows[0][0].text(),
        "0"
    );
    assert!(matches!(
        browse(
            &b,
            Req::ChangeTable {
                table,
                change: TableChange::Drop
            }
        ),
        Reply::TableChanged
    ));
}

#[test]
fn sqlite_full_text_tables_and_shadow_tables_remain_browsable() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("search.sqlite3");
    SqliteConfig::create_file(&path).unwrap();
    let profile = config(&path, false);
    let s = connect(profile.clone());
    assert!(sql(&s, "CREATE VIRTUAL TABLE documents USING fts5(title); INSERT INTO documents VALUES ('local note')").error.is_none());
    let b = Browser::new(profile, String::new()).unwrap();
    let table = TableRef {
        database: "main".into(),
        schema: None,
        name: "documents".into(),
    };
    let Reply::Data {
        result, editing, ..
    } = browse(
        &b,
        Req::Data {
            table: table.clone(),
            page: 0,
        },
    )
    else {
        panic!()
    };
    assert_eq!(result.columns, ["title"]);
    assert_eq!(result.rows[0][0].text(), "local note");
    assert_eq!(editing.columns.len(), 1);
    assert!(editing.read_only_reason.is_some());
    let shadow = TableRef {
        name: "documents_data".into(),
        ..table
    };
    assert!(
        matches!(browse(&b, Req::Data {table:shadow.clone(),page:0}),Reply::Data{editing,..} if editing.read_only_reason.is_some())
    );
    assert!(
        block_on(
            b.load(Req::ChangeTable {
                table: shadow,
                change: TableChange::Drop
            })
            .unwrap()
        )
        .unwrap()
        .is_err()
    );
    assert_eq!(
        sql(
            &s,
            "SELECT count(*) FROM documents WHERE documents MATCH 'note'"
        )
        .results[0]
            .rows[0][0]
            .text(),
        "1"
    );
}
