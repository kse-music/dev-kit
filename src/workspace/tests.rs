use super::*;
use std::fs;

#[test]
fn version_one_workspace_keeps_existing_data_when_shortcuts_are_saved() {
    use crate::preferences::{Shortcut, Shortcuts};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workspace.sqlite3");
    let store = Store::at(path.clone());
    let mut original = Workspace::default();
    let mut draft = Draft::new(Tool::Json);
    draft.input = "existing draft".into();
    original.active_tab = Some(draft.id.clone());
    original.tabs.push(draft);
    store.save(&original).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE api_history_snapshots; ALTER TABLE workspace_state DROP COLUMN shortcuts; PRAGMA user_version=1;")
        .unwrap();
    let version = || {
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let mut loaded = store.load().unwrap();
    assert_eq!(loaded, original);
    assert_eq!(version(), 1);
    loaded
        .shortcuts
        .set(
            Shortcut::Search,
            &gpui_kit::Keystroke::parse("ctrl-shift-j").unwrap(),
        )
        .unwrap();
    store.save(&loaded).unwrap();
    assert_eq!(version(), 3);
    assert_eq!(Store::at(path.clone()).load().unwrap(), loaded);
    loaded.shortcuts = Shortcuts::default();
    store.save(&loaded).unwrap();
    assert_eq!(Store::at(path).load().unwrap(), original);
}

#[test]
fn version_two_history_keeps_legacy_summaries_and_protects_new_executions() {
    use crate::api::{Field, History, Request, RequestOutput, Response};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workspace.sqlite3");
    let store = Store::at(path.clone());
    let mut workspace = Workspace::default();
    let legacy = History {
        id: "old-execution".into(),
        timestamp: "old timestamp".into(),
        request: Request::default(),
        status: Some(204),
        duration_ms: 5,
        outcome: "通过".into(),
        output: None,
    };
    workspace.api.history.push(legacy.clone());
    store.save(&workspace).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE api_history_snapshots; PRAGMA user_version=2;")
        .unwrap();
    let mut loaded = store.load().unwrap();
    assert_eq!(loaded.api.history, [legacy.clone()]);
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );

    let mut entry = legacy.clone();
    entry.id = "new-execution".into();
    entry.request.body.kind = crate::api::BodyKind::Text;
    entry.request.body.text = "SYNTHETIC_HISTORY_INPUT".into();
    entry
        .request
        .headers
        .push(Field::new("Authorization", "SYNTHETIC_HISTORY_AUTH"));
    entry.request.raw_headers = Some("Authorization:   SYNTHETIC_HISTORY_AUTH".into());
    entry.output = Some(
        RequestOutput {
            response: Some(Response {
                status: 204,
                headers: vec![
                    ("Set-Cookie".into(), "SYNTHETIC_HISTORY_COOKIE_1".into()),
                    ("Set-Cookie".into(), "SYNTHETIC_HISTORY_COOKIE_2".into()),
                ],
                body: b"SYNTHETIC_HISTORY_BODY".to_vec(),
                ..Default::default()
            }),
            ..Default::default()
        }
        .into(),
    );
    loaded.api.history.insert(0, entry.clone());
    store.save(&loaded).unwrap();
    assert_eq!(
        Store::at(path.clone()).load().unwrap().api.history,
        [entry, legacy.clone()]
    );
    let bytes = fs::read(&path).unwrap();
    let public = String::from_utf8_lossy(&bytes);
    for marker in [
        "SYNTHETIC_HISTORY_AUTH",
        "SYNTHETIC_HISTORY_COOKIE",
        "SYNTHETIC_HISTORY_BODY",
        "SYNTHETIC_HISTORY_INPUT",
    ] {
        assert!(!public.contains(marker));
    }
    let count = || {
        db.query_row("SELECT count(*) FROM api_history_snapshots", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    assert_eq!(count(), 1);
    loaded.api.history.remove(0);
    store.save(&loaded).unwrap();
    assert_eq!(count(), 0);
    assert_eq!(Store::at(path).load().unwrap().api.history, [legacy]);
}

#[test]
fn changing_data_directory_preserves_encrypted_data_and_redirects_saves() {
    use crate::api::{Container, Field, Request, RequestOutput, Response};

    let root = tempfile::tempdir().unwrap();
    let source_dir = root.path().join("config");
    let target_dir = root.path().join("数据");
    fs::create_dir(&target_dir).unwrap();
    let source = Store::in_config_dir(source_dir.clone());
    let mut workspace = source.load().unwrap();
    let project = Container::default();
    let request = Request {
        parent: Some(project.id.clone()),
        headers: vec![Field::new("Authorization", "SYNTHETIC_RELOCATION_SECRET")],
        ..Request::default()
    };
    workspace.api.containers.push(project);
    workspace.api.request_outputs.insert(
        request.id.clone(),
        RequestOutput {
            response: Some(Response {
                body: vec![0, 255, 42],
                ..Response::default()
            }),
            ..RequestOutput::default()
        }
        .into(),
    );
    workspace.api.requests.push(request);
    source.save(&workspace).unwrap();
    let stale = Store::in_config_dir(source_dir.clone());
    stale.load().unwrap();
    let before = fs::read(source.path()).unwrap();
    let destination = source.prepare_move(target_dir.clone()).unwrap()()
        .unwrap()
        .unwrap();
    assert_eq!(destination.data_directory(), target_dir);
    assert_eq!(
        destination.local_tools_directory(),
        source.local_tools_directory()
    );
    assert_eq!(destination.load().unwrap(), workspace);

    workspace.dark = !workspace.dark;
    assert!(
        stale
            .save(&workspace)
            .unwrap_err()
            .to_string()
            .contains("数据目录已由其他实例更改")
    );
    destination.save(&workspace).unwrap();
    assert_eq!(fs::read(source.path()).unwrap(), before);
    let reopened = Store::in_config_dir(source_dir.clone());
    assert_eq!(reopened.load().unwrap(), workspace);

    // A disconnected target must not switch Startup back to the old database.
    fs::rename(&target_dir, root.path().join("offline")).unwrap();
    let unavailable = Store::in_config_dir(source_dir);
    assert_eq!(unavailable.data_directory(), target_dir);
    assert!(unavailable.load().is_err());
    assert!(unavailable.save(&workspace).is_err());
    assert_eq!(fs::read(source.path()).unwrap(), before);
}

#[test]
fn changing_data_directory_rejects_an_existing_database_and_concurrent_edits() {
    let root = tempfile::tempdir().unwrap();
    let source_dir = root.path().join("config");
    let target = tempfile::tempdir_in(root.path()).unwrap();
    let source = Store::in_config_dir(source_dir.clone());
    let mut workspace = source.load().unwrap();
    source.save(&workspace).unwrap();
    assert!(
        source.prepare_move(source_dir.clone()).unwrap()()
            .unwrap()
            .is_none()
    );

    let occupied = target.path().join("workspace.sqlite3");
    fs::write(&occupied, b"keep this file").unwrap();
    assert!(source.prepare_move(target.path().to_owned()).unwrap()().is_err());
    assert_eq!(fs::read(&occupied).unwrap(), b"keep this file");
    assert!(!source_dir.join("storage-location.json").exists());

    let unused = tempfile::tempdir_in(root.path()).unwrap();
    let pending = source.prepare_move(unused.path().to_owned()).unwrap();
    let other = Store::in_config_dir(source_dir.clone());
    other.load().unwrap();
    workspace.dark = !workspace.dark;
    other.save(&workspace).unwrap();
    assert!(pending().is_err());
    assert!(!unused.path().join("workspace.sqlite3").exists());
    assert_eq!(Store::in_config_dir(source_dir).load().unwrap(), workspace);
}

#[test]
fn new_workspace_starts_on_home_without_tool_drafts() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let workspace = store.load().unwrap();
    assert_eq!(workspace.module, Module::Home);
    assert!(workspace.follow_system_theme);
    assert_eq!(workspace.general.palette, None);
    assert!(workspace.tabs.is_empty());
    assert!(workspace.active_tab.is_none());
    assert!(!store.path().exists());
}

#[test]
fn sensitive_drafts_never_reach_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let mut w = Workspace::default();
    w.tabs.push(Draft::new(Tool::Json));
    let mut draft = Draft::new(Tool::Jwt);
    draft.input = "PRIVATE_TOKEN_DO_NOT_PERSIST".into();
    draft.secondary = "PRIVATE_TOKEN_DO_NOT_PERSIST".into();
    draft
        .options
        .insert("key".into(), "PRIVATE_TOKEN_DO_NOT_PERSIST".into());
    let memory = w.tool_memory_mut(Tool::Jwt);
    memory.last_closed = Some(draft.clone());
    memory.editor_sizes = Some([420., 380.]);
    w.tabs.push(draft);
    store.save(&w).unwrap();
    let bytes = String::from_utf8_lossy(&fs::read(store.path()).unwrap()).into_owned();
    assert!(!bytes.contains("PRIVATE_TOKEN_DO_NOT_PERSIST"));
    let loaded = store.load().unwrap();
    assert_eq!(loaded.tabs.len(), 1);
    let memory = loaded.tool_memory(Tool::Jwt).unwrap();
    assert!(memory.last_closed.is_none());
    assert_eq!(memory.editor_sizes, Some([420., 380.]));
}

