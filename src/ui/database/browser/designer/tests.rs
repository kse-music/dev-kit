use crate::ui::database::browser::test_support::{
    add_connection, enter_name, object_list_row, open_sql_folders, press,
};
use crate::ui::database::browser::{Node, Object};
use crate::ui::database::test_support::{choose_connection_menu, choose_tree_menu};
use crate::ui::database::{ConnectionConfig, ConnectionProfile, DatabaseConnection, ServerConfig};
use crate::ui::test_support::Harness;
use devkit::database::Session;
use devkit::database::catalog::TableRef;
use devkit::database::catalog::{BrowseReply, BrowseRequest, Browser, design::ItemGroup};
use futures::executor::block_on;
use gpui_kit::{AppContext, ScrollDelta, TestAppContext, point, px, test::TestWindowExt};

fn select_steps(
    h: &Harness,
    cx: &mut TestAppContext,
    id: &'static str,
    direction: &str,
    steps: usize,
) {
    h.click(cx, (id, 0usize));
    h.click(cx, (id, 0usize));
    for _ in 0..steps {
        press(h, cx, direction);
    }
    press(h, cx, "enter");
}

fn open_picker(h: &Harness, cx: &mut TestAppContext, cell: &'static str) -> Vec<String> {
    h.click(cx, (cell, 0usize));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        h.settle(cx);
        if let Some(names) = h.update(cx, |_, w, _| {
            w.try_find("design-picker-choices")?;
            Some(
                (0..)
                    .map_while(|i: usize| {
                        w.try_find(("design-picker-option", i))
                            .map(|e| e.label().unwrap().to_owned())
                    })
                    .collect(),
            )
        }) {
            return names;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "picker did not load: {cell}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn pick_named(h: &Harness, cx: &mut TestAppContext, names: &[String], name: &str) {
    let row = names
        .iter()
        .position(|n| n == name)
        .unwrap_or_else(|| panic!("{name} missing from {names:?}"));
    h.click(cx, ("design-picker-option", row));
}

fn check_headers(h: &Harness, cx: &mut TestAppContext, labels: &[&str]) {
    h.update(cx, |_, w, _| {
        let mut last = None;
        for (j, &label) in labels.iter().enumerate() {
            let heading = w.find(("design-heading", j));
            assert_eq!(heading.label(), Some(label));
            let cell = heading.bounds();
            let text = w.find(("design-heading-text", j)).bounds();
            let above = text.top() - cell.top();
            let below = cell.bottom() - text.bottom();
            assert!(
                above >= gpui_kit::px(2.) && (above - below).abs() <= gpui_kit::px(1.),
                "{label}: {above:?}/{below:?}"
            );
            assert!(last.is_none_or(|x| x == cell.left()));
            last = Some(cell.right());
        }
    });
}

fn resize_column(
    h: &Harness,
    cx: &mut TestAppContext,
    column: usize,
    cell: &'static str,
    delta: f32,
) {
    let before = cx
        .update_window(h.window.into(), |_, window, cx| {
            let bounds = window.find(("design-heading", column)).bounds();
            let handle = window.find(("design-column-resize", column));
            assert!(handle.visible());
            let start = handle.bounds().center();
            window.drag(start, start + point(px(delta), px(0.)), cx);
            bounds.size.width
        })
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        let header = window.find(("design-heading", column)).bounds();
        let data = window.find((cell, 0usize)).bounds();
        assert_eq!(header.size.width, (before + px(delta)).max(px(48.)));
        assert_eq!(data.size.width, header.size.width);
        assert_eq!(data.left(), header.left());
        if let Some(next) = window.try_find(("design-heading", column + 1)) {
            assert_eq!(next.bounds().left(), header.right());
        }
    });
}

fn open_mysql_design(cx: &mut TestAppContext, profile: &str) -> Harness {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, profile);
    h.click(cx, ("module", 1usize));
    h.update(cx, |v, _, cx| {
        let c = &mut v.database.connections[0];
        c.main.connected = true;
        c.description = "MySQL 8.0.36".into();
        let mut db = Node::new(Object::Database("demo".into()));
        db.loaded = true;
        db.expanded = true;
        db.children = c.sql_sections("demo", vec![]);
        c.browse.catalog.selected = Some(db.children[0].object.clone());
        c.browse.catalog.nodes.push(db);
        cx.notify();
    });
    h.settle(cx);
    choose_tree_menu(&h, cx, "database-table-list-body", "新建表");
    h
}

