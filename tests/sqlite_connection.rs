use devkit::database::catalog::{
    BrowseReply as Reply, BrowseRequest as Req, Browser, SqliteObjectKind as Kind, TABLE_PAGE_SIZE,
    TableChange, TableRef,
    design::DesignEdit,
    design::{DesignItem, ItemGroup},
    edit::{CommitOutcome, EditValue, RowChange},
    mysql_catalog::{Find, Operator},
};
use devkit::database::{Cell, ConnectionConfig, Session, SqliteConfig};
use futures::executor::block_on;
use std::path::Path;

fn config(path: &Path) -> ConnectionConfig {
    ConnectionConfig::Sqlite(SqliteConfig { path: path.into() })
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
fn sqlite_seeks_both_directions_and_preserves_filter_and_order() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("seek.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items (group_id INTEGER, id INTEGER, label TEXT NOT NULL,
           PRIMARY KEY(group_id, id)) WITHOUT ROWID;
         CREATE TABLE by_rowid (label TEXT NOT NULL);
         CREATE TABLE nullable (id TEXT PRIMARY KEY);
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i + 1 FROM n WHERE i < 600)
         INSERT INTO items SELECT i % 3, i, printf('%02d', i % 10) FROM n;
         INSERT INTO by_rowid SELECT label FROM items;
         INSERT INTO nullable VALUES (NULL), (NULL), ('real key');",
    )
    .unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    for (name, find) in [
        ("items", Find::default()),
        (
            "items",
            Find {
                order: vec![("label".into(), true)],
                filters: vec![
                    ("label".into(), Operator::NotEqual, Cell::Text("01".into())),
                    ("id".into(), Operator::Greater, Cell::Text("440".into())),
                ],
                match_any: true,
            },
        ),
        ("by_rowid", Find::default()),
    ] {
        let table = TableRef {
            database: "main".into(),
            name: name.into(),
            schema: None,
        };
        let at = |page| {
            browse(
                &browser,
                Req::SqliteFind {
                    table: table.clone(),
                    page,
                    find: find.clone(),
                },
            )
        };
        let Reply::Data {
            result: first,
            page_cursors: Some(first_cursor),
            ..
        } = at(1)
        else {
            panic!("expected a stable cursor for {name}");
        };
        let seek = |page, boundary, backwards| {
            browse(
                &browser,
                Req::SqlSeek {
                    table: table.clone(),
                    page,
                    find: find.clone(),
                    boundary,
                    backwards,
                },
            )
        };
        let Reply::Data {
            result: second,
            page_cursors: Some(second_cursor),
            has_more: true,
            ..
        } = seek(2, first_cursor.last, false)
        else {
            panic!("next page missing")
        };
        let Reply::Data {
            result: offset_second,
            ..
        } = at(2)
        else {
            panic!("offset page missing")
        };
        assert_eq!(second.rows, offset_second.rows);
        let Reply::Data {
            result: previous,
            has_more: true,
            ..
        } = seek(1, second_cursor.first, true)
        else {
            panic!("previous page missing");
        };
        assert_eq!(previous.rows, first.rows);
        assert_eq!(previous.rows.len(), TABLE_PAGE_SIZE);
    }
    let table = TableRef {
        database: "main".into(),
        name: "nullable".into(),
        schema: None,
    };
    assert!(matches!(
        browse(&browser, Req::Data { table, page: 0 }),
        Reply::Data {
            page_cursors: None,
            ..
        }
    ));
}

#[test]
fn sqlite_opens_existing_files_for_writes_and_supports_cancellation() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("带 空格.sqlite3");
    let (_, ready) = Session::connect(config(&path), String::new()).unwrap();
    assert!(block_on(ready).unwrap().is_err());
    assert!(!path.exists());
    std::fs::write(&path, b"this is not a database").unwrap();
    let (_, ready) = Session::connect(config(&path), String::new()).unwrap();
    assert!(block_on(ready).unwrap().is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"this is not a database");
    let path = tmp.path().join("读写.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE sample(id INTEGER); INSERT INTO sample VALUES(42)")
        .unwrap();
    let s = connect(config(&path));
    assert_eq!(
        sql(&s, "SELECT id FROM sample").results[0].rows[0][0].text(),
        "42"
    );
    let slow = s
        .execute(
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n) SELECT sum(x) FROM n"
                .into(),
        )
        .unwrap();
    block_on(s.cancel().unwrap()).unwrap().unwrap();
    assert!(block_on(slow).unwrap().cancelled);
    assert!(sql(&s, "UPDATE sample SET id=43").error.is_none());
    assert_eq!(
        sql(&s, "SELECT id FROM sample").results[0].rows[0][0].text(),
        "43"
    );
}