#[test]
fn api_request_snapshot_protects_exact_body_uploads_and_binary_output() {
    use crate::api::{Body, BodyKind, Container, Field, Request, RequestOutput, Response};

    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let project = Container::default();
    let request = Request {
        parent: Some(project.id.clone()),
        headers: vec![Field::new("Authorization", "SYNTHETIC_AUTHORIZATION")],
        query: vec![Field::new("token", "SYNTHETIC_QUERY_TOKEN")],
        body: Body {
            kind: BodyKind::Json,
            text: "{\"password\": \"SYNTHETIC_UNFINISHED_JSON\"".into(),
            path: Some(tmp.path().join("synthetic-upload.bin")),
            binary: Some(vec![0, 255, 128, 42]),
            fields: vec![Field {
                file: true,
                path: Some(tmp.path().join("synthetic-form-upload.bin")),
                ..Field::new("attachment", "")
            }],
            ..Body::default()
        },
        ..Request::default()
    };
    let bytes = vec![0, 255, 13, 10, 128, 42];
    let mut workspace = Workspace::default();
    workspace.api.containers.push(project);
    workspace.api.requests.push(request.clone());
    workspace.api.request_outputs.insert(
        request.id.clone(),
        std::sync::Arc::new(RequestOutput {
            response: Some(Response {
                body: bytes.clone(),
                headers: vec![("Set-Cookie".into(), "SYNTHETIC_RESPONSE_COOKIE".into())],
                ..Response::default()
            }),
            ..RequestOutput::default()
        }),
    );
    store.save(&workspace).unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded.api.requests[0], request);
    assert_eq!(
        loaded.api.request_outputs[&request.id]
            .response
            .as_ref()
            .unwrap()
            .body,
        bytes
    );
    let disk = String::from_utf8_lossy(&fs::read(store.path()).unwrap()).into_owned();
    let export = crate::api::exchange::export(&loaded.api, None).unwrap();
    for private in [
        "SYNTHETIC_AUTHORIZATION",
        "SYNTHETIC_QUERY_TOKEN",
        "SYNTHETIC_UNFINISHED_JSON",
        "synthetic-upload.bin",
        "synthetic-form-upload.bin",
        "SYNTHETIC_RESPONSE_COOKIE",
    ] {
        assert!(!disk.contains(private));
        assert!(!export.contains(private));
    }
    let db = rusqlite::Connection::open(store.path()).unwrap();
    let cipher = || {
        db.query_row("SELECT ciphertext FROM api_request_snapshots", [], |r| {
            r.get::<_, Vec<u8>>(0)
        })
        .unwrap()
    };
    db.execute_batch("BEGIN IMMEDIATE; UPDATE api_request_snapshots SET ciphertext=x'01'")
        .unwrap();
    let journal = fs::read(tmp.path().join("workspace.sqlite3-journal")).unwrap();
    assert!(!journal.is_empty());
    for marker in [
        "SYNTHETIC_AUTHORIZATION",
        "SYNTHETIC_RESPONSE_COOKIE",
        "synthetic-upload.bin",
    ] {
        assert!(
            !journal
                .windows(marker.len())
                .any(|bytes| bytes == marker.as_bytes())
        );
    }
    db.execute_batch("ROLLBACK").unwrap();
    let original = cipher();
    workspace.dark = !workspace.dark;
    store.save(&workspace).unwrap();
    assert_eq!(cipher(), original);
    db.execute("UPDATE api_request_snapshots SET ciphertext=x'00'", [])
        .unwrap();
    assert!(store.load().is_err());
    assert!(store.save(&workspace).is_err());
    assert_eq!(cipher(), [0]);
}