#[gpui_kit::test]
fn designer_row_menus_target_the_clicked_row_and_stage_definitions(cx: &mut TestAppContext) {
    use crate::ui::database::test_support::check_disabled_item;
    let h = open_mysql_design(cx, "row-menus");
    enter_name(&h, cx, "new-table-name", "menu_test");
    enter_name(&h, cx, ("new-column-name", 0usize), "first");
    choose_tree_menu(&h, cx, ("field-select", 0usize), "添加字段");
    enter_name(&h, cx, ("new-column-name", 1usize), "second");
    choose_tree_menu(&h, cx, ("new-column-name", 0usize), "复制字段");
    h.update(cx, |wb, _, _| {
        let s = wb.database.active_sheet().unwrap();
        assert_eq!(
            s.draft
                .fields
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>(),
            ["first", "first_copy", "second"]
        );
        assert_eq!(s.selected, Some(1));
    });
    choose_tree_menu(&h, cx, ("field-select", 2usize), "主键");
    press(&h, cx, "down");
    press(&h, cx, "enter");
    choose_tree_menu(&h, cx, ("field-select", 1usize), "删除字段");
    check_disabled_item(&h, cx, ("field-select", 0usize), "上移");
    h.click(cx, ("database-structure-part", 7usize));
    h.click(cx, "copy-design-sql");
    assert!(
        cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap())
            .contains("PRIMARY KEY (`second` DESC)")
    );
    for (part, group) in [
        ItemGroup::Index,
        ItemGroup::ForeignKey,
        ItemGroup::Check,
        ItemGroup::Trigger,
    ]
    .into_iter()
    .enumerate()
    {
        h.click(cx, ("database-structure-part", part + 1));
        let title = group.title();
        check_disabled_item(&h, cx, ("design-object-row", 0usize), "粘贴");
        choose_tree_menu(
            &h,
            cx,
            ("design-object-row", 0usize),
            &format!("添加{title}"),
        );
        enter_name(&h, cx, ("design-object-name", 0usize), "item");
        choose_tree_menu(&h, cx, ("design-object-name", 0usize), "复制");
        choose_tree_menu(&h, cx, ("design-object-row", 0usize), "粘贴");
        if group == ItemGroup::Trigger {
            choose_tree_menu(&h, cx, ("design-object-row", 1usize), "上移");
            choose_tree_menu(&h, cx, ("design-object-row", 0usize), "插入触发器");
            choose_tree_menu(&h, cx, ("design-object-row", 0usize), "删除触发器");
            choose_tree_menu(&h, cx, ("design-object-row", 0usize), "下移");
        }
        choose_tree_menu(
            &h,
            cx,
            ("design-object-row", 0usize),
            &format!("删除{title}"),
        );
        h.update(cx, |wb, _, _| {
            let rows = wb
                .database
                .active_sheet()
                .unwrap()
                .draft
                .objects
                .items(group);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].name, "item_copy");
            assert_eq!(rows[0].original, None);
        });
    }
}