#[test]
fn sqlite_explain_uses_an_index_without_running_writes_or_pragmas() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("explain.sqlite");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY, value TEXT); INSERT INTO items VALUES(1, 'original')")
        .unwrap();
    let session = connect(config(&path));
    let explain = |statement: &str| block_on(session.explain(statement.into()).unwrap()).unwrap();
    let plan = explain(
        "-- preview\nUPDATE items SET value = 'updated; still a literal' WHERE id = 1; -- trailing comment",
    );
    assert!(plan.error.is_none(), "{:?}", plan.error);
    assert_eq!(
        plan.results[0].columns,
        ["id", "parent", "notused", "detail"]
    );
    assert!(
        plan.results[0].rows[0][3]
            .text()
            .contains("USING INTEGER PRIMARY KEY")
    );

    for statement in [
        "SELECT id FROM items; DELETE FROM items",
        "PRAGMA foreign_keys = OFF",
        "SELECT id FROM items; PRAGMA foreign_keys = OFF",
    ] {
        let failure = explain(statement);
        assert!(
            failure.error.is_some() && failure.results.is_empty(),
            "{statement}"
        );
    }
    assert_eq!(
        sql(&session, "PRAGMA foreign_keys").results[0].rows[0][0].text(),
        "1"
    );
    assert_eq!(
        sql(&session, "SELECT value FROM items").results[0].rows[0][0].text(),
        "original"
    );
}

#[test]
fn sqlite_design_renames_preserve_references_and_reject_stale_schema() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("field-design.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items (left_name TEXT, right_name TEXT);
         INSERT INTO items VALUES ('left', 'right');
         CREATE VIEW preserved AS SELECT left_name AS original FROM items;",
    )
    .unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    let table = TableRef {
        database: "main".into(),
        schema: None,
        name: "items".into(),
    };
    let swap = || {
        let Reply::SqliteDesign { catalog, .. } = browse(
            &browser,
            Req::Design {
                table: table.clone(),
            },
        ) else {
            panic!("expected SQLite table design");
        };
        let mut after = catalog.snapshot.definition.clone();
        after.fields[0].name = "right_name".into();
        after.fields[1].name = "left_name".into();
        Req::ChangeTable {
            table: table.clone(),
            change: TableChange::Design(Box::new(DesignEdit {
                before: Some(catalog.snapshot),
                after,
            })),
        }
    };
    let stale = swap();
    db.execute("ALTER TABLE items ADD COLUMN extra TEXT", [])
        .unwrap();
    let failure = block_on(browser.load(stale).unwrap()).unwrap().unwrap_err();
    assert!(failure.to_string().contains("表结构已变化"), "{failure:#}");
    let read = || {
        db.query_row(
            "SELECT left_name, right_name, original FROM items, preserved",
            [],
            |row| Ok([row.get::<_, String>(0)?, row.get(1)?, row.get(2)?]),
        )
        .unwrap()
    };
    assert_eq!(read(), ["left", "right", "left"]);
    assert!(matches!(browse(&browser, swap()), Reply::TableChanged));
    assert_eq!(read(), ["right", "left", "left"]);
}

