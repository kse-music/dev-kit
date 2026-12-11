use super::*;

fn table() -> TableRef {
    TableRef {
        database: "demo".into(),
        schema: None,
        name: "items".into(),
    }
}

fn snapshot() -> DesignSnapshot {
    DesignSnapshot {
        definition: TableDefinition {
            fields: vec![FieldDesign {
                name: "id".into(),
                source: Some(0),
                key: Some(1),
                not_null: true,
                ..FieldDesign::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn mysql_primary_key_direction_round_trips_and_only_replaces_the_key() {
    let mut before = snapshot();
    let f = fields(ResultSet {
        columns: [
            "name",
            "type",
            "nullable",
            "expression",
            "ordinal",
            "comment",
            "primary_key_order",
        ]
        .map(String::from)
        .into(),
        rows: vec![
            ["id", "int", "NO", "", "1", "", "D"]
                .map(|v| Cell::Text(v.into()))
                .into(),
        ],
        ..Default::default()
    });
    assert!(f[0].key_descending);
    before.definition.fields = f;
    let mut edit = DesignEdit {
        after: before.definition.clone(),
        before: Some(before),
    };
    assert!(edit.sql(&table(), DriverKind::Mysql).unwrap().is_empty());
    edit.after.fields[0].key_descending = false;
    let sql = edit.sql(&table(), DriverKind::Mysql).unwrap().join(";");
    assert!(
        sql.contains("DROP PRIMARY KEY") && sql.contains("ADD PRIMARY KEY (`id`)"),
        "{sql}"
    );
    assert!(!sql.contains("CHANGE COLUMN"));
}

#[test]
fn mysql_trigger_insert_and_reorder_resume_in_draft_order_after_a_failed_create() {
    let group = ItemGroup::Trigger;
    let mut before = snapshot();
    for name in ["a", "b", "c"] {
        before
            .definition
            .objects
            .items_mut(group)
            .push(DesignItem::existing(
                name.into(),
                "BEFORE INSERT",
                "SET NEW.id = 1",
                "",
            ));
    }
    before.trigger_context.insert(
        "b".into(),
        objects::TriggerContext {
            definer: "fixture@localhost".into(),
            mode: "ANSI_QUOTES".into(),
            ..Default::default()
        },
    );
    let mut edit = DesignEdit {
        after: before.definition.clone(),
        before: Some(before.clone()),
    };
    let items = edit.after.objects.items_mut(group);
    items.swap(1, 2);
    let mut inserted = items[0].detached();
    inserted.name = "first".into();
    items.insert(0, inserted);
    let sql = edit.sql(&table(), DriverKind::Mysql).unwrap();
    assert!(sql[0].contains("TRIGGER `demo`.`first`") && sql[0].contains("PRECEDES `a`"));
    assert_eq!(sql[1], "DROP TRIGGER `demo`.`b`");
    assert!(
        sql.iter()
            .any(|s| s.contains("DEFINER=`fixture`@`localhost` TRIGGER `demo`.`b`"))
    );
    assert!(!sql.iter().any(|s| s.contains("DROP TRIGGER `demo`.`c`")));

    // 'first' was created, 'b' was dropped, and recreating it failed.
    let mut current = DesignCatalog { snapshot: before };
    let actual = current.snapshot.definition.objects.items_mut(group);
    actual.remove(1);
    let mut first = edit.after.objects.items(group)[0].clone();
    first.original = Some(first.name.clone());
    actual.insert(0, first);
    current.snapshot.trigger_context.remove("b");
    let after = objects::remaining_triggers(&edit, &current, &["first"].into());
    assert_eq!(
        after
            .objects
            .items(group)
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>(),
        ["first", "a", "c", "b"]
    );
    let retry = DesignEdit {
        before: Some(current.snapshot),
        after,
    }
    .sql(&table(), DriverKind::Mysql)
    .unwrap();
    assert!(
        retry
            .iter()
            .any(|s| s.contains("DEFINER=`fixture`@`localhost` TRIGGER `demo`.`b`"))
    );
    assert!(
        !retry
            .iter()
            .any(|s| s.starts_with("DROP") || s.contains("`first`"))
    );
}