#[test]
fn object_updates_are_atomic_and_leave_other_tabs_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let mut original = Workspace::default();
    for input in ["first", "second"] {
        original.tabs.push(Draft {
            input: input.into(),
            ..Draft::new(Tool::Json)
        });
    }
    original.active_tab = Some(original.tabs[0].id.clone());
    store.save(&original).unwrap();
    let db = rusqlite::Connection::open(store.path()).unwrap();
    db.execute_batch("CREATE TRIGGER keep_second BEFORE UPDATE ON tool_tabs WHEN OLD.input='second' BEGIN SELECT RAISE(ABORT,'unexpected write'); END;").unwrap();
    let mut edited = original.clone();
    edited.dark = !original.dark;
    edited.tabs[0].input = "updated".into();
    store.save(&edited).unwrap();
    assert_eq!(store.load().unwrap(), edited);
    let mut invalid = edited.clone();
    invalid.dark = !edited.dark;
    invalid.database.active_connection = Some("missing".into());
    assert!(store.save(&invalid).is_err());
    assert_eq!(Store::at(store.path().to_owned()).load().unwrap(), edited);
    let mut second = Store::at(store.path().to_owned()).load().unwrap();
    let other = Store::at(store.path().to_owned());
    other.load().unwrap();
    second.tabs.remove(0);
    second.active_tab = Some(second.tabs[0].id.clone());
    db.execute_batch("DROP TRIGGER keep_second; BEGIN IMMEDIATE")
        .unwrap();
    assert!(other.save(&second).is_err());
    db.execute_batch("ROLLBACK").unwrap();
    other.save(&second).unwrap();
    edited.tabs[0].input = "stale".into();
    assert!(
        store
            .save(&edited)
            .unwrap_err()
            .to_string()
            .contains("重新载入")
    );
    assert_eq!(store.load().unwrap(), second);
}