#[gpui_kit::test]
fn designer_forms_align_headers_and_stage_checkbox_edits(cx: &mut TestAppContext) {
    let h = open_mysql_design(cx, "form-layout");
    let labels: &[&[&str]] = &[
        &[
            "名称",
            "类型",
            "长度",
            "小数点",
            "不是 null",
            "虚拟",
            "键",
            "注释",
        ],
        &["名称", "字段", "索引类型", "索引方法", "注释"],
        &[
            "名称",
            "字段",
            "被引用的模式",
            "被引用的表",
            "被引用的字段",
            "删除时",
            "更新时",
        ],
        &["名称", "检查", "不强制实施"],
        &["名称", "触发", "插入", "更新", "删除"],
    ];
    for (part, labels) in labels.iter().enumerate() {
        h.click(cx, ("database-structure-part", part));
        check_headers(&h, cx, labels);
        let (column, cell, delta) = if part == 0 {
            (1, "field-type", 265.)
        } else {
            (0, "design-object-name", 90.)
        };
        resize_column(&h, cx, column, cell, delta);
        h.update(cx, |v, _, cx| {
            assert!(!v.database.connections[0].browse.tabs.designs[&0].edited(cx));
        });
        if part > 0 {
            h.click(cx, ("design-object-name", 0usize));
            h.update(cx, |v, _, cx| {
                assert!(!v.database.connections[0].browse.tabs.designs[&0].edited(cx))
            });
        }
    }
    enter_name(&h, cx, "new-table-name", "samples");
    h.click(cx, ("database-structure-part", 0usize));
    h.update(cx, |_, w, _| {
        assert_eq!(
            w.find(("design-heading", 1usize)).bounds().size.width,
            px(409.)
        );
    });
    let before_scroll = cx
        .update_window(h.window.into(), |_, window, cx| {
            let column = ("design-heading", 1usize);
            let left = window.find(column).bounds().left();
            window.scroll(column, ScrollDelta::Pixels(point(px(-64.), px(0.))), cx);
            left
        })
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        let left = window.find(("design-heading", 1usize)).bounds().left();
        assert!(left < before_scroll);
        assert_eq!(window.find(("field-type", 0usize)).bounds().left(), left);
    });
    resize_column(&h, cx, 1, "field-type", -370.);
    enter_name(&h, cx, ("new-column-name", 0usize), "code");
    h.click(cx, ("database-structure-part", 1usize));
    enter_name(&h, cx, ("design-object-name", 0usize), "ix_code");
    let candidates = open_picker(&h, cx, "design-object-definition");
    assert_eq!(candidates, ["code"]);
    pick_named(&h, cx, &candidates, "code");
    h.click(cx, "picker-apply");
    h.click(cx, ("database-structure-part", 0usize));
    enter_name(&h, cx, ("new-column-name", 0usize), "new_code");
    h.click(cx, ("database-structure-part", 7usize));
    h.click(cx, "copy-design-sql");
    assert!(
        cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap())
            .contains("重新选择字段")
    );
    h.click(cx, ("database-structure-part", 1usize));
    let candidates = open_picker(&h, cx, "design-object-definition");
    assert_eq!(candidates, ["new_code"]);
    pick_named(&h, cx, &candidates, "new_code");
    h.click(cx, ("picker-sort", 0usize));
    for invalid in ["0", "256", "2.5"] {
        enter_name(&h, cx, ("picker-prefix", 0usize), invalid);
        h.click(cx, "picker-apply");
        h.update(cx, |_, w, _| {
            assert!(
                w.find("picker-validation")
                    .label()
                    .unwrap()
                    .contains("new_code")
            )
        });
    }
    enter_name(&h, cx, ("picker-prefix", 0usize), "12");
    h.click(cx, "picker-apply");
    h.click(cx, ("database-structure-part", 3usize));
    enter_name(&h, cx, ("design-object-name", 0usize), "ck");
    enter_name(
        &h,
        cx,
        ("design-object-definition", 0usize),
        "new_code IS NOT NULL",
    );
    h.click(cx, ("check-not-enforced", 0usize));
    h.click(cx, ("database-structure-part", 4usize));
    h.click(cx, ("UPDATE", 0usize));
    enter_name(&h, cx, ("design-object-name", 0usize), "tr");
    enter_name(
        &h,
        cx,
        ("design-object-definition", 0usize),
        "SET NEW.new_code = TRIM(NEW.new_code)",
    );
    h.click(cx, ("INSERT", 0usize));
    h.click(cx, ("database-structure-part", 7usize));
    h.click(cx, "copy-design-sql");
    let sql = cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap());
    assert!(
        sql.contains("CHECK (new_code IS NOT NULL) NOT ENFORCED")
            && sql.contains("INDEX `ix_code` (`new_code`(12) DESC)"),
        "{sql}"
    );
    assert!(
        sql.contains("BEFORE INSERT ON") && !sql.contains("UPDATE ON"),
        "{sql}"
    );
}

