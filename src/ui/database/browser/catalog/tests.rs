use super::super::{
    BrowseReply, BrowseRequest, CatalogState, DriverKind, Node, Object, Section, SqliteObjectKind,
    test_support,
};
use crate::ui::{Tool, test_support::Harness};
use gpui_kit::TestAppContext;

#[gpui_kit::test]
fn browser_catalog_refresh_ignores_replaced_nodes_and_keeps_selection_on_error(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, Tool::Base64, "");
    test_support::add_connection(&h, cx, "catalog");
    h.update(cx, |view, window, cx| {
        let connection = &mut view.database.connections[0];
        let folder = Object::sql_folder("main", None, Section::Views);
        let item = Object::CatalogItem {
            database: "main".into(),
            section: Section::Views,
            procedure: false,
            name: "saved_view".into(),
        };
        let mut node = Node::new(folder.clone());
        let id = node.id;
        node.loaded = true;
        node.loading = true;
        node.children.push(Node::new(item.clone()));
        connection.browse.catalog.nodes.push(node);
        connection.browse.catalog.selected = Some(folder.clone());
        connection.browse.catalog.list_selection = Some(item.clone());
        let request = BrowseRequest::SqliteObjects(SqliteObjectKind::View);
        connection.apply_catalog(
            Some(&folder),
            Some(id ^ 1),
            &request,
            Ok(BrowseReply::Names(vec![])),
            window,
            cx,
        );
        assert!(connection.browse.working());
        assert!(!connection.browse.submitting());
        assert_eq!(connection.browse.catalog.listed_nodes()[0].object, item);

        connection.apply_catalog(
            Some(&folder),
            Some(id),
            &request,
            Err(anyhow::anyhow!("offline")),
            window,
            cx,
        );
        assert!(!connection.browse.working());
        assert_eq!(
            connection.browse.catalog.nodes[0].error.as_deref(),
            Some("offline")
        );
        assert_eq!(
            connection.browse.catalog.list_selection.as_ref(),
            Some(&item)
        );

        connection.apply_catalog(
            Some(&folder),
            Some(id),
            &request,
            Ok(BrowseReply::Names(vec![])),
            window,
            cx,
        );
        assert_eq!(connection.browse.catalog.selected.as_ref(), Some(&folder));
        assert!(connection.browse.catalog.list_selection.is_none());
        assert!(connection.browse.catalog.listed_nodes().is_empty());
        assert!(connection.browse.catalog.nodes[0].error.is_none());
    });
}

#[test]
fn browser_catalog_refresh_reuses_loaded_branches_only_while_access_is_unchanged() {
    let mut catalog = CatalogState::default();
    let kind = DriverKind::Postgres;
    let database = Object::Database("test_db".into());
    let schema = Object::Schema {
        database: "test_db".into(),
        name: "public".into(),
    };
    let mut node = Node::new(database.clone());
    let id = node.id;
    node.loaded = true;
    node.expanded = true;
    node.children.push(Node::new(schema.clone()));
    catalog.nodes.push(node);
    catalog.select(&database, false);
    catalog.select_list_item(schema.clone());

    assert!(catalog.begin_load(kind, None).is_some());
    assert!(catalog.begin_load(kind, None).is_none());
    assert!(!catalog.finish_root(kind, Err("offline".into())));
    assert!(!catalog.is_loading());
    assert_eq!(catalog.list_selection.as_ref(), Some(&schema));
    assert_eq!(catalog.listed_nodes()[0].object, schema);

    assert!(catalog.begin_load(kind, None).is_some());
    assert!(catalog.finish_root(kind, Ok(vec![Node::new(database.clone())])));
    assert!(catalog.error.is_none());
    let kept = catalog.find(&database).unwrap();
    assert_eq!(kept.id, id);
    assert!(kept.expanded && kept.loaded);
    assert_eq!(catalog.list_selection.as_ref(), Some(&schema));

    let mut restricted = Node::new(database.clone());
    restricted.can_open = false;
    assert!(catalog.begin_load(kind, None).is_some());
    assert!(catalog.finish_root(kind, Ok(vec![restricted])));
    assert!(catalog.listed_nodes().is_empty());
    assert!(catalog.list_selection.is_none());
    assert!(catalog.begin_load(kind, Some(&database)).is_none());
}
