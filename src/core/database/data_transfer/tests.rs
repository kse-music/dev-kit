use super::*;
use crate::database::SqliteConfig;
use rusqlite::Connection;
use tempfile::TempDir;

fn endpoint(dir: &TempDir, name: &str) -> Endpoint {
    Endpoint {
        config: ConnectionConfig::Sqlite(SqliteConfig {
            path: dir.path().join(name),
        }),
        password: String::new(),
        schema: None,
    }
}
fn mapping(source: &str, target: &str, action: Action) -> Mapping {
    Mapping {
        source: source.into(),
        target: target.into(),
        action,
    }
}
fn fixture() -> (TempDir, Transfer, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let db = Connection::open(dir.path().join("source")).unwrap();
    db.execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY AUTOINCREMENT,note TEXT NOT NULL, payload BLOB, n INT GENERATED ALWAYS AS (length(note)) STORED);
         CREATE UNIQUE INDEX ix_items ON items(note);
         INSERT INTO items(note,payload) VALUES('hello;''world',X'00ff'),('中文'||char(0)||'tail',NULL),('removed',NULL);
         DELETE FROM items WHERE id=3;
         CREATE TABLE refs(item_id REFERENCES items(id));
         INSERT INTO refs VALUES(2);
         CREATE TRIGGER item_change AFTER INSERT ON items BEGIN UPDATE items SET note=upper(note) WHERE id=NEW.id; END;").unwrap();
    let target = Connection::open(dir.path().join("target")).unwrap();
    let transfer = Transfer {
        source: endpoint(&dir, "source"),
        destination: Destination::Database(endpoint(&dir, "target")),
        tables: vec![
            mapping("items", "moved \"table", Action::Create),
            mapping("refs", "refs", Action::Create),
        ],
        options: Options {
            triggers: true,
            ..Options::default()
        },
    };
    (dir, transfer, target)
}
fn assert_copy(db: &Connection) {
    let (note, blob, n): (String, Vec<u8>, i64) = db
        .query_row(
            "SELECT note,payload,n FROM [moved \"table] WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((note.as_str(), blob, n), ("hello;'world", vec![0, 255], 12));
    let row: (String, bool) = db
        .query_row(
            "SELECT hex(note),payload IS NULL FROM [moved \"table] WHERE id=2",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, (hex::encode_upper("中文\0tail"), true));
    assert_eq!(
        db.query_row(
            "SELECT \"table\" FROM pragma_foreign_key_list('refs')",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "moved \"table"
    );
    db.execute("INSERT INTO [moved \"table](note) VALUES('after')", [])
        .unwrap();
    assert_eq!(
        db.query_row("SELECT note FROM [moved \"table] WHERE id=4", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "AFTER"
    );
    assert!(
        db.execute("INSERT INTO [moved \"table](note) VALUES('AFTER')", [])
            .is_err()
    );
}
#[test]
fn copies_structure_and_rows_with_mapping_and_dependencies() {
    let (_dir, t, target) = fixture();
    let mut count = 0;
    t.run(&false.into(), |p| {
        if let Progress::Written(_, rows) = p {
            count += rows
        }
    })
    .unwrap();
    assert_eq!(count, 3);
    assert_copy(&target);
}
#[test]
fn file_is_restorable_and_failure_preserves_existing_file() {
    let (dir, mut t, target) = fixture();
    let path = dir.path().join("out.sql");
    t.destination = Destination::File(path.clone(), Encoding::Utf8);
    t.run(&false.into(), |_| {}).unwrap();
    let raw = std::fs::read_to_string(&path).unwrap();
    target.execute_batch(&raw).unwrap();
    assert_copy(&target);
    t.tables[1].source = "missing".into();
    assert!(t.run(&false.into(), |_| {}).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), raw);
}
#[test]
fn rechecks_conflicts_and_requires_explicit_replacement() {
    let (_dir, mut t, target) = fixture();
    target
        .execute_batch("CREATE TABLE refs(x); INSERT INTO refs VALUES(123)")
        .unwrap();
    assert!(t.run(&false.into(), |_| {}).is_err());
    t.tables[1].action = Action::Skip;
    t.run(&false.into(), |_| {}).unwrap();
    assert_eq!(
        target
            .query_row("SELECT x FROM refs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        123
    );
    t.tables[0].action = Action::Skip;
    t.tables[1].action = Action::Replace;
    t.run(&false.into(), |_| {}).unwrap();
    assert_eq!(
        target
            .query_row("SELECT item_id FROM refs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
}
#[test]
fn rebuilding_sqlite_does_not_cascade_to_unselected_tables() {
    let (dir, mut t, target) = fixture();
    target
        .execute_batch(
            "CREATE TABLE parent(id INTEGER PRIMARY KEY);
         INSERT INTO parent VALUES(1);
         CREATE TABLE child(ref INTEGER REFERENCES parent(id) ON DELETE CASCADE);
         INSERT INTO child VALUES(1);",
        )
        .unwrap();
    t.tables = vec![mapping("items", "parent", Action::Replace)];
    t.options.transaction = false;
    t.run(&false.into(), |_| {}).unwrap();
    assert_eq!(
        target
            .query_row("SELECT ref FROM child", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    target.execute_batch("UPDATE child SET ref=2").unwrap();
    let db = Connection::open(dir.path().join("source")).unwrap();
    db.execute_batch("DELETE FROM refs; DELETE FROM items WHERE id=2")
        .unwrap();
    assert!(t.run(&false.into(), |_| {}).is_err());
    assert_eq!(
        target
            .query_row(
                "SELECT ref FROM child JOIN parent ON parent.id=child.ref",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
}
#[test]
fn cancellation_and_failure_roll_back_rebuilds() {
    let (_dir, mut t, target) = fixture();
    target
        .execute_batch(
            "CREATE TABLE [moved \"table](original); INSERT INTO [moved \"table] VALUES(76)",
        )
        .unwrap();
    t.tables[0].action = Action::Replace;
    let cancel = AtomicBool::new(false);
    assert!(
        t.run(&cancel, |p| if matches!(p, Progress::Written(0, _)) {
            cancel.store(true, Ordering::Relaxed)
        })
        .is_err()
    );
    target
        .execute_batch("CREATE TABLE log(msg); CREATE INDEX ix_items ON log(msg)")
        .unwrap();
    assert!(t.run(&false.into(), |_| {}).is_err());
    assert_eq!(
        target
            .query_row("SELECT original FROM [moved \"table]", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        76
    );
}
#[test]
fn rejects_same_database_duplicate_names_and_source_as_file() {
    let (dir, mut t, _) = fixture();
    t.destination = Destination::Database(endpoint(&dir, "source"));
    assert!(t.run(&false.into(), |_| {}).is_err());
    t.destination = Destination::File(dir.path().join("source"), Encoding::Utf8);
    assert!(t.run(&false.into(), |_| {}).is_err());
    t.tables[0].target = "REFS".into();
    assert!(check_names(DriverKind::Sqlite, &t.tables).is_err());
}

#[test]
fn missing_foreign_table_rolls_back_and_invalid_encoding_preserves_existing_output() {
    let (dir, mut t, target) = fixture();
    t.tables.remove(0);
    assert!(t.run(&false.into(), |_| {}).is_err());
    assert!(target.prepare("SELECT * FROM refs").is_err());
    let db = Connection::open(dir.path().join("source")).unwrap();
    db.execute_batch(
        "CREATE TABLE text_test(value TEXT); INSERT INTO text_test VALUES(char(128512))",
    )
    .unwrap();
    let script = dir.path().join("test.sql");
    std::fs::write(&script, "previous").unwrap();
    t.tables = vec![mapping("text_test", "test", Action::Create)];
    t.destination = Destination::File(script.clone(), Encoding::Gbk);
    assert!(t.run(&false.into(), |_| {}).is_err());
    assert_eq!(std::fs::read_to_string(script).unwrap(), "previous");
}