#[gpui_kit::test]
#[ignore = "requires disposable MariaDB/MySQL and PostgreSQL servers"]
fn real_editable_design_tabs(cx: &mut TestAppContext) {
    for (prefix, pg) in [("DEVKIT_TEST_MYSQL", false), ("DEVKIT_TEST_POSTGRES", true)] {
        let setting = |key| std::env::var(format!("{prefix}_{key}")).unwrap();
        let db = setting("OTHER_DATABASE");
        let server = ServerConfig {
            host: setting("HOST"),
            port: setting("PORT").parse().unwrap(),
            user: setting("USER"),
            database: db.clone(),
            tls: false,
        };
        let config = if pg {
            ConnectionConfig::postgres(server)
        } else {
            ConnectionConfig::mysql(server)
        };
        let (conn, ready) = Session::connect(config.clone(), setting("PASSWORD")).unwrap();
        block_on(ready).unwrap().unwrap();
        let query = |sql: String| block_on(conn.execute(sql).unwrap()).unwrap();
        let run = |sql: String| {
            let reply = query(sql);
            assert!(reply.error.is_none(), "{:?}", reply.error);
            reply
        };
        let id = uuid::Uuid::new_v4().simple().to_string();
        let name = format!("design_{id}");
        let parent = format!("p_{id}");
        let function = format!("public.fn_{id}");
        let table = TableRef {
            database: db.clone(),
            schema: pg.then(|| "public".into()),
            name: name.clone(),
        };
        let browser = Browser::new(config.clone(), setting("PASSWORD")).unwrap();
        let read = || {
            let BrowseReply::Design(c) = block_on(
                browser
                    .load(BrowseRequest::Design {
                        table: table.clone(),
                    })
                    .unwrap(),
            )
            .unwrap()
            .unwrap() else {
                panic!("expected table design")
            };
            c.snapshot.definition.objects
        };
        let q = |name: &str| devkit::database::catalog::quote_identifier(config.kind(), name);
        let local_key = q("tenant,key");
        let remote_key = q("parent,key");
        let code = q("code");
        let other_schema = if pg {
            format!("s_{id}")
        } else {
            setting("DATABASE")
        };
        if pg {
            run(format!("CREATE SCHEMA {other_schema}"));
        }
        run(format!(
            "CREATE TABLE {other_schema}.{parent} (other_code int PRIMARY KEY)"
        ));
        run(format!(
            "CREATE TABLE {parent} (code varchar(255), {remote_key} varchar(32), PRIMARY KEY ({remote_key},code))"
        ));
        run(format!(
            "INSERT INTO {parent} VALUES ('ABC','A'),('DEF','A')"
        ));
        if pg {
            run(format!(
                "CREATE FUNCTION {function}() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN NEW.code := upper(trim(NEW.code)); RETURN NEW; END'"
            ));
        }
        let h = Harness::new(cx, crate::ui::Tool::Base64, "");
        h.update(cx, |v, w, cx| {
            let mut c = DatabaseConnection::new(
                ConnectionProfile {
                    id: "object-editor".into(),
                    name: "测试".into(),
                    command: String::new(),
                    group: None,
                    config,
                },
                w,
                cx,
            );
            c.password = setting("PASSWORD");
            v.database.connections.push(c);
        });
        h.click(cx, ("module", 1usize));
        choose_connection_menu(&h, cx, 0, "打开连接");
        let [tables, ..] = open_sql_folders(&h, cx, &db);
        choose_tree_menu(&h, cx, tables, "新建表");
        enter_name(&h, cx, "new-table-name", &name);
        enter_name(&h, cx, ("new-column-name", 0usize), "code");
        enter_name(&h, cx, ("field-length", 0usize), "32");
        h.click(cx, "new-table-add-column");
        enter_name(&h, cx, ("new-column-name", 1usize), "tenant,key");
        enter_name(&h, cx, ("field-length", 1usize), "32");
        let tab = |cx: &mut TestAppContext, n: usize| h.click(cx, ("database-structure-part", n));
        let edit = |cx: &mut TestAppContext, key: &'static str, value: &str| {
            enter_name(&h, cx, (key, 0usize), value)
        };
        let add = |cx: &mut TestAppContext, n: usize, label: &str| {
            tab(cx, n);
            h.click(cx, "design-object-add");
            edit(cx, "design-object-name", label);
        };
        let preview = |cx: &mut TestAppContext| {
            tab(cx, 7);
            h.click(cx, "copy-design-sql");
            cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap())
        };
        let ix = format!("ix_{id}");
        let fk = format!("fk_{id}");
        let check = format!("ck_{id}");
        let trigger = format!("tr_{id}");
        add(cx, 1, &ix);
        let composite = |cx: &mut TestAppContext, cell, second| {
            let choices = open_picker(&h, cx, cell);
            assert_eq!(choices, ["code", second]);
            pick_named(&h, cx, &choices, "code");
            pick_named(&h, cx, &choices, second);
            h.click(cx, ("picker-up", 1usize));
            h.click(cx, "picker-apply");
        };
        let single = |cx: &mut TestAppContext, cell, name: &str| {
            let choices = open_picker(&h, cx, cell);
            pick_named(&h, cx, &choices, name);
        };
        composite(cx, "design-object-definition", "tenant,key");
        select_steps(&h, cx, "index-method", "down", 1);
        edit(cx, "index-comment", "owner's index");
        add(cx, 2, &fk);
        composite(cx, "design-object-qualifier", "tenant,key");
        single(cx, "reference-schema", &other_schema);
        single(cx, "reference-table", &parent);
        let choices = open_picker(&h, cx, "design-object-definition");
        assert_eq!(choices, ["other_code"]);
        pick_named(&h, cx, &choices, "other_code");
        h.click(cx, "picker-apply");
        single(cx, "reference-schema", if pg { "public" } else { &db });
        assert!(preview(cx).contains("选择被引用的表"));
        tab(cx, 2);
        single(cx, "reference-table", &name);
        composite(cx, "design-object-definition", "tenant,key");
        single(cx, "reference-table", &parent);
        assert!(preview(cx).contains("选择被引用的字段"));
        tab(cx, 2);
        let choices = open_picker(&h, cx, "design-object-definition");
        pick_named(&h, cx, &choices, "code");
        h.click(cx, "picker-apply");
        assert!(preview(cx).contains("数量必须相同"));
        tab(cx, 2);
        let choices = open_picker(&h, cx, "design-object-definition");
        assert_eq!(choices, ["code", "parent,key"]);
        pick_named(&h, cx, &choices, "parent,key");
        h.click(cx, ("picker-down", 0usize));
        h.click(cx, "picker-apply");
        select_steps(&h, cx, "foreign-delete", "down", 3);
        select_steps(&h, cx, "foreign-update", "down", 2);
        add(cx, 3, &check);
        edit(cx, "design-object-definition", "char_length(code) >= 2");
        add(cx, 4, &trigger);
        if pg {
            h.click(cx, ("UPDATE", 0usize));
        }
        edit(
            cx,
            "design-object-definition",
            if pg {
                "FOR EACH ROW EXECUTE FUNCTION missing_design_function()"
            } else {
                "SET NEW.missing_design_column = 1"
            },
        );
        tab(cx, 5);
        enter_name(
            &h,
            cx,
            ("design-option", 2usize),
            if pg { "fillfactor=90" } else { "DYNAMIC" },
        );
        let ddl = preview(cx);
        for text in [
            "CREATE TABLE",
            "ON DELETE CASCADE ON UPDATE RESTRICT",
            "owner''s index",
            if pg { "USING btree" } else { "USING BTREE" },
            if pg {
                "BEFORE INSERT OR UPDATE"
            } else {
                "BEFORE INSERT"
            },
            &ix,
            &fk,
            &check,
            &trigger,
            if pg { "fillfactor" } else { "ROW_FORMAT" },
        ] {
            assert!(ddl.contains(text), "{ddl}");
        }
        assert!(ddl.contains(&format!("({local_key}, {code})")), "{ddl}");
        assert!(ddl.contains(&format!("({remote_key}, {code})")), "{ddl}");
        assert!(query(format!("SELECT * FROM {name}")).error.is_some());
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            assert!(v.status.error, "{}", v.status.message)
        });
        let remaining = preview(cx);
        if pg {
            assert!(query(format!("SELECT * FROM {name}")).error.is_some());
            assert!(remaining.contains("CREATE TABLE"));
        } else {
            h.update(cx, |v, _, _| {
                assert!(
                    !remaining.contains("CREATE TABLE"),
                    "{}\n{ddl}",
                    v.status.message
                )
            });
            assert_eq!(read().items(ItemGroup::Check).len(), 1);
            assert!(
                remaining.contains("CREATE TRIGGER") && !remaining.contains("CREATE TABLE"),
                "{remaining}"
            );
        }
        let good = if pg {
            format!("FOR EACH ROW EXECUTE FUNCTION {function}()")
        } else {
            "BEGIN SET NEW.code = TRIM(NEW.code); SET NEW.code = UPPER(NEW.code); END".into()
        };
        tab(cx, 4);
        edit(cx, "design-object-definition", &good);
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            assert!(!v.status.error, "{}", v.status.message);
            assert!(v.database.connections[0].browse.tabs.designs.is_empty());
        });
        let stored = read();
        let index = &stored.items(ItemGroup::Index)[0];
        assert_eq!(index.index_comment, "owner's index");
        assert!(index.index_method.eq_ignore_ascii_case("BTREE"));
        let reference = &stored.items(ItemGroup::ForeignKey)[0];
        assert_eq!(reference.referenced_schema, if pg { "public" } else { &db });
        assert_eq!(reference.referenced_table, parent);
        assert_eq!(reference.on_delete, "CASCADE");
        assert_eq!(reference.on_update, "RESTRICT");
        assert_eq!(
            stored.items(ItemGroup::Trigger)[0].trigger_has_event("UPDATE"),
            pg
        );
        for (group, object) in [
            (ItemGroup::Index, &ix),
            (ItemGroup::ForeignKey, &fk),
            (ItemGroup::Check, &check),
            (ItemGroup::Trigger, &trigger),
        ] {
            assert!(
                stored.items(group).iter().any(|o| &o.name == object),
                "{group:?}"
            );
        }
        let driver = if pg {
            devkit::database::DriverKind::Postgres
        } else {
            devkit::database::DriverKind::Mysql
        };
        let stored_order = |value: &str| {
            devkit::database::catalog::design::column_terms(value, driver)
                .unwrap()
                .iter()
                .map(|v| v.trim_matches(if pg { '"' } else { '`' }).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(stored_order(&index.definition), ["tenant,key", "code"]);
        assert_eq!(stored_order(&reference.qualifier), ["tenant,key", "code"]);
        assert_eq!(stored_order(&reference.definition), ["parent,key", "code"]);
        tab(cx, 1);
        let choices = open_picker(&h, cx, "design-object-definition");
        // Reordering a saved index and cancelling must preserve the original key order.
        assert_eq!(choices, ["code", "tenant,key"]);
        h.click(cx, ("picker-down", 0usize));
        h.click(cx, "picker-cancel");
        assert_eq!(preview(cx), "没有待保存的 SQL");
        run(format!("INSERT INTO {name} VALUES (' abc ','A')"));
        assert_eq!(
            run(format!("SELECT code FROM {name}")).results[0].rows[0][0].text(),
            "ABC"
        );
        assert!(
            query(format!("INSERT INTO {name} VALUES ('unknown','A')"))
                .error
                .is_some()
        );
        tab(cx, 1);
        edit(cx, "design-object-name", &format!("{ix}_2"));
        if pg {
            edit(cx, "index-comment", "renamed index");
        }
        tab(cx, 2);
        select_steps(&h, cx, "foreign-delete", "up", 1);
        tab(cx, 3);
        edit(cx, "design-object-definition", "char_length(code) >= 3");
        tab(cx, 4);
        edit(cx, "design-object-name", &format!("{trigger}_2"));
        tab(cx, 5);
        enter_name(
            &h,
            cx,
            ("design-option", 2usize),
            if pg { "fillfactor=80" } else { "COMPACT" },
        );
        let ddl = preview(cx);
        for text in [
            &format!("{ix}_2"),
            "ON DELETE RESTRICT",
            "char_length(code) >= 3",
            &format!("{trigger}_2"),
        ] {
            assert!(ddl.contains(text), "{ddl}");
        }
        if pg {
            assert!(
                ddl.contains("COMMENT ON INDEX")
                    && ddl.contains("IS 'renamed index'")
                    && !ddl.contains("DROP INDEX"),
                "{ddl}"
            );
        }
        assert_eq!(read(), stored);
        // An unrelated change to a secondary object must invalidate the baseline.
        let concurrent = format!("other_{id}");
        run(format!(
            "ALTER TABLE {name} ADD CONSTRAINT {concurrent} CHECK (code IS NOT NULL)"
        ));
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            assert!(
                v.status.error && v.status.message.contains("已更改"),
                "{}",
                v.status.message
            )
        });
        assert!(read().items(ItemGroup::Index).iter().any(|o| o.name == ix));
        run(format!("ALTER TABLE {name} DROP CONSTRAINT {concurrent}"));
        // The replacement FK may already be gone when a later MySQL ALTER fails.
        // Correcting the draft must apply the remaining columns, options and constraints.
        tab(cx, 3);
        edit(cx, "design-object-definition", "char_length(code) >= 9");
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            assert!(v.status.error, "{}", v.status.message)
        });
        assert_eq!(read().items(ItemGroup::ForeignKey).len(), usize::from(pg));
        tab(cx, 3);
        edit(cx, "design-object-definition", "char_length(code) >= 3");
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            assert!(!v.status.error, "{}", v.status.message)
        });
        let updated = read();
        assert_eq!(
            updated.items(ItemGroup::Trigger)[0].name,
            format!("{trigger}_2")
        );
        assert!(
            updated
                .items(ItemGroup::Index)
                .iter()
                .any(|o| o.name == format!("{ix}_2"))
        );
        if pg {
            assert_eq!(
                updated.items(ItemGroup::Index)[0].index_comment,
                "renamed index"
            );
        }
        assert!(updated.items(ItemGroup::Check)[0].definition.contains('3'));
        run(format!("INSERT INTO {name} VALUES (' def ','A')"));
        assert_eq!(
            run(format!("SELECT code FROM {name} ORDER BY code DESC")).results[0].rows[0][0].text(),
            "DEF"
        );
        assert!(
            query(format!("DELETE FROM {parent} WHERE code='ABC'"))
                .error
                .is_some()
        );
        if pg {
            assert_eq!(updated.options.storage, "fillfactor=80");
        } else {
            assert_eq!(updated.options.row_format.to_lowercase(), "compact");
        }
        for part in 1..=4 {
            tab(cx, part);
            h.click(cx, "design-object-delete");
        }
        let ddl = preview(cx);
        assert!(ddl.contains("DROP TRIGGER") && ddl.contains("DROP CONSTRAINT"));
        assert_eq!(read(), updated);
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            assert!(!v.status.error, "{}", v.status.message)
        });
        let end = read();
        assert!(ItemGroup::ALL.into_iter().all(|g| end.items(g).is_empty()));

        // Build an independent index so that its prefix lengths do not affect FK eligibility.
        add(cx, 1, &ix);
        let names = open_picker(&h, cx, "design-object-definition");
        for name in ["code", "tenant,key"] {
            pick_named(&h, cx, &names, name);
        }
        h.click(cx, ("picker-sort", 0usize));
        if !pg {
            enter_name(&h, cx, ("picker-prefix", 0usize), "7");
            enter_name(&h, cx, ("picker-prefix", 1usize), "9");
        }
        h.click(cx, ("picker-down", 0usize));
        h.click(cx, "picker-apply");
        let ddl = preview(cx);
        let keys = if pg {
            format!("{local_key}, {code} DESC")
        } else {
            format!("{local_key}(9), {code}(7) DESC")
        };
        assert!(ddl.contains(&keys), "{ddl}");
        assert_eq!(read(), end);
        let save_reopen = |cx: &mut TestAppContext| {
            h.click(cx, "new-table-save");
            h.update(cx, |v, _, _| {
                assert!(!v.status.error, "{}", v.status.message)
            });
            h.click(cx, ("database-close-table", 0usize));
            let target = object_list_row(&h, cx, &table.name);
            choose_tree_menu(&h, cx, target, "设计表");
            tab(cx, 1);
            open_picker(&h, cx, "design-object-definition");
        };
        save_reopen(cx);
        h.update(cx, |_, w, _| {
            assert_eq!(w.find(("picker-sort", 0usize)).label(), Some("升序"));
            assert_eq!(w.find(("picker-sort", 1usize)).label(), Some("降序"));
            if pg {
                assert!(w.try_find(("picker-prefix", 0usize)).is_none());
            } else {
                assert_eq!(w.find(("picker-prefix", 0usize)).value(), Some("9"));
                assert_eq!(w.find(("picker-prefix", 1usize)).value(), Some("7"));
            }
        });
        h.click(cx, ("picker-sort", 1usize));
        h.click(cx, ("picker-sort", 0usize));
        if !pg {
            h.click(cx, ("picker-prefix", 1usize));
            press(&h, cx, "ctrl-a");
            press(&h, cx, "backspace");
        }
        h.click(cx, "picker-apply");
        let sql = preview(cx);
        assert!(
            sql.contains(" ASC") && sql.contains(" DESC") && !sql.contains("(7)"),
            "{sql}"
        );
        save_reopen(cx);
        h.update(cx, |_, w, _| {
            assert_eq!(w.find(("picker-sort", 0usize)).label(), Some("降序"));
            assert_eq!(w.find(("picker-sort", 1usize)).label(), Some("升序"));
            if !pg {
                assert_eq!(w.find(("picker-prefix", 0usize)).value(), Some("9"));
                assert!(
                    w.find(("picker-prefix", 1usize))
                        .value()
                        .unwrap_or("")
                        .is_empty()
                );
            }
        });
        h.click(cx, "picker-apply");
        assert_eq!(preview(cx), "没有待保存的 SQL");
        run(format!("DROP TABLE {name}"));
        run(format!("DROP TABLE {parent}"));
        run(format!("DROP TABLE {other_schema}.{parent}"));
        if pg {
            run(format!("DROP SCHEMA {other_schema}"));
        }
        if !pg {
            use devkit::database::catalog::{
                TableChange,
                design::{DesignEdit, DesignItem, PartialDesign},
            };
            // MariaDB renders a column CHECK inside the original column definition.
            run(format!(
                "CREATE TABLE {name} (n int DEFAULT 5 CHECK (n > 0))"
            ));
            let BrowseReply::Design(c) = block_on(
                browser
                    .load(BrowseRequest::Design {
                        table: table.clone(),
                    })
                    .unwrap(),
            )
            .unwrap()
            .unwrap() else {
                panic!("expected design")
            };
            let mut after = c.snapshot.definition.clone();
            after.objects.items_mut(ItemGroup::Check)[0].definition = "n >= 5".into();
            let kept = format!("kept_{id}");
            let pending = format!("pending_{id}");
            for (name, body) in [
                (&kept, "SET NEW.n = NEW.n"),
                (&pending, "SET NEW.missing_design_column = 1"),
            ] {
                let mut item = DesignItem::new(ItemGroup::Trigger);
                item.name = name.clone();
                item.definition = body.into();
                after.objects.items_mut(ItemGroup::Trigger).push(item);
            }
            let save = |edit: DesignEdit| {
                block_on(
                    browser
                        .load(BrowseRequest::ChangeTable {
                            table: table.clone(),
                            change: TableChange::Design(Box::new(edit)),
                        })
                        .unwrap(),
                )
                .unwrap()
            };
            let failure = save(DesignEdit {
                before: Some(c.snapshot),
                after,
            })
            .unwrap_err();
            let partial = failure
                .downcast_ref::<PartialDesign>()
                .expect("expected a confirmed partial save");
            assert_eq!(
                partial
                    .catalog
                    .snapshot
                    .definition
                    .objects
                    .items(ItemGroup::Trigger)[0]
                    .name,
                kept
            );
            let mut retry = DesignEdit {
                before: Some(partial.catalog.snapshot.clone()),
                after: partial.draft.clone(),
            };
            let remaining = retry
                .sql(&table, devkit::database::DriverKind::Mysql)
                .unwrap()
                .join(";");
            assert!(
                remaining.contains(&pending) && !remaining.contains(&kept),
                "{remaining}"
            );
            retry
                .after
                .objects
                .items_mut(ItemGroup::Trigger)
                .iter_mut()
                .find(|t| t.name == pending)
                .unwrap()
                .definition = "SET NEW.n = NEW.n".into();
            save(retry).unwrap();
            run(format!("INSERT INTO {name} () VALUES ()"));
            assert_eq!(
                run(format!("SELECT n FROM {name}")).results[0].rows[0][0].text(),
                "5"
            );
            assert!(
                query(format!("INSERT INTO {name} VALUES (2)"))
                    .error
                    .is_some()
            );
            run(format!("DROP TABLE {name}"));
        }
        if pg {
            run(format!("DROP FUNCTION {function}()"));
        }
    }
}