#[test]
fn sqlite_design_rebuild_preserves_objects_and_rolls_back_invalid_data() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("attributes.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
         CREATE TABLE items (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             [code] TEXT COLLATE NOCASE CONSTRAINT present NOT NULL ON CONFLICT IGNORE DEFAULT 'new',
             value VARCHAR(40),
             derived AS (length([code])) STORED,
             CONSTRAINT valid CHECK (length([code]) > 0),
             UNIQUE ([code])
         );
         CREATE INDEX item_value ON items(value) WHERE value IS NOT NULL;
         CREATE VIEW visible_items AS SELECT id, value FROM items;
         CREATE TABLE children (item INTEGER REFERENCES items ON DELETE CASCADE);
         CREATE TABLE audit (note TEXT);
         CREATE TRIGGER item_changed AFTER UPDATE ON items
             BEGIN INSERT INTO audit VALUES (NEW.[code]); END;
         INSERT INTO items(id, [code], value) VALUES (2, 'keep', '42'), (20, 'gone', '7'), (3, 'repair', NULL);
         DELETE FROM items WHERE id=20;
         INSERT INTO children VALUES(2);",
    ).unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    let table = TableRef {
        database: "main".into(),
        schema: None,
        name: "items".into(),
    };
    let read = || match browse(
        &browser,
        Req::Design {
            table: table.clone(),
        },
    ) {
        Reply::SqliteDesign { catalog, .. } => catalog.snapshot,
        _ => panic!("expected SQLite design"),
    };
    let edit =
        |before: devkit::database::catalog::design::DesignSnapshot, after| Req::ChangeTable {
            table: table.clone(),
            change: TableChange::Design(Box::new(DesignEdit {
                before: Some(before),
                after,
            })),
        };
    let before = read();
    let mut after = before.definition.clone();
    after.fields[1].not_null = false;
    after.fields[2].name = "amount".into();
    after.fields[2].data_type = "integer".into();
    after.fields[2].not_null = true;
    let request = edit(before, after);
    let error = block_on(browser.load(request.clone()).unwrap())
        .unwrap()
        .unwrap_err();
    assert!(format!("{error:#}").contains("NOT NULL"), "{error:#}");
    assert_eq!(read().definition.fields[2].name, "value");
    let data: String = db
        .query_row("SELECT value FROM items WHERE id=2", [], |row| row.get(0))
        .unwrap();
    assert_eq!(data, "42");

    db.execute("UPDATE items SET value='10' WHERE id=3", [])
        .unwrap();
    assert!(matches!(browse(&browser, request), Reply::TableChanged));
    let fields = read().definition.fields;
    assert!(!fields[1].not_null && fields[2].not_null);
    assert_eq!(fields[2].data_type, "INTEGER");
    assert_eq!(fields[0].key, Some(1));
    let row = db.query_row(
        "SELECT amount, typeof(amount), derived FROM items INDEXED BY item_value WHERE amount=42",
        [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)),
    ).unwrap();
    assert_eq!(row, (42, "integer".into(), 4));
    assert_eq!(
        db.query_row("SELECT amount FROM visible_items WHERE id=2", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        42,
    );
    assert_eq!(
        db.query_row("SELECT item FROM children", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2,
    );
    db.execute("UPDATE items SET [code]='updated' WHERE id=2", [])
        .unwrap();
    assert_eq!(
        db.query_row("SELECT note FROM audit ORDER BY rowid DESC", [], |r| r
            .get::<_, String>(
            0
        ))
        .unwrap(),
        "updated",
    );
    assert!(
        db.execute("INSERT INTO items([code],amount) VALUES ('UPDATED',9)", [])
            .is_err()
    );
    assert!(
        db.execute("INSERT INTO items([code],amount) VALUES ('',9)", [])
            .is_err()
    );
    db.execute("INSERT INTO items(amount) VALUES (9)", [])
        .unwrap();
    assert_eq!(db.last_insert_rowid(), 21);
    assert_eq!(
        db.query_row("SELECT [code] FROM items WHERE id=21", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "new",
    );

    let before = read();
    let mut after = before.definition.clone();
    after.fields[0].key = None;
    after.fields[2].key = Some(1);
    let before_layout = before.definition.clone();
    let change = edit(before, after);
    let error = block_on(browser.load(change).unwrap())
        .unwrap()
        .unwrap_err();
    assert!(format!("{error:#}").contains("外键"), "{error:#}");
    assert_eq!(read().definition, before_layout);
}

#[test]
fn sqlite_design_can_replace_primary_key_and_keep_existing_rowids() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("keys.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items (id INTEGER CONSTRAINT original PRIMARY KEY DESC, code TEXT, region TEXT);
         INSERT INTO items(rowid,id,code,region) VALUES (80,1,'one','north'), (90,2,'one','south');",
    ).unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    let table = TableRef {
        database: "main".into(),
        schema: None,
        name: "items".into(),
    };
    let Reply::SqliteDesign { catalog, .. } = browse(
        &browser,
        Req::Design {
            table: table.clone(),
        },
    ) else {
        panic!("expected SQLite design");
    };
    let mut after = catalog.snapshot.definition.clone();
    after.fields[0].key = None;
    after.fields[1].key = Some(2);
    after.fields[2].key = Some(1);
    let request = Req::ChangeTable {
        table,
        change: TableChange::Design(Box::new(DesignEdit {
            before: Some(catalog.snapshot),
            after,
        })),
    };
    assert!(matches!(browse(&browser, request), Reply::TableChanged));
    assert_eq!(
        db.query_row("SELECT rowid FROM items WHERE id=2", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        90
    );
    assert_eq!(
        db.query_row(
            "SELECT pk FROM pragma_table_info('items') WHERE name='code'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    assert!(
        db.execute("INSERT INTO items VALUES (3,'one','north')", [])
            .is_err()
    );
    assert!(
        db.execute("INSERT INTO items VALUES (4,'two',NULL)", [])
            .is_err()
    );
}

#[test]
fn sqlite_index_edits_and_field_changes_commit_or_roll_back_together() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("indexes.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items(id INTEGER PRIMARY KEY, label TEXT UNIQUE, amount INTEGER, spare TEXT);
         CREATE INDEX by_spare ON items(spare);
         CREATE INDEX by_expression ON items(lower([label]) DESC) WHERE [amount] > 0;
         INSERT INTO items VALUES(1, 'One', 7, 'keep'), (2, 'Two', 7, 'keep');",
    )
    .unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    let table = TableRef {
        database: "main".into(),
        schema: None,
        name: "items".into(),
    };
    let read = || match browse(
        &browser,
        Req::Design {
            table: table.clone(),
        },
    ) {
        Reply::SqliteDesign { catalog, .. } => catalog.snapshot,
        _ => panic!("expected SQLite design"),
    };
    let before = read();
    let mut after = before.definition.clone();
    after.fields.retain(|f| f.name != "spare");
    after.fields[2].data_type = "real".into();
    let indexes = after.objects.items_mut(ItemGroup::Index);
    indexes.retain(|index| index.name != "by_spare");
    let expression = indexes
        .iter_mut()
        .find(|index| index.name == "by_expression")
        .unwrap();
    assert_eq!(expression.rules, "[amount] > 0");
    expression.name = "renamed_expression".into();
    expression.rules = "[amount] >= 7".into();
    let mut added = DesignItem::new(ItemGroup::Index);
    added.name = "by_amount".into();
    added.qualifier = "UNIQUE".into();
    added.definition = "[amount] DESC".into();
    indexes.push(added);
    let change = |after| Req::ChangeTable {
        table: table.clone(),
        change: TableChange::Design(Box::new(DesignEdit {
            before: Some(before.clone()),
            after,
        })),
    };
    let error = block_on(browser.load(change(after.clone())).unwrap())
        .unwrap()
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("UNIQUE constraint failed"),
        "{error:#}"
    );
    assert_eq!(read().definition, before.definition);
    after
        .objects
        .items_mut(ItemGroup::Index)
        .last_mut()
        .unwrap()
        .qualifier = "INDEX".into();
    assert!(matches!(
        browse(&browser, change(after)),
        Reply::TableChanged
    ));
    let definition = read().definition;
    assert_eq!(
        definition
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        ["id", "label", "amount"]
    );
    assert_eq!(definition.fields[2].data_type, "REAL");
    let indexes = definition.objects.items(ItemGroup::Index);
    assert_eq!(
        indexes
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        [
            "by_amount",
            "renamed_expression",
            "sqlite_autoindex_items_1"
        ]
    );
    assert!(indexes[1].definition.contains("lower([label]) DESC"));
    assert_eq!(indexes[1].rules, "[amount] >= 7");
    assert!(!indexes[2].sqlite_index_editable());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM items INDEXED BY renamed_expression WHERE [amount] >= 7",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );

    let snapshot = read();
    let mut stale = snapshot.definition.clone();
    stale.objects.items_mut(ItemGroup::Index).remove(0);
    db.execute("CREATE INDEX external_index ON items(label)", [])
        .unwrap();
    let stale = Req::ChangeTable {
        table: table.clone(),
        change: TableChange::Design(Box::new(DesignEdit {
            before: Some(snapshot),
            after: stale,
        })),
    };
    let error = block_on(browser.load(stale).unwrap()).unwrap().unwrap_err();
    assert!(error.to_string().contains("索引已变化"), "{error:#}");
    assert!(
        read()
            .definition
            .objects
            .items(ItemGroup::Index)
            .iter()
            .any(|index| index.name == "by_amount")
    );
}

#[test]
fn sqlite_foreign_key_changes_save_with_fields_and_indexes_or_roll_back() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("foreign-keys.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
         CREATE TABLE parent (id INTEGER PRIMARY KEY);
         CREATE TABLE child (
             id INTEGER PRIMARY KEY,
             previous INTEGER CONSTRAINT [old inline] REFERENCES parent DEFERRABLE INITIALLY DEFERRED DEFAULT 1,
             link INTEGER,
             obsolete INTEGER,
             CONSTRAINT fk_obsolete FOREIGN KEY (obsolete) REFERENCES parent(id)
         );
         CREATE INDEX by_obsolete ON child(obsolete);
         INSERT INTO parent VALUES (1);
         INSERT INTO child VALUES (1, 1, 99, 1);",
    ).unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    let table = TableRef {
        database: "main".into(),
        schema: None,
        name: "child".into(),
    };
    let read = || match browse(
        &browser,
        Req::Design {
            table: table.clone(),
        },
    ) {
        Reply::SqliteDesign { catalog, .. } => catalog.snapshot,
        _ => panic!("expected SQLite design"),
    };
    let before = read();
    let existing = before.definition.objects.items(ItemGroup::ForeignKey);
    assert_eq!(existing.len(), 2);
    assert_eq!(existing[0].name, "old inline");
    assert!(existing[0].definition.is_empty());
    assert_eq!(existing[0].rules, "DEFERRABLE INITIALLY DEFERRED");
    let mut after = before.definition.clone();
    after.fields.pop();
    let indexes = after.objects.items_mut(ItemGroup::Index);
    indexes.clear();
    let mut index = DesignItem::new(ItemGroup::Index);
    index.name = "by_link".into();
    index.definition = "\"link\"".into();
    indexes.push(index);
    let foreign = after.objects.items_mut(ItemGroup::ForeignKey);
    foreign.pop();
    foreign[0].name = "fk_previous".into();
    foreign[0].on_update = "CASCADE".into();
    foreign[0].on_delete = "SET NULL".into();
    let mut link = DesignItem::new(ItemGroup::ForeignKey);
    link.name = "fk_link".into();
    link.qualifier = "\"link\"".into();
    link.referenced_table = "parent".into();
    link.definition = "\"id\"".into();
    link.on_update = "CASCADE".into();
    foreign.push(link);
    let request = Req::ChangeTable {
        table: table.clone(),
        change: TableChange::Design(Box::new(DesignEdit {
            before: Some(before.clone()),
            after,
        })),
    };
    let err = block_on(browser.load(request.clone()).unwrap())
        .unwrap()
        .unwrap_err();
    assert!(format!("{err:#}").contains("外键检查失败"), "{err:#}");
    assert_eq!(read().definition, before.definition);
    db.execute("UPDATE child SET link=1", []).unwrap();
    assert!(matches!(browse(&browser, request), Reply::TableChanged));
    let result = read().definition;
    assert_eq!(
        result
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        ["id", "previous", "link"]
    );
    let foreign = result.objects.items(ItemGroup::ForeignKey);
    assert_eq!(
        foreign
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["fk_previous", "fk_link"]
    );
    assert_eq!(foreign[0].rules, "DEFERRABLE INITIALLY DEFERRED");
    assert_eq!(foreign[0].on_delete, "SET NULL");
    assert_eq!(result.objects.items(ItemGroup::Index)[0].name, "by_link");
    assert_eq!(
        db.query_row(
            "SELECT dflt_value FROM pragma_table_info('child') WHERE name='previous'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "1"
    );
    db.execute("UPDATE parent SET id=2 WHERE id=1", []).unwrap();
    let values = db
        .query_row("SELECT previous, link FROM child", [], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })
        .unwrap();
    assert_eq!(values, (2, 2));
}

