use super::{ConnectionConfig, ConnectionProfile, DatabaseConnection, ServerConfig};
use crate::ui::test_support::Harness;
use gpui_kit::{AppContext, SharedString, TestAppContext, test::TestWindowExt};

pub(super) fn add_connection(h: &Harness, cx: &mut TestAppContext, id: &str) {
    h.update(cx, |view, window, cx| {
        let profile = ConnectionProfile {
            id: id.into(),
            name: id.into(),
            command: String::new(),
            group: None,
            config: ConnectionConfig::mysql(ServerConfig {
                host: "127.0.0.1".into(),
                port: 3306,
                user: "test-only".into(),
                database: "test-only".into(),
                tls: false,
            }),
        };
        let mut connection = DatabaseConnection::new(profile, window, cx);
        connection.password = "SYNTHETIC_GROUP_SESSION_PASSWORD".into();
        view.database.connections.push(connection);
        view.database.active = Some(id.into());
        cx.notify();
    });
    h.settle(cx);
}

pub(super) fn press(h: &Harness, cx: &mut TestAppContext, key: &str) {
    cx.update_window(h.window.into(), |_, window, cx| window.press(key, cx))
        .unwrap();
    h.settle(cx);
}

pub(super) fn double_click(
    h: &Harness,
    cx: &mut TestAppContext,
    target: impl Into<gpui_kit::ElementId>,
) {
    cx.update_window(h.window.into(), |_, window, cx| {
        window.double_click(target, cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn object_list_row(
    h: &Harness,
    cx: &mut TestAppContext,
    name: &str,
) -> (&'static str, usize) {
    h.update(cx, |view, _, _| {
        let connection = &view.database.connections[view.database.index().unwrap()];
        let row = connection
            .browse
            .catalog
            .listed_nodes()
            .iter()
            .position(|node| node.object.name() == name)
            .unwrap_or_else(|| panic!("missing object in the list: {name}"));
        ("database-object-list-row", row)
    })
}

pub(in crate::ui::database) fn open_sql_folders(
    h: &Harness,
    cx: &mut TestAppContext,
    database: &str,
) -> [SharedString; 4] {
    let (id, expanded) = h.update(cx, |view, _, _| {
        let browse = &view.database.connections[0].browse;
        assert!(browse.catalog.error.is_none(), "{:?}", browse.catalog.error);
        let node = super::Node::find(
            &browse.catalog.nodes,
            &super::Object::Database(database.into()),
        )
        .unwrap();
        (node.element_id(), node.expanded)
    });
    if !expanded {
        double_click(h, cx, id);
    }
    let schema = h.update(cx, |view, _, _| {
        let connection = &view.database.connections[0];
        if connection.profile.config.kind() != devkit::database::DriverKind::Postgres {
            return None;
        }
        let node = super::Node::find(
            &connection.browse.catalog.nodes,
            &super::Object::Schema {
                database: database.into(),
                name: "public".into(),
            },
        )
        .unwrap();
        Some((node.element_id(), node.expanded))
    });
    if let Some((schema, false)) = &schema {
        double_click(h, cx, schema.clone());
    }
    h.update(cx, |view, window, _| {
        assert!(window.try_find("database-query-page").is_none());
        let object = if schema.is_some() {
            super::Object::Schema {
                database: database.into(),
                name: "public".into(),
            }
        } else {
            super::Object::Database(database.into())
        };
        let node =
            super::Node::find(&view.database.connections[0].browse.catalog.nodes, &object).unwrap();
        assert!(node.error.is_none(), "{:?}", node.error);
        let names: Vec<_> = node.children.iter().map(|n| n.object.name()).collect();
        let expected = ["表", "视图", "函数", "查询"];
        for name in expected {
            assert!(names.contains(&name), "{names:?}");
        }
        expected.map(|name| {
            node.children
                .iter()
                .find(|n| n.object.name() == name)
                .unwrap()
                .element_id()
        })
    })
}

pub(in crate::ui::database) fn choose_query_database(
    h: &Harness,
    cx: &mut TestAppContext,
    target: &str,
) {
    h.update(cx, |view, window, cx| {
        let picker = &view.database.connections[0].query_tabs[&0]
            .database_picker
            .as_ref()
            .unwrap();
        let target = SharedString::from(target.to_owned());
        picker.update(cx, |state, cx| {
            state.set_selected_value(&target, window, cx);
            assert_eq!(state.selected_value(), Some(&target));
            cx.emit(super::super::SelectEvent::Confirm(Some(target)));
        });
    });
    h.settle(cx);
}

pub(super) fn enter_name(
    h: &Harness,
    cx: &mut TestAppContext,
    field: impl Into<gpui_kit::ElementId>,
    name: &str,
) {
    h.click(cx, field);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("ctrl-a", cx);
        window.input(name, cx);
    })
    .unwrap();
}