#[test]
fn unreadable_or_unknown_database_blocks_all_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    store.save(&Workspace::default()).unwrap();
    rusqlite::Connection::open(store.path())
        .unwrap()
        .pragma_update(None, "user_version", 77)
        .unwrap();
    let original = fs::read(store.path()).unwrap();
    assert!(store.load().is_err());
    assert!(store.unavailable());
    assert!(store.save(&Workspace::default()).is_err());
    assert_eq!(fs::read(store.path()).unwrap(), original);
    fs::write(store.path(), b"damaged").unwrap();
    assert!(store.load().is_err());
    assert!(store.save(&Workspace::default()).is_err());
    assert_eq!(fs::read(store.path()).unwrap(), b"damaged");
}

#[test]
fn ordered_connections_queries_widths_and_api_history_round_trip() {
    use crate::{
        api,
        database::{ConnectionProfile, SqlDraft, TableColumnWidths, catalog::TableRef},
    };
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let mut w = Workspace::default();
    w.models.local.claude = true;
    for id in ["second", "first"] {
        let c:ConnectionProfile=serde_json::from_value(serde_json::json!({"id":id,"name":"Database","config":{"driver":"sqlite","settings":{"path":"sample.db"}}})).unwrap();
        w.database.connections.push(c);
        w.database.queries.insert(
            id.into(),
            vec![SqlDraft {
                id: Some(7),
                name: Some("同名查询".into()),
                database: id.into(),
                command: format!("SELECT '{id}'"),
                ..Default::default()
            }],
        );
        let table = |schema| TableColumnWidths {
            table: TableRef {
                name: "items".into(),
                database: id.into(),
                schema,
            },
            widths: BTreeMap::from([("name".into(), 123)]),
        };
        w.database.table_widths.insert(
            id.into(),
            vec![
                table(Some("a".into())),
                table(None),
                table(Some(String::new())),
            ],
        );
    }
    w.database.active_connection = Some("first".into());
    w.api.history.push(api::History {
        id: "h".into(),
        timestamp: "now".into(),
        request: api::Request {
            id: "removed".into(),
            ..Default::default()
        },
        status: Some(204),
        duration_ms: 4,
        outcome: "ok".into(),
        output: None,
    });
    store.save(&w).unwrap();
    assert_eq!(store.load().unwrap(), w);
    w.database.connections.remove(0);
    w.database.queries.remove("second");
    w.database.table_widths.remove("second");
    store.save(&w).unwrap();
    assert_eq!(store.load().unwrap(), w);
}