#[test]
fn sqlite_constraints_triggers_and_options_save_atomically() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("table-options.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items (
             id INTEGER PRIMARY KEY, code TEXT CONSTRAINT uq_code UNIQUE ON CONFLICT ABORT,
             amount INTEGER CONSTRAINT ck_amount CHECK (amount >= 0), spare TEXT,
             CONSTRAINT ck_spare CHECK (length(spare) > 0)
         );
         CREATE TABLE audit(message TEXT);
         CREATE TRIGGER audit_change AFTER UPDATE OF amount ON items
             WHEN NEW.amount > 0 BEGIN INSERT INTO audit VALUES ('old'); END;
         CREATE TRIGGER spare_trigger AFTER UPDATE OF spare ON items
             BEGIN SELECT OLD.spare; END;
         INSERT INTO items VALUES (7, 'A', 4, 'keep');",
    )
    .unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    let table = TableRef {
        database: "main".into(),
        schema: None,
        name: "items".into(),
    };
    let design = || match browse(
        &browser,
        Req::Design {
            table: table.clone(),
        },
    ) {
        Reply::SqliteDesign { catalog, .. } => catalog.snapshot,
        _ => panic!("expected SQLite design"),
    };
    let before = design();
    let mut after = before.definition.clone();
    after.fields.pop();
    let unique = after.objects.items_mut(ItemGroup::Unique);
    assert_eq!(unique[0].name, "uq_code");
    assert_eq!(unique[0].rules, "ABORT");
    unique[0].name = "uq_code_amount".into();
    unique[0].definition = "\"code\", \"amount\"".into();
    let checks = after.objects.items_mut(ItemGroup::Check);
    checks.retain(|item| item.name != "ck_spare");
    checks[0].definition = "amount > 10".into();
    let triggers = after.objects.items_mut(ItemGroup::Trigger);
    triggers.retain(|item| item.name != "spare_trigger");
    let trigger = &mut triggers[0];
    assert_eq!(trigger.sqlite_trigger_columns, "amount");
    assert_eq!(trigger.rules, "NEW.amount > 0");
    trigger.name = "audit_new".into();
    trigger.rules = "NEW.amount >= 20".into();
    trigger.definition = "INSERT INTO audit VALUES ('new');".into();
    after.objects.options.sqlite_strict = true;
    after.objects.options.sqlite_without_rowid = true;
    let change = Req::ChangeTable {
        table: table.clone(),
        change: TableChange::Design(Box::new(DesignEdit {
            before: Some(before.clone()),
            after,
        })),
    };
    let error = block_on(browser.load(change.clone()).unwrap())
        .unwrap()
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("CHECK constraint failed"),
        "{error:#}"
    );
    assert_eq!(design().definition, before.definition);
    db.execute("UPDATE items SET amount=15", []).unwrap();
    assert!(matches!(browse(&browser, change), Reply::TableChanged));
    let result = design();
    assert!(
        result.definition.objects.options.sqlite_strict
            && result.definition.objects.options.sqlite_without_rowid
    );
    assert_eq!(result.definition.fields.len(), 3);
    assert_eq!(
        result.definition.objects.items(ItemGroup::Unique)[0].name,
        "uq_code_amount"
    );
    assert_eq!(
        result.definition.objects.items(ItemGroup::Check)[0].definition,
        "amount > 10"
    );
    assert_eq!(
        result.definition.objects.items(ItemGroup::Trigger)[0].name,
        "audit_new"
    );
    assert!(
        db.execute("INSERT INTO items VALUES (8, 'A', 15)", [])
            .is_err()
    );
    assert!(db.execute("UPDATE items SET amount=8", []).is_err());
    assert!(db.execute("UPDATE items SET amount='bad'", []).is_err());
    assert!(db.prepare("SELECT rowid FROM items").is_err());
    db.execute("UPDATE items SET amount=19", []).unwrap();
    db.execute("UPDATE items SET code='B'", []).unwrap();
    db.execute("UPDATE items SET amount=20", []).unwrap();
    let audit = || {
        db.prepare("SELECT message FROM audit ORDER BY rowid")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    assert_eq!(audit(), ["old", "new"]);

    let mut unsafe_body = result.definition.clone();
    unsafe_body.objects.items_mut(ItemGroup::Trigger)[0].definition =
        "INSERT INTO audit VALUES ('bad'); END; DROP TABLE audit; --".into();
    let denied = Req::ChangeTable {
        table: table.clone(),
        change: TableChange::Design(Box::new(DesignEdit {
            before: Some(result.clone()),
            after: unsafe_body,
        })),
    };
    assert!(block_on(browser.load(denied).unwrap()).unwrap().is_err());
    assert_eq!(design().definition, result.definition);
    assert_eq!(audit(), ["old", "new"]);
}

