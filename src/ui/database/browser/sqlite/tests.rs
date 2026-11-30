use super::{ConnectionConfig, DriverKind, Node, Object, Section, TableRef, Tool};
use crate::ui::{IndexPath, SelectEvent};
use crate::ui::{
    database::test_support::{
        check_disabled_item, choose_connection_menu, choose_tree_menu, save_named_query,
    },
    test_support::Harness,
};
use gpui_kit::{AppContext, TestAppContext, px, test::TestWindowExt};

#[gpui_kit::test]
fn sqlite_filter_panel_and_file_wizards_apply_only_on_confirmation(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use crate::ui::database::test_support::{
        choose_transfer_format, finish_transfer, review_transfer_import, save_transfer_export,
    };
    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("view-workflows.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch(
            "CREATE TABLE sample (id INTEGER PRIMARY KEY, label TEXT, note TEXT);
        INSERT INTO sample VALUES (1,'alpha',NULL),(2,'beta',''),(3,'gamma','third');",
        )
        .unwrap();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "view-workflows".into(),
                name: "表数据流程验收".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig {
                    path,
                    read_only: false,
                }),
            },
            w,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let database = h.update(cx, |wb, _, _| {
        Node::find(
            &wb.database.connections[0].browse.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, database, "打开数据库");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    let ids = |cx: &mut TestAppContext| {
        h.update(cx, |wb, _, cx| {
            wb.active_database_table_mut()
                .unwrap()
                .grid
                .read(cx)
                .delegate()
                .data
                .rows
                .iter()
                .map(|row| row[0].text())
                .collect::<Vec<_>>()
        })
    };
    let type_text = |cx: &mut TestAppContext, value: &str| {
        cx.update_window(h.window.into(), |_, w, cx| {
            w.press("ctrl-a", cx);
            w.input(value, cx);
        })
        .unwrap();
        h.settle(cx);
    };
    h.click(cx, "database-table-find");
    h.update(cx, |_, w, _| {
        let heading = w.find("table-filter-heading").bounds();
        let title = w.find("table-filter-title").bounds();
        let mode = w.within("table-filter-mode").find(1usize).bounds();
        let criteria = w.find("table-filter-criteria").bounds();
        let sort = w.find("table-filter-sort-row").bounds();
        let sort_title = w.find("table-filter-sort-title").bounds();
        let sort_add = w.find("table-sort-add").bounds();
        let actions = w.find("table-filter-actions").bounds();
        assert!(mode.left() > title.right());
        assert!((mode.center().y - title.center().y).abs() <= px(2.));
        assert!(heading.bottom() <= criteria.top());
        assert!(criteria.bottom() <= sort.top() && sort.bottom() <= actions.top());
        assert!(sort_add.left() >= sort_title.right());
        assert!((sort_add.center().y - sort_title.center().y).abs() <= px(2.));
        assert!(w.try_find("table-filter-edited").is_none());
    });
    h.click(cx, "mysql-add-filter");
    h.update(cx, |_, w, _| {
        let field = w.find(("mysql-filter-column", 0usize)).bounds();
        let operator = w.find(("mysql-filter-op", 0usize)).bounds();
        let value = w.find(("mysql-filter-value", 0usize)).bounds();
        let add = w.find("mysql-add-filter").bounds();
        assert!(field.right() <= operator.left());
        assert!(operator.right() <= value.left() && value.right() <= add.left());
        assert!(value.size.width < px(120.));
        assert!((field.center().y - add.center().y).abs() <= px(2.));
        assert!(w.find("table-filter-edited").visible());
    });
    h.click(cx, ("mysql-filter-value", 0usize));
    type_text(cx, "1");
    h.click(cx, "mysql-add-filter");
    h.click(cx, ("mysql-filter-value", 1usize));
    type_text(cx, "2");
    h.click(cx, "table-filter-join");
    h.click(cx, "table-sort-add");
    h.click(cx, ("table-sort-direction", 0usize));
    h.click(cx, "table-sort-add");
    assert_eq!(ids(cx), ["1", "2", "3"]);
    h.click(cx, "table-filter-apply");
    assert_eq!(ids(cx), ["2", "1"]);
    h.update(cx, |_, w, _| {
        assert!(w.try_find("table-filter-edited").is_none())
    });
    cx.update_window(h.window.into(), |_, w, cx| {
        w.within("table-filter-mode").click(1usize, cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, w, _| {
        let title = w.find("table-filter-sort-title").bounds();
        let editor = w.find("table-sql-sort-text").bounds();
        assert!(editor.left() >= title.right());
        assert!((editor.center().y - title.center().y).abs() <= px(2.));
    });
    h.click(cx, "table-sql-filter-text");
    type_text(cx, "label = 'beta'; DELETE FROM sample");
    h.click(cx, "table-filter-apply");
    assert_eq!(ids(cx), ["2", "1"]);
    h.update(cx, |wb, _, _| {
        assert!(
            wb.active_database_table_mut()
                .unwrap()
                .error
                .as_deref()
                .unwrap()
                .contains("不支持")
        );
    });
    h.click(cx, "table-sql-filter-text");
    type_text(cx, "label = 'beta' AND id > 1");
    h.click(cx, "table-filter-apply");
    assert_eq!(ids(cx), ["2"]);

    h.click(cx, "database-table-export");
    h.click(cx, "transfer-scope-page");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    let page = h.directory.path().join("filtered.csv");
    h.save_to(cx, &page);
    assert!(!page.exists());
    h.click(cx, "transfer-next");
    h.click(cx, "transfer-headings");
    finish_transfer(&h, cx);
    assert_eq!(std::fs::read_to_string(page).unwrap(), "2,beta,\r\n");

    h.click(cx, "database-table-export");
    choose_transfer_format(&h, cx, "pg-transfer-tsv");
    let full = h.directory.path().join("all.tsv");
    save_transfer_export(&h, cx, &full);
    assert!(
        std::fs::read_to_string(full)
            .unwrap()
            .contains("1\talpha\t\\N\r\n")
    );

    let input = h.directory.path().join("incoming.csv");
    std::fs::write(&input, "label,id,note\r\nnew row,4,\\N\r\n").unwrap();
    h.click(cx, "database-table-import");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    review_transfer_import(&h, cx, &input);
    let count = || {
        fixture
            .query_row("SELECT COUNT(*) FROM sample", [], |row| {
                row.get::<_, i32>(0)
            })
            .unwrap()
    };
    assert_eq!(count(), 3);
    h.click(cx, "transfer-close");
    assert_eq!(count(), 3);
    h.click(cx, "database-table-import");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    review_transfer_import(&h, cx, &input);
    finish_transfer(&h, cx);
    assert_eq!(count(), 4);
    assert_eq!(
        fixture
            .query_row("SELECT label, note FROM sample WHERE id=4", [], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .unwrap(),
        ("new row".into(), None)
    );

    std::fs::write(
        &input,
        "id,label\r\n5,should roll back\r\n4,duplicate key\r\n",
    )
    .unwrap();
    h.click(cx, "database-table-import");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    review_transfer_import(&h, cx, &input);
    finish_transfer(&h, cx);
    assert_eq!(count(), 4);
    h.update(cx, |wb, _, _| {
        assert!(
            wb.status_error && wb.status.contains("回滚"),
            "{}",
            wb.status
        )
    });
}

#[gpui_kit::test]
fn table_toolbar_and_grid_menus_act_on_the_clicked_data(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use gpui_kit::{ClipboardItem, point, px};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("table-operations.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch(
            "CREATE TABLE sample(id INTEGER PRIMARY KEY, label TEXT, payload BLOB);
         INSERT INTO sample VALUES (1, 'first', X'00FF'), (2, 'O''Brien', X'0010');",
        )
        .unwrap();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "grid-fixture".into(),
                name: "数据操作测试".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig {
                    path,
                    read_only: false,
                }),
            },
            w,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let database = h.update(cx, |wb, _, _| {
        Node::find(
            &wb.database.connections[0].browse.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, database, "打开数据库");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    h.update(cx, |_, w, _| {
        assert!(w.try_find("mysql-add-filter").is_none());
        let start = w.find("database-row-add").bounds();
        let mut previous = start.left();
        for (id, label, disabled) in [
            ("database-row-add", "新增行", false),
            ("database-row-delete", "删除行", true),
            ("database-table-submit", "提交", true),
            ("database-table-revert", "撤销暂存", true),
            ("database-table-refresh", "刷新", false),
            ("database-table-copy-cell", "复制单元格", true),
            ("database-table-copy", "复制本页", false),
        ] {
            let button = w.find(id);
            let bounds = button.bounds();
            assert!(button.visible(), "{label}");
            assert_eq!(button.label(), Some(label));
            assert!(button.description().unwrap().starts_with(label));
            assert_eq!(button.disabled().unwrap_or(false), disabled);
            assert_eq!(bounds.size.width, start.size.height);
            assert_eq!(bounds.center().y, start.center().y);
            assert!(bounds.left() >= previous);
            previous = bounds.right();
        }
    });
    h.click(cx, "database-table-copy");
    cx.update(|cx| {
        let copied = cx.read_from_clipboard().unwrap().text().unwrap();
        assert!(copied.starts_with("id\tlabel\tpayload"));
        assert!(copied.contains("first") && copied.contains("O'Brien"));
    });
    h.click(cx, ("mysql-grid-cell", 4usize));
    h.update(cx, |_, w, _| {
        assert_ne!(w.find("database-row-delete").disabled(), Some(true));
        assert_ne!(w.find("database-table-copy-cell").disabled(), Some(true));
    });
    h.click(cx, "database-row-delete");
    h.click(cx, ("mysql-grid-cell", 4usize));
    h.update(cx, |_, w, _| {
        assert_eq!(w.find("database-row-delete").label(), Some("恢复行"));
        assert_ne!(w.find("database-table-submit").disabled(), Some(true));
        assert_ne!(w.find("database-table-revert").disabled(), Some(true));
        assert_eq!(w.find("database-table-refresh").disabled(), Some(true));
    });
    h.click(cx, "database-row-delete");
    h.update(cx, |_, w, _| {
        assert_eq!(w.find("database-table-submit").disabled(), Some(true));
        assert_ne!(w.find("database-table-refresh").disabled(), Some(true));
    });
    h.click(cx, "database-table-find");
    h.update(cx, |_, w, _| assert!(w.find("mysql-add-filter").visible()));
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 4usize), "显示/隐藏筛选及排序");
    h.update(cx, |_, w, _| {
        assert!(w.try_find("mysql-add-filter").is_none())
    });

    h.click(cx, "database-table-columns");
    cx.update_window(h.window.into(), |_, w, cx| {
        let entry = w.within("popup-menu").find_by_label("显示列");
        w.within("popup-menu")
            .click(entry.path().last().unwrap().clone(), cx);
        w.press("down", cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |wb, w, cx| {
        let grid = wb.active_database_table_mut().unwrap().grid.read(cx);
        assert_eq!(
            grid.delegate().visible_columns.as_deref(),
            Some(&[0, 2][..])
        );
        assert!(w.try_find(("mysql-grid-cell", 4usize)).is_none());
    });
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 5usize), "保存数据为…");
    let output = h.directory.path().join("cell.bin");
    h.save_to(cx, &output);
    assert_eq!(std::fs::read(output).unwrap(), [0, 16]);

    h.click(cx, ("mysql-grid-cell", 0usize));
    cx.update_window(h.window.into(), |_, w, cx| {
        w.right_click(("database-grid-row-menu", 1usize), cx);
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, w, cx| {
        let entry = w.within("popup-menu").find_by_label("复制为");
        w.within("popup-menu")
            .click(entry.path().last().unwrap().clone(), cx);
        w.press("down", cx);
        w.press("enter", cx);
    })
    .unwrap();
    let sql = cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap());
    assert!(
        sql.contains("O''Brien") && sql.ends_with("WHERE \"id\" = '2';"),
        "{sql}"
    );

    choose_tree_menu(&h, cx, ("database-grid-row-menu", 1usize), "删除记录");
    h.update(cx, |wb, _, _| {
        let draft = wb
            .active_database_table_mut()
            .unwrap()
            .draft
            .as_ref()
            .unwrap();
        assert_eq!(draft.marks(), [0, 3]);
    });
    assert_eq!(
        fixture
            .query_row("SELECT COUNT(*) FROM sample", [], |row| row
                .get::<_, i32>(0))
            .unwrap(),
        2
    );
    h.click(cx, "database-table-revert");
    h.click(cx, "database-table-columns");
    cx.update_window(h.window.into(), |_, w, cx| {
        let entry = w.within("popup-menu").find_by_label("显示列");
        w.within("popup-menu")
            .click(entry.path().last().unwrap().clone(), cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("替换".into())));
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 4usize), "粘贴");
    h.update(cx, |wb, _, cx| {
        let grid = wb.active_database_table_mut().unwrap().grid.read(cx);
        assert_eq!(grid.delegate().data.rows[1][1].text(), "替换");
    });
    assert_eq!(
        fixture
            .query_row("SELECT label FROM sample WHERE id=2", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "O'Brien"
    );
    h.click(cx, "database-table-revert");
    h.click(cx, "database-table-transaction-start");
    h.update(cx, |wb, w, _| {
        assert!(
            wb.active_database_table_mut()
                .unwrap()
                .transaction
                .is_some()
        );
        assert!(w.find("database-table-transaction-commit").visible());
    });
    choose_tree_menu(&h, cx, ("database-grid-row-menu", 0usize), "复制");
    choose_tree_menu(&h, cx, ("database-grid-row-menu", 1usize), "粘贴整行");
    h.update(cx, |wb, _, cx| {
        let grid = wb.active_database_table_mut().unwrap().grid.read(cx);
        assert_eq!(
            grid.delegate().data.rows[1],
            [
                devkit::database::Cell::Text("2".into()),
                devkit::database::Cell::Text("first".into()),
                devkit::database::Cell::Binary(vec![0, 255]),
            ]
        );
    });
    assert_eq!(
        fixture
            .query_row("SELECT label FROM sample WHERE id=2", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "O'Brien"
    );
    h.click(cx, "database-table-transaction-rollback");
    h.answer_confirmation(cx, "回滚事务");
    h.settle(cx);
    h.update(cx, |wb, _, cx| {
        let table = wb.active_database_table_mut().unwrap();
        assert!(table.transaction.is_none());
        assert_eq!(
            table.grid.read(cx).delegate().data.rows[1][1].text(),
            "O'Brien"
        );
    });

    h.click(cx, "database-table-transaction-start");
    cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(
            "2\t\"more\tdata\"\t0x8010\r\ninvalid\trow".into(),
        ))
    });
    choose_tree_menu(&h, cx, ("database-grid-row-menu", 1usize), "粘贴整行");
    h.update(cx, |wb, _, cx| {
        let table = wb.active_database_table_mut().unwrap();
        assert!(table.error.as_deref().unwrap().contains("第 2 行"));
        assert_eq!(
            table.grid.read(cx).delegate().data.rows[1][1].text(),
            "O'Brien"
        );
    });
    cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(
            "3\t\"more\tdata\"\t0x8010".into(),
        ))
    });
    choose_tree_menu(&h, cx, ("database-grid-row-menu", 1usize), "粘贴为新记录");
    h.click(cx, "database-table-transaction-commit");
    assert_eq!(
        fixture
            .query_row("SELECT label, payload FROM sample WHERE id=3", [], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .unwrap(),
        ("more\tdata".into(), vec![128, 16])
    );

    let width = |cx: &mut TestAppContext| {
        h.update(cx, |wb, _, cx| {
            wb.active_database_table_mut()
                .unwrap()
                .grid
                .read(cx)
                .col_width(1)
                .unwrap()
        })
    };
    let drag = |cx: &mut TestAppContext, amount| {
        cx.update_window(h.window.into(), |_, w, cx| {
            let header = w.find(("col-header", 1usize)).bounds();
            let edge = point(header.right() - px(2.), header.center().y);
            w.drag(edge, edge + point(px(amount), px(0.)), cx);
        })
        .unwrap();
        h.settle(cx);
    };
    let initial_width = width(cx);
    drag(cx, 75.);
    let saved_width = width(cx);
    assert!(saved_width > initial_width);
    let stored = crate::ui::Store::at(h.directory.path().join("workspace.json"))
        .load()
        .unwrap();
    assert_eq!(
        stored.database.table_widths["grid-fixture"][0].widths["label"],
        saved_width.as_f32().round() as u16
    );

    choose_tree_menu(&h, cx, ("mysql-grid-cell", 0usize), "筛选");
    cx.update_window(h.window.into(), |_, w, cx| w.press("enter", cx))
        .unwrap();
    h.settle(cx);
    assert_eq!(width(cx), saved_width);
    h.update(cx, |_, w, _| {
        assert!(w.try_find("database-table-profiles").is_none())
    });
    h.click(cx, ("database-close-table", 0usize));
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    assert_eq!(width(cx), saved_width);
}

