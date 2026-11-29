use super::{ConnectionConfig, DriverKind, Node, Object, Section, TableRef, Tool};
use crate::ui::{IndexPath, SelectEvent};
use crate::ui::{
    database::tests::{choose_connection_menu, choose_tree_menu},
    tests::Harness,
};
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};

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
    choose_tree_menu(&h, cx, main, "打开数据库");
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
    h.click(cx, "database-table-structure");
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
    let queries = find(cx, &folder(Section::Queries));
    choose_tree_menu(&h, cx, queries, "新建查询");
    h.update(cx, |v, w, cx| {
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
        assert_eq!(c.drafts[0].database, "main");
        assert!(matches!(c.browse.tables[0].object,TableRef {ref name,..} if name=="items"));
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