#[test]
fn sqlite_field_defaults_can_be_set_changed_and_cleared_without_replacing_existing_values() {
    use devkit::database::{DriverKind, catalog::design::FieldDesign};

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("field-defaults.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
         CREATE TABLE parent (id INTEGER PRIMARY KEY);
         CREATE TABLE sample (
             id INTEGER PRIMARY KEY,
             amount REAL CONSTRAINT amount_default DEFAULT -2.5e-3 CHECK (amount<100),
             label TEXT DEFAULT ('old'),
             data BLOB DEFAULT X'AB',
             parent_id INTEGER REFERENCES parent(id) ON DELETE SET DEFAULT DEFAULT 1
         );
         CREATE INDEX by_amount ON sample(amount);
         INSERT INTO parent VALUES (1);
         INSERT INTO sample(id) VALUES (7);",
    )
    .unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    let table = TableRef {
        database: "main".into(),
        schema: None,
        name: "sample".into(),
    };
    let load = || match browse(
        &browser,
        Req::Design {
            table: table.clone(),
        },
    ) {
        Reply::SqliteDesign { catalog, .. } => catalog.snapshot,
        _ => panic!("expected SQLite design"),
    };
    let before = load();
    let mut after = before.definition.clone();
    after.fields[1].sqlite_default = "abs(-2)".into();
    after.fields[2].sqlite_default.clear();
    after.fields[3].sqlite_default = "X'00FF'".into();
    after.fields[4].sqlite_default.clear();
    let mut created = FieldDesign::for_driver(DriverKind::Sqlite);
    created.name = "created_at".into();
    created.sqlite_default = "CURRENT_TIMESTAMP".into();
    created.not_null = true;
    let mut empty = FieldDesign::for_driver(DriverKind::Sqlite);
    empty.name = "empty_text".into();
    empty.sqlite_default = "''".into();
    after.fields.extend([created, empty]);
    let request = |after| Req::ChangeTable {
        table: table.clone(),
        change: TableChange::Design(Box::new(DesignEdit {
            before: Some(before.clone()),
            after,
        })),
    };
    let mut invalid = after.clone();
    invalid.fields[1].sqlite_default = "id + 1".into();
    let error = block_on(browser.load(request(invalid)).unwrap())
        .unwrap()
        .unwrap_err();
    assert!(format!("{error:#}").contains("not constant"), "{error:#}");
    assert_eq!(load().definition, before.definition);

    assert!(matches!(
        browse(&browser, request(after)),
        Reply::TableChanged
    ));
    let saved = load();
    assert_eq!(saved.definition.fields[1].sqlite_default, "abs(-2)");
    assert!(saved.definition.fields[2].sqlite_default.is_empty());
    assert!(saved.definition.fields[4].sqlite_default.is_empty());
    let ddl: String = db
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE name='sample'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(ddl.contains("amount_default") && ddl.contains("CHECK (amount<100)"));
    assert_eq!(
        db.query_row(
            "SELECT on_delete FROM pragma_foreign_key_list('sample')",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "SET DEFAULT"
    );

    let read = |id| {
        db.query_row(
            "SELECT amount, label, hex(data), parent_id, length(created_at), empty_text
         FROM sample INDEXED BY by_amount WHERE id=?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, f64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            },
        )
        .unwrap()
    };
    assert_eq!(
        read(7),
        (
            -0.0025,
            Some("old".into()),
            "AB".into(),
            Some(1),
            19,
            "".into()
        )
    );
    db.execute("INSERT INTO sample(id) VALUES(8)", []).unwrap();
    assert_eq!(read(8), (2.0, None, "00FF".into(), None, 19, "".into()));
}

