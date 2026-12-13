use super::{CommitOutcome, DriverKind, EditMetadata, ResultSet, TableEdits, WriteTarget};
use devkit::database::{Cell, catalog::edit::EditColumn};

fn sample_page() -> (ResultSet, EditMetadata) {
    let data = ResultSet {
        columns: vec!["id".into(), "note".into()],
        rows: vec![
            vec![Cell::Text("1".into()), Cell::Text("one".into())],
            vec![Cell::Text("2".into()), Cell::Text("two".into())],
        ],
        row_count: 2,
        ..Default::default()
    };
    let metadata = EditMetadata {
        columns: data
            .columns
            .iter()
            .map(|name| EditColumn {
                name: name.clone(),
                binary: false,
                generated: false,
                json_type: None,
            })
            .collect(),
        primary_key: vec![0],
        ..Default::default()
    };
    (data, metadata)
}

fn staged_page() -> TableEdits {
    let (data, metadata) = sample_page();
    let mut edits = TableEdits::default();
    edits
        .load_page(DriverKind::Sqlite, data, 3, false, metadata, false)
        .unwrap();
    let draft = edits.draft_mut().unwrap();
    assert!(draft.stage_sql_cell(0, 1, Cell::Text("changed".into())));
    assert!(draft.toggle_delete(1));
    edits
}

#[test]
fn unsent_and_rejected_batches_preserve_edits_for_an_explicit_retry() {
    let mut edits = staged_page();
    assert!(
        edits
            .submit(WriteTarget::Batch, |_| -> anyhow::Result<()> {
                anyhow::bail!("offline")
            })
            .is_err()
    );
    assert!(!edits.submitting() && !edits.can_start_transaction());
    let mut sends = 0;
    let mut send = |draft: &super::TableDraft| {
        sends += 1;
        assert_eq!(draft.marks(), [2, 3]);
        Ok(())
    };
    edits.submit(WriteTarget::Batch, &mut send).unwrap();
    assert!(edits.submitting());
    assert!(edits.submit(WriteTarget::Batch, &mut send).is_err());
    edits.revert();
    assert!(edits.finish_write(&CommitOutcome::Rejected {
        message: "conflict".into()
    }));
    assert!(!edits.uncertain() && edits.pending());
    edits.submit(WriteTarget::Batch, &mut send).unwrap();
    assert_eq!(sends, 2);
    assert!(edits.finish_write(&CommitOutcome::Committed { rows: 2 }));
    assert!(!edits.pending() && !edits.submitting());
    assert!(edits.draft.is_none() && edits.data.is_none());
}

#[test]
fn unknown_and_partial_writes_block_resubmission_until_local_discard() {
    for outcome in [
        CommitOutcome::Unknown {
            message: "lost reply".into(),
        },
        CommitOutcome::Partial {
            rows: 1,
            message: "partial".into(),
        },
    ] {
        let mut edits = staged_page();
        edits.submit(WriteTarget::Batch, |_| Ok(())).unwrap();
        assert!(edits.finish_write(&outcome));
        assert!(edits.draft_mut().is_none());
        assert!(!edits.finish_write(&CommitOutcome::Committed { rows: 2 }));
        assert!(edits.uncertain() && edits.pending() && !edits.submitting());
        for target in [WriteTarget::Batch, WriteTarget::Record(Some(0))] {
            assert!(
                edits
                    .submit(target, |_| -> anyhow::Result<()> { panic!("replayed") })
                    .is_err()
            );
        }
        assert_eq!(edits.draft.as_ref().unwrap().marks(), [2, 3]);
        edits.revert();
        assert!(!edits.pending() && !edits.uncertain());
        assert!(edits.can_start_transaction());
        assert_eq!(
            edits.draft.as_ref().unwrap().display().rows,
            sample_page().0.rows
        );
    }
}

#[test]
fn record_write_preserves_other_edits_across_failed_and_successful_refreshes() {
    let mut edits = staged_page();
    edits
        .submit(WriteTarget::Record(Some(1)), |_| Ok(()))
        .unwrap();
    assert!(edits.finish_write(&CommitOutcome::Committed { rows: 1 }));
    let (mut data, mut metadata) = sample_page();
    data.rows.pop();
    data.row_count = 1;
    metadata.columns[1].name = "renamed".into();
    assert!(
        edits
            .load_page(DriverKind::Sqlite, data, 0, false, metadata, true)
            .is_err()
    );
    let (previous, page, _) = edits.data.as_ref().unwrap();
    assert_eq!((*page, previous.row_count), (3, 1));
    assert_eq!(edits.draft.as_ref().unwrap().marks(), [2]);

    let (mut data, metadata) = sample_page();
    data.rows[1][0] = Cell::Text("3".into());
    data.rows.swap(0, 1);
    edits
        .load_page(DriverKind::Sqlite, data, 3, false, metadata, true)
        .unwrap();
    let draft = edits.draft.as_ref().unwrap();
    assert_eq!(draft.marks(), [0, 2]);
    assert_eq!(draft.display().rows[1][1].text(), "changed");
}

#[test]
fn local_revert_keeps_the_transaction_open_until_explicit_rollback() {
    use devkit::database::{ConnectionConfig, SqliteConfig, catalog::TableRef};
    use futures::executor::block_on;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollback.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch(
            "CREATE TABLE items (id INTEGER PRIMARY KEY, note TEXT);
         INSERT INTO items VALUES (1, 'one'), (2, 'two');",
        )
        .unwrap();

    let mut edits = TableEdits::default();
    let (data, metadata) = sample_page();
    edits
        .load_page(DriverKind::Sqlite, data, 0, false, metadata, false)
        .unwrap();
    let ready = edits
        .start_transaction(
            ConnectionConfig::Sqlite(SqliteConfig { path }),
            String::new(),
            TableRef {
                database: "main".into(),
                schema: None,
                name: "items".into(),
            },
        )
        .unwrap();
    assert!(edits.submitting() && edits.draft_mut().is_none());
    block_on(ready).unwrap().unwrap();
    edits.transaction_started(true);
    assert!(edits.draft_mut().unwrap().toggle_delete(0));
    edits.revert();
    assert!(edits.transaction().is_some() && !edits.pending());
    assert!(!edits.can_start_transaction());
    assert!(
        edits
            .draft_mut()
            .unwrap()
            .stage_sql_cell(1, 1, Cell::Text("pending".into()))
    );
    assert!(edits.submit(WriteTarget::Batch, |_| Ok(())).is_err());

    let response = edits.finish_transaction(false).unwrap();
    assert!(edits.submitting() && edits.draft_mut().is_none());
    assert!(edits.finish_transaction(true).is_err());
    let outcome = block_on(response).unwrap();
    assert!(matches!(outcome, CommitOutcome::Committed { rows: 0 }));
    assert!(edits.finish_write(&outcome));
    assert!(!edits.submitting() && !edits.pending() && edits.transaction().is_none());
    let unchanged: i64 = fixture
        .query_row(
            "SELECT count(*) FROM items WHERE (id=1 AND note='one') OR (id=2 AND note='two')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unchanged, 2);
}