#[gpui_kit::test]
fn wide_table_scrollbar_reaches_last_column_and_stays_above_paging(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use gpui_kit::{point, px, size};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("wide-table.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    let columns = (1..=24)
        .map(|i| format!("field_{i:02}"))
        .collect::<Vec<_>>();
    let definitions = columns
        .iter()
        .map(|name| format!("{name} TEXT"))
        .collect::<Vec<_>>()
        .join(", ");
    fixture
        .execute_batch(&format!(
            "CREATE TABLE wide (id INTEGER PRIMARY KEY, {definitions});
         WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<105)
         INSERT INTO wide(id, field_24) SELECT n, '末列 ' || n FROM ids;"
        ))
        .unwrap();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "wide-fixture".into(),
                name: "宽表验收".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig {
                    path,
                    read_only: true,
                }),
            },
            w,
            cx,
        ));
    });
    cx.simulate_window_resize(h.window.into(), size(px(1000.), px(680.)));
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let database = h.update(cx, |wb, _, _| {
        Node::find(
            &wb.database.connections[0].browse.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, database, "打开数据库");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    h.update(cx, |wb, w, cx| {
        let grid = wb.database.connections[0].browse.tables[0].grid.read(cx);
        assert_eq!(grid.horizontal_scroll_handle.offset().x, px(0.));
        let bar = w.find("database-table-horizontal-scroll").bounds();
        let paging = w.find("database-table-pagination").bounds();
        assert!(bar.bottom() <= paging.top());
        assert!(
            !w.try_find(("mysql-grid-cell", 24usize))
                .is_some_and(|cell| cell.visible())
        );
    });
    cx.update_window(h.window.into(), |_, w, cx| {
        let bar = w.find("database-table-horizontal-scroll").bounds();
        w.drag(
            point(bar.left() + px(26.), bar.center().y),
            point(bar.right() - px(3.), bar.center().y),
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |wb, w, cx| {
        let grid = wb.database.connections[0].browse.tables[0].grid.read(cx);
        assert!(grid.horizontal_scroll_handle.offset().x < px(0.));
        assert!(w.find(("col-header", 24usize)).visible());
        assert!(w.find(("mysql-grid-cell", 24usize)).visible());
    });
    h.click(cx, ("mysql-grid-cell", 24usize));
    h.click(cx, "database-table-copy-cell");
    cx.update(|cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("末列 1")
        )
    });
    h.click(cx, "database-table-columns");
    cx.update_window(h.window.into(), |_, w, cx| {
        let target = w.within("popup-menu").find_by_label("id");
        assert!(target.visible());
        let item = target.path().last().unwrap().clone();
        w.within("popup-menu").click(item, cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |wb, w, cx| {
        let grid = wb.database.connections[0].browse.tables[0].grid.read(cx);
        assert_eq!(grid.horizontal_scroll_handle.offset().x, px(0.));
        assert!(w.find(("mysql-grid-cell", 0usize)).visible());
    });
    h.click(cx, "database-table-next");
    h.update(cx, |wb, _, _| {
        assert_eq!(
            wb.database.connections[0].browse.tables[0]
                .data
                .as_ref()
                .unwrap()
                .1,
            1
        )
    });
    h.click(cx, "database-table-first");
    h.update(cx, |wb, _, _| {
        assert_eq!(
            wb.database.connections[0].browse.tables[0]
                .data
                .as_ref()
                .unwrap()
                .1,
            0
        )
    });
}

#[gpui_kit::test]
fn sqlite_new_view_previews_then_names_on_manual_save(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use crate::ui::database::test_support::enter_catalog_definition;

    let h = Harness::new(cx, Tool::Base64, "");
    let file = h.directory.path().join("view-editor.sqlite");
    let fixture = rusqlite::Connection::open(&file).unwrap();
    fixture
        .execute_batch("CREATE TABLE items (id INTEGER); INSERT INTO items VALUES (7)")
        .unwrap();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "view-editor".into(),
                name: "视图验收".into(),
                config: ConnectionConfig::Sqlite(SqliteConfig {
                    path: file,
                    read_only: false,
                }),
                command: String::new(),
                group: None,
            },
            w,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, object: &Object| {
        h.update(cx, |wb, _, _| {
            Node::find(&wb.database.connections[0].browse.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let database_id = find(cx, &Object::Database("main".into()));
    choose_tree_menu(&h, cx, database_id, "打开数据库");
    let folder = Object::Folder {
        database: "main".into(),
        section: Section::Views,
    };
    let folder_id = find(cx, &folder);
    choose_tree_menu(&h, cx, folder_id, "新建视图…");
    enter_catalog_definition(&h, cx, "SELECT id FROM items");
    h.click(cx, "catalog-script-tab");
    h.update(cx, |_, w, _| {
        assert!(w.find("catalog-script-editor").visible())
    });
    h.click(cx, "catalog-editor-preview");
    h.update(cx, |_, w, _| {
        assert!(w.find("catalog-preview-result").visible())
    });
    h.click(cx, "catalog-definition-tab");
    let name = |cx: &mut TestAppContext| {
        cx.update_window(h.window.into(), |_, w, cx| {
            w.click("catalog-definition-editor", cx);
            w.press("ctrl-s", cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |_, w, _| assert!(w.find("catalog-save-name").visible()));
    };
    name(cx);
    cx.update_window(h.window.into(), |_, w, cx| w.press("escape", cx))
        .unwrap();
    h.settle(cx);
    assert_eq!(
        fixture
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='view'",
                [],
                |row| row.get::<_, i32>(0)
            )
            .unwrap(),
        0
    );
    name(cx);
    cx.update_window(h.window.into(), |_, w, cx| {
        w.input("manual view", cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    assert_eq!(
        fixture
            .query_row("SELECT id FROM [manual view]", [], |row| row
                .get::<_, i32>(0))
            .unwrap(),
        7
    );
    let item = Object::CatalogItem {
        database: "main".into(),
        section: Section::Views,
        procedure: false,
        name: "manual view".into(),
    };
    find(cx, &item);
    h.update(cx, |wb, _, _| {
        assert!(wb.database.snapshot().queries.is_empty())
    });
}

#[gpui_kit::test]
fn query_tabs_only_persist_explicitly_saved_text(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use devkit::workspace::Store;

    let h = Harness::new(cx, Tool::Base64, "");
    let file = h.directory.path().join("manual-save.sqlite");
    rusqlite::Connection::open(&file).unwrap();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "manual".into(),
                name: "手动保存验收".into(),
                config: ConnectionConfig::Sqlite(SqliteConfig {
                    path: file,
                    read_only: true,
                }),
                command: String::new(),
                group: None,
            },
            w,
            cx,
        ));
    });
    let store = Store::at(h.directory.path().join("workspace.json"));
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let open = |cx: &mut TestAppContext| choose_connection_menu(&h, cx, 0, "新建查询");
    let input = |cx: &mut TestAppContext, sql: &str| {
        cx.update_window(h.window.into(), |_, w, cx| {
            w.click("query-editor", cx);
            w.press("ctrl-a", cx);
            w.input(sql, cx);
        })
        .unwrap();
        h.settle(cx);
    };
    open(cx);
    input(cx, "SELECT 1;");
    h.click(cx, "database-execute");
    h.update(cx, |wb, _, cx| wb.persist(cx));
    assert!(store.load().unwrap().database.queries.is_empty());
    h.click(cx, ("sql-query-close", 0usize));
    h.click(cx, "query-close-cancel");
    h.update(cx, |wb, _, _| {
        assert!(wb.database.connections[0].query_tabs.contains_key(&0))
    });
    h.click(cx, ("sql-query-close", 0usize));
    h.click(cx, "query-close-discard");
    h.update(cx, |wb, _, _| {
        assert!(!wb.database.connections[0].drafts.contains_key(&0))
    });

    open(cx);
    input(cx, "SELECT 2;");
    save_named_query(&h, cx, "手动保存的查询");
    let read_saved = || {
        store.load().unwrap().database.queries["manual"][0]
            .command
            .clone()
    };
    assert_eq!(read_saved(), "SELECT 2;");
    input(cx, "SELECT 3;");
    h.update(cx, |wb, _, cx| wb.persist(cx));
    assert_eq!(read_saved(), "SELECT 2;");
    h.click(cx, ("sql-query-close", 1usize));
    h.click(cx, "query-close-discard");
    h.update(cx, |wb, w, cx| wb.open_sql_query(0, 1, w, cx));
    h.settle(cx);
    h.update(cx, |wb, _, cx| {
        assert_eq!(
            wb.database.connections[0].query_tabs[&1]
                .editor
                .read(cx)
                .value()
                .as_ref(),
            "SELECT 2;"
        );
    });
    input(cx, "SELECT 4;");
    h.click(cx, ("sql-query-close", 1usize));
    h.click(cx, "query-close-save");
    assert_eq!(read_saved(), "SELECT 4;");
    h.update(cx, |wb, _, _| {
        assert!(wb.database.connections[0].query_tabs.is_empty())
    });

    open(cx);
    input(cx, "SELECT 5;");
    cx.update_window(h.window.into(), |_, w, cx| w.press("ctrl-s", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, w, _| assert!(w.find("query-name").visible()));
    cx.update_window(h.window.into(), |_, w, cx| w.press("escape", cx))
        .unwrap();
    h.settle(cx);
    assert_eq!(store.load().unwrap().database.queries["manual"].len(), 1);
    h.click(cx, ("sql-query-close", 2usize));
    h.click(cx, "query-close-save");
    cx.update_window(h.window.into(), |_, w, cx| {
        assert!(w.find("query-name").visible());
        w.input("关闭时保存", cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    let records = store.load().unwrap().database.queries;
    assert_eq!(records["manual"][1].command, "SELECT 5;");
    h.update(cx, |wb, _, _| {
        assert!(wb.database.connections[0].query_tabs.is_empty())
    });
}

#[gpui_kit::test]
fn sqlite_file_picker_saved_profile_tree_browsing_and_query(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("本地 样本.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY,name TEXT); INSERT INTO items VALUES (1,'一'),(2,'二'); CREATE VIEW recent AS SELECT * FROM items WHERE id=2; CREATE INDEX labels ON items(name); CREATE TRIGGER inserted AFTER INSERT ON items BEGIN SELECT 1; END;").unwrap();
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.update(cx, |v, w, cx| {
        let kind = &v.database.form.as_ref().unwrap().kind;
        kind.update(cx, |s, cx| {
            s.set_selected_index(
                Some(IndexPath::new(
                    DriverKind::ALL
                        .iter()
                        .position(|k| *k == DriverKind::Sqlite)
                        .unwrap(),
                )),
                w,
                cx,
            );
            cx.emit(SelectEvent::Confirm(s.selected_value().cloned()));
        });
    });
    h.settle(cx);
    h.click(cx, "database-form-sqlite-browse");
    h.choose_path(cx, &path);
    h.click(cx, "database-test");
    h.settle(cx);
    h.update(cx, |v, _, cx| {
        let f = v.database.form.as_ref().unwrap();
        assert!(!f.error && f.message.contains("只读"), "{}", f.message);
        let (profile, secret) = f.values(cx).unwrap();
        assert_eq!(profile.name, "本地 样本");
        assert!(secret.is_empty());
        assert!(
            matches!(profile.config,ConnectionConfig::Sqlite(s) if s.path==path && s.read_only)
        );
    });
    h.click(cx, "database-form-save");
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, o: &Object| {
        h.update(cx, |v, _, _| {
            Node::find(&v.database.connections[0].browse.nodes, o)
                .unwrap()
                .element_id()
        })
    };
    let main = find(cx, &Object::Database("main".into()));
    check_disabled_item(&h, cx, main.clone(), "运行 SQL 文件…");
    check_disabled_item(&h, cx, main.clone(), "刷新");
    choose_tree_menu(&h, cx, main.clone(), "打开数据库");
    let folder = |section| Object::Folder {
        database: "main".into(),
        section,
    };
    for section in [
        Section::Tables,
        Section::Views,
        Section::Indexes,
        Section::Triggers,
        Section::Queries,
    ] {
        find(cx, &folder(section));
    }
    for label in ["重命名表", "清空表", "删除表"] {
        check_disabled_item(&h, cx, ("database-object-list-row", 0usize), label);
    }
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    h.update(cx, |v, _, _| {
        let page = &v.database.connections[0].browse.tables[0];
        assert_eq!(page.data.as_ref().unwrap().0.rows.len(), 2);
        assert!(
            page.draft
                .as_ref()
                .unwrap()
                .metadata
                .read_only_reason
                .is_some()
        );
    });
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 3usize), "筛选");
    cx.update_window(h.window.into(), |_, w, cx| w.press("enter", cx))
        .unwrap();
    h.settle(cx);
    let displayed = |cx: &mut TestAppContext| {
        h.update(cx, |v, _, _| {
            v.database.connections[0].browse.tables[0]
                .data
                .as_ref()
                .unwrap()
                .0
                .rows
                .clone()
        })
    };
    assert_eq!(displayed(cx).len(), 1);
    assert_eq!(displayed(cx)[0][1].text(), "二");
    h.click(cx, "mysql-reset-find");
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 0usize), "排序");
    cx.update_window(h.window.into(), |_, w, cx| {
        w.press("down", cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    assert_eq!(displayed(cx)[0][0].text(), "2");
    assert_eq!(displayed(cx).len(), 2);
    h.update(cx, |_, w, _| {
        assert!(w.try_find("database-table-structure").is_none());
    });
    h.click(cx, "database-objects-page");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "查看结构");
    h.settle(cx);
    h.update(cx, |v, _, _| {
        let p = &v.database.connections[0].browse.tables[0];
        let (columns, indexes) = p.structure.as_ref().unwrap();
        assert_eq!(columns.rows.len(), 2);
        assert_eq!(indexes.rows[0][0].text(), "labels");
    });
    let views = find(cx, &folder(Section::Views));
    h.click(cx, views);
    h.settle(cx);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开视图");
    h.update(cx, |v, _, _| {
        assert_eq!(
            v.database.connections[0].browse.tables[1]
                .data
                .as_ref()
                .unwrap()
                .0
                .rows[0][1]
                .text(),
            "二"
        )
    });
    let (queries, query_arrow) = h.update(cx, |v, _, _| {
        let node = Node::find(
            &v.database.connections[0].browse.nodes,
            &folder(Section::Queries),
        )
        .unwrap();
        (
            node.element_id(),
            gpui_kit::SharedString::from(format!("database-disclosure-{}", node.id)),
        )
    });
    cx.update_window(h.window.into(), |_, w, cx| {
        w.double_click(queries.clone(), cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, w, _| {
        assert!(w.find(queries.clone()).visible());
        assert!(w.try_find(query_arrow.clone()).is_none());
        assert!(
            !gpui_kit::base::test_support::texts(w)
                .iter()
                .any(|text| text.visible() && text.text() == "暂无对象")
        );
    });
    choose_tree_menu(&h, cx, queries, "新建查询");
    h.update(cx, |v, w, cx| {
        assert!(w.try_find(query_arrow.clone()).is_none());
        assert!(v.database.snapshot().queries.is_empty());
        let c = &v.database.connections[0];
        assert!(c.query_tabs[&0].connected);
        c.query_tabs[&0].editor.update(cx, |s, cx| {
            s.set_value("SELECT count(*) FROM items;", w, cx)
        });
    });
    h.click(cx, "database-execute");
    h.settle(cx);
    h.update(cx, |v, _, _| {
        let c = &v.database.connections[0];
        assert_eq!(c.query_tabs[&0].execution.results[0].rows[0][0].text(), "2");
        assert_eq!(c.drafts[&0].database, "main");
        assert!(
            v.database.snapshot().queries.is_empty(),
            "执行查询不能保存草稿"
        );
        assert!(matches!(c.browse.tables[0].object,TableRef {ref name,..} if name=="items"));
    });
    save_named_query(&h, cx, "统计条数");
    h.update(cx, |v, w, _| {
        assert!(w.find(query_arrow).visible());
        assert_eq!(
            v.database.connections[0].saved_queries[&0].name.as_deref(),
            Some("统计条数")
        );
    });
    choose_tree_menu(&h, cx, main.clone(), "命令列界面…");
    let console = cx.update(|cx| {
        *cx.windows()
            .iter()
            .find(|win| win.window_id() != h.window.window_id())
            .unwrap()
    });
    let read_console = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(console, |_, w, cx| {
            w.render_frame(cx);
            w.find("console-output").label().unwrap().to_owned()
        })
        .unwrap()
    };
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while read_console(cx).contains("正在连接") {
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cx.update_window(console, |_, w, cx| {
        w.input("SELECT count(*) AS fixture_count FROM items", cx);
        w.press("enter", cx)
    })
    .unwrap();
    while !read_console(cx).contains("fixture_count\r\n2") {
        assert!(std::time::Instant::now() < end, "{}", read_console(cx));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cx.update_window(console, |_, w, _| w.remove_window())
        .unwrap();
    choose_tree_menu(&h, cx, main.clone(), "转储 SQL 文件");
    cx.update_window(h.window.into(), |_, w, cx| w.press("enter", cx))
        .unwrap();
    h.settle(cx);
    let dump = h.directory.path().join("main.sql");
    h.save_to(cx, &dump);
    let restored = rusqlite::Connection::open_in_memory().unwrap();
    restored
        .execute_batch(&std::fs::read_to_string(dump).unwrap())
        .unwrap();
    assert_eq!(
        restored
            .query_row("SELECT name FROM recent", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "二"
    );
    assert_eq!(
        restored
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name IN ('inserted','labels')",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    let script = h.directory.path().join("menu.sql");
    std::fs::write(&script, "\u{feff}SELECT 'a;b'; SELECT 42;").unwrap();
    choose_tree_menu(&h, cx, main, "运行 SQL 文件…");
    assert!(!cx.did_prompt_for_paths());
    let runner = cx.update(|cx| {
        *cx.windows()
            .iter()
            .find(|win| win.window_id() != h.window.window_id())
            .expect("独立脚本窗口")
    });
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(runner, |_, w, cx| {
            w.render_frame(cx);
            w.click(id, cx)
        })
        .unwrap();
        cx.run_until_parked();
    };
    click(cx, "script-browse");
    h.choose_path(cx, &script);
    h.update(cx, |v, _, _| {
        assert_eq!(v.database.connections[0].drafts.len(), 1)
    });
    let wait_log = |cx: &mut TestAppContext, expected: &str| {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            let log = cx
                .update_window(runner, |_, w, cx| {
                    w.render_frame(cx);
                    w.find("script-log").label().unwrap().to_owned()
                })
                .unwrap();
            if log.contains(expected) {
                break;
            }
            assert!(std::time::Instant::now() < end, "{log}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    let run = |cx: &mut TestAppContext, expected: &str| {
        click(cx, "script-start");
        wait_log(cx, expected);
    };
    run(cx, "已返回 2 个结果");
    std::fs::write(&script, "DELETE FROM items;").unwrap();
    run(cx, "运行失败");
    assert_eq!(
        db.query_row("SELECT count(*) FROM items", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    std::fs::write(&script, "WITH RECURSIVE t(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM t WHERE n<100000000) SELECT sum(n) FROM t;").unwrap();
    click(cx, "script-start");
    wait_log(cx, "正在运行");
    click(cx, "script-stop");
    wait_log(cx, "已停止");
    click(cx, "script-close");
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    choose_connection_menu(&h, cx, 0, "关闭连接");
    choose_connection_menu(&h, cx, 0, "新建查询");
    h.update(cx, |v, _, _| {
        let c = &v.database.connections[0];
        assert!(c.main.connected && c.query_tabs[&1].connected);
        assert!(c.drafts[&1].command.is_empty());
    });
    choose_connection_menu(&h, cx, 0, "编辑连接");
    let created = h.directory.path().join("新建.sqlite3");
    h.click(cx, "database-form-sqlite-create");
    h.save_to(cx, &created);
    h.update(cx,|v,_,cx|{
        let f=v.database.form.as_ref().unwrap();
        assert!(matches!(f.values(cx).unwrap().0.config,ConnectionConfig::Sqlite(s) if s.path==created && !s.read_only));
        assert_eq!(rusqlite::Connection::open_with_flags(&created,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap().query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    });
}

#[gpui_kit::test]
fn sqlite_copy_submenu_preserves_generated_columns_and_partial_indexes(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("copies.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(r#"CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, len INTEGER AS (length(name)) STORED) STRICT;
        CREATE UNIQUE INDEX "i(x" ON items(lower(name)) WHERE name IS NOT NULL;
        INSERT INTO items(name) VALUES ('sample');
        INSERT INTO items(id,name) VALUES(10,'deleted');
        DELETE FROM items WHERE id=10;"#).unwrap();
    h.update(cx, |v, w, cx| {
        v.database.connections.push(super::DatabaseConnection::new(
            super::ConnectionProfile {
                name: "复制测试".into(),
                id: "sqlite-copy".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(super::SqliteConfig {
                    path,
                    read_only: false,
                }),
            },
            w,
            cx,
        ))
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let main = h.update(cx, |v, _, _| {
        Node::find(
            &v.database.connections[0].browse.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, main, "打开数据库");
    for data in [false, true] {
        choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "复制表");
        cx.update_window(h.window.into(), |_, w, cx| {
            if !data {
                w.press("down", cx)
            }
            w.press("enter", cx)
        })
        .unwrap();
        h.settle(cx);
        h.click(cx, "ok");
        h.update(cx, |v, _, _| assert!(!v.status_error, "{}", v.status));
        let count = db
            .query_row("SELECT count(*) FROM items_copy", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(count, i64::from(data));
        let id: i64 = db
            .query_row(
                "INSERT INTO items_copy(name) VALUES('new') RETURNING id",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(id, if data { 11 } else { 1 });
        assert!(
            db.execute("INSERT INTO items_copy(name) VALUES('NEW')", [])
                .is_err()
        );
        assert_eq!(
            db.query_row("SELECT len FROM items_copy WHERE name='new'", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            3
        );
        if data {
            choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "复制表");
            cx.update_window(h.window.into(), |_, w, cx| w.press("enter", cx))
                .unwrap();
            h.settle(cx);
            h.click(cx, "ok");
            h.update(cx, |v, _, _| assert!(v.status_error));
            assert_eq!(
                db.query_row("SELECT count(*) FROM items_copy", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                2
            );
        }
        db.execute("DROP TABLE items_copy", []).unwrap();
    }
}