#[test]
fn sqlite_generated_columns_collation_and_autoincrement_share_the_design_save() {
    use devkit::database::{DriverKind, catalog::design::FieldDesign};

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("generated.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items (
             id INTEGER,
             name TEXT COLLATE BINARY,
             size INT AS (length(name) + length(coalesce(obsolete, ''))),
             obsolete TEXT,
             CONSTRAINT stable_key PRIMARY KEY(id AUTOINCREMENT) ON CONFLICT FAIL
         );
         INSERT INTO items(id, name) VALUES (5, 'aaa'), (200, 'deleted');
         DELETE FROM items WHERE id=200;",
    )
    .unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    let table = TableRef {
        database: "main".into(),
        schema: None,
        name: "items".into(),
    };
    let load = || match browse(
        &browser,
        Req::Design {
            table: table.clone(),
        },
    ) {
        Reply::SqliteDesign { catalog, .. } => catalog.snapshot,
        _ => panic!("expected SQLite design"),
    };
    let save = |before, after| {
        block_on(
            browser
                .load(Req::ChangeTable {
                    table: table.clone(),
                    change: TableChange::Design(Box::new(DesignEdit {
                        before: Some(before),
                        after,
                    })),
                })
                .unwrap(),
        )
        .unwrap()
    };

    let before = load();
    assert!(before.definition.objects.options.sqlite_autoincrement);
    assert_eq!(
        before.definition.fields[2].generated.as_deref(),
        Some("length(name) + length(coalesce(obsolete, ''))")
    );
    assert!(before.definition.fields[2].sqlite_virtual);
    let mut after = before.definition.clone();
    after.fields[1].name = "label".into();
    after.fields[1].sqlite_collation = "NOCASE".into();
    after.fields[2].generated = Some("length(label) * 2".into());
    after.fields[2].sqlite_virtual = false;
    after.fields.remove(3);
    let mut generated = FieldDesign::for_driver(DriverKind::Sqlite);
    generated.name = "upper_label".into();
    generated.generated = Some("upper(label)".into());
    generated.sqlite_virtual = true;
    after.fields.push(generated);
    let mut index = DesignItem::new(ItemGroup::Index);
    index.name = "by_label".into();
    index.definition = "lower(label) DESC".into();
    after.objects.items_mut(ItemGroup::Index).push(index);
    save(before, after).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT id, size, upper_label FROM items WHERE label='AAA'",
            [],
            |row| Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?
            )),
        )
        .unwrap(),
        (5, 6, "AAA".into())
    );
    db.execute("INSERT INTO items(label) VALUES ('next')", [])
        .unwrap();
    assert_eq!(db.last_insert_rowid(), 201);
    let Reply::Names(tables) = browse(
        &browser,
        Req::SqliteDesignTables {
            object: Some((Kind::Index, "by_label".into())),
        },
    ) else {
        panic!("expected SQLite owner table")
    };
    assert_eq!(tables, ["items"]);

    let before = load();
    assert_eq!(before.definition.fields[1].sqlite_collation, "NOCASE");
    assert!(!before.definition.fields[2].sqlite_virtual);
    assert!(before.definition.fields[3].sqlite_virtual);
    let mut invalid = before.definition.clone();
    invalid.fields[1].sqlite_collation.clear();
    invalid.fields[2].generated = Some("random()".into());
    invalid.objects.options.sqlite_autoincrement = false;
    assert!(save(before.clone(), invalid).is_err());
    assert_eq!(load().definition, before.definition);
    let mut without_auto = before.definition.clone();
    without_auto.objects.options.sqlite_autoincrement = false;
    without_auto.fields[1].sqlite_collation.clear();
    save(before, without_auto).unwrap();
    let before = load();
    let Reply::Definition(restored_ddl) = browse(
        &browser,
        Req::SqliteDefinition {
            kind: Kind::Table,
            name: "items".into(),
        },
    ) else {
        panic!("expected SQLite table definition")
    };
    assert!(!before.definition.objects.options.sqlite_autoincrement);
    assert!(restored_ddl.contains("CONSTRAINT stable_key PRIMARY KEY"));
    assert!(restored_ddl.contains("ON CONFLICT FAIL"));
    assert!(before.definition.fields[1].sqlite_collation.is_empty());
    let mut with_auto = before.definition.clone();
    with_auto.objects.options.sqlite_autoincrement = true;
    save(before, with_auto).unwrap();
    assert!(load().definition.objects.options.sqlite_autoincrement);
}

#[test]
fn sqlite_excel_transfer_preserves_values_and_rolls_back_invalid_rows() {
    use devkit::database::catalog::transfer::{Format, Transfer};

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("excel.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        r"
        CREATE TABLE source (code INTEGER, label TEXT, payload BLOB, size AS (length(label)));
        CREATE TABLE target (code INTEGER, label TEXT, payload BLOB, size AS (length(label)));
        INSERT INTO source(code, label, payload) VALUES
            (9223372036854775807, '', X'ABCD'), (2, '=1+1', X''),
            (3, '\N', NULL), (NULL, NULL, NULL);
    ",
    )
    .unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    let transfer = |name: &str, transfer| {
        block_on(
            browser
                .load(Req::SqliteTransfer {
                    table: TableRef {
                        database: "main".into(),
                        schema: None,
                        name: name.into(),
                    },
                    transfer,
                })
                .unwrap(),
        )
        .unwrap()
    };
    let file = tmp.path().join("rows.xlsx");
    assert!(matches!(
        transfer(
            "source",
            Transfer::Export {
                path: file.clone(),
                format: Format::Xlsx,
            }
        )
        .unwrap(),
        Reply::SqliteExported
    ));
    assert!(matches!(
        transfer(
            "target",
            Transfer::Import {
                path: file,
                format: Format::Xlsx,
            }
        )
        .unwrap(),
        Reply::SqliteImported(4)
    ));
    let rows = |table: &str| {
        db.prepare(&format!(
            "SELECT code, label, payload, size FROM {table} ORDER BY rowid"
        ))
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, Option<i64>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<Vec<u8>>>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    assert_eq!(rows("target"), rows("source"));

    let file = tmp.path().join("invalid.xlsx");
    let mut workbook = rust_xlsxwriter::Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet.write_string(0, 0, "payload").unwrap();
    sheet.write_string(1, 0, "0x01").unwrap();
    sheet.write_string(2, 0, "invalid").unwrap();
    workbook.save(&file).unwrap();
    assert!(
        transfer(
            "target",
            Transfer::Import {
                path: file,
                format: Format::Xlsx
            }
        )
        .is_err()
    );
    assert_eq!(rows("target"), rows("source"));
}

#[test]
fn sqlite_rowid_edits_distinguish_identical_rows_and_reject_stale_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("rowid.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE events (rowid TEXT, label TEXT);
         INSERT INTO events VALUES ('app id', 'same'), ('app id', 'same');
         CREATE TABLE shadowed (RowId, _rowid_, OID);
         CREATE VIEW event_view AS SELECT * FROM events;",
    )
    .unwrap();
    let browser = Browser::new(config(&path), String::new()).unwrap();
    let table = |name: &str| TableRef {
        database: "main".into(),
        schema: None,
        name: name.into(),
    };
    let read = |name: &str| match browse(
        &browser,
        Req::Data {
            table: table(name),
            page: 0,
        },
    ) {
        Reply::Data {
            result, editing, ..
        } => (result, editing),
        _ => panic!("expected SQLite rows"),
    };
    let (result, info) = read("events");
    assert_eq!(info.hidden_columns, 1);
    assert_eq!(info.primary_key, [2]);
    assert_eq!(result.columns, ["rowid", "label", "_rowid_"]);
    assert_eq!(result.rows[0][..2], result.rows[1][..2]);
    assert_eq!(result.rows[0][2].text(), "1");
    let commit = |changes| {
        browse(
            &browser,
            Req::Commit {
                table: table("events"),
                columns: result.columns.clone(),
                changes,
            },
        )
    };
    let original = result.rows[1].clone();
    let mut values: Vec<_> = original.iter().cloned().map(EditValue::Value).collect();
    values[1] = EditValue::Value(Cell::Text("updated".into()));
    assert!(matches!(
        commit(vec![RowChange::Update { original, values }]),
        Reply::Commit(CommitOutcome::Committed { rows: 1 })
    ));
    assert_eq!(read("events").0.rows[1][1].text(), "updated");

    db.execute("UPDATE events SET label='external' WHERE _rowid_=2", [])
        .unwrap();
    assert!(matches!(
        commit(vec![
            RowChange::Delete {
                original: result.rows[0].clone()
            },
            RowChange::Delete {
                original: result.rows[1].clone()
            }
        ]),
        Reply::Commit(CommitOutcome::Rejected { .. })
    ));
    assert_eq!(read("events").0.rows.len(), 2);
    assert!(matches!(
        commit(vec![RowChange::Delete {
            original: result.rows[0].clone()
        }]),
        Reply::Commit(CommitOutcome::Committed { rows: 1 })
    ));
    assert_eq!(read("events").0.rows[0][1].text(), "external");
    assert!(read("shadowed").1.primary_key.is_empty());
    assert!(read("event_view").1.read_only_reason.is_some());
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
    let profile = config(&path);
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
    let profile = config(&path);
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
