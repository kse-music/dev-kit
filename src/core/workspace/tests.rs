use super::*;
use std::fs;

#[test]
fn independent_history_writes_filter_by_date_page_and_delete_atomically() {
    use crate::api::{History, Request};
    use chrono::{DateTime, Utc};
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("workspace.sqlite3");
    let writer = Store::at(path.clone());
    writer.save(&Workspace::default()).unwrap();
    let stale = Store::at(path.clone());
    let mut workspace = stale.load().unwrap();
    let entries = (0..10_000)
        .map(|index| History {
            id: format!("synthetic-{index}"),
            timestamp: match index % 3 {
                0 => "2026-12-03T00:00:00+08:00",
                1 => "2026-12-04T00:00:00+08:00",
                _ => "2026-12-02T23:59:59.999999999+08:00",
            }
            .into(),
            request: Request {
                name: if index % 10 == 0 {
                    "history-match"
                } else {
                    "other"
                }
                .into(),
                ..Request::default()
            },
            status: None,
            duration_ms: 0,
            outcome: "passed".into(),
            output: Default::default(),
        })
        .collect::<Vec<_>>();
    writer.prepare_history_write().unwrap()(HistoryChange::Append(&entries)).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP INDEX api_history_execution_second")
        .unwrap();
    let range = HistoryRange::new(
        "2026-12-02T16:00:00Z".parse::<DateTime<Utc>>().unwrap(),
        "2026-12-03T16:00:00Z".parse::<DateTime<Utc>>().unwrap(),
    )
    .unwrap();
    let reader = writer.history_reader().unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let first = reader
        .page_after("match", Some(&range), 0, None, &cancel)
        .unwrap();
    let second = reader
        .page_after("match", Some(&range), 1, first.next.as_ref(), &cancel)
        .unwrap();
    assert_eq!(first.entries.len(), 50);
    assert_eq!(second.entries.len(), 50);
    assert_eq!(first.entries[0].id, "synthetic-9990");
    assert_eq!(second.entries[0].id, "synthetic-8490");
    assert!(
        db.prepare(
            "SELECT 1 FROM sqlite_schema WHERE type='index' AND name='api_history_execution_second'"
        )
        .unwrap()
        .exists([])
        .unwrap()
    );
    workspace.dark = !workspace.dark;
    stale.save(&workspace).unwrap();
    assert!(
        first
            .entries
            .iter()
            .chain(&second.entries)
            .all(|entry| { entry.timestamp == "2026-12-03T00:00:00+08:00" })
    );
    let cancelled = std::sync::atomic::AtomicBool::new(true);
    assert!(
        reader
            .page_after("", Some(&range), 0, None, &cancelled)
            .is_err()
    );
    db.execute_batch(
        "CREATE TRIGGER reject_history BEFORE DELETE ON api_history
      BEGIN SELECT RAISE(ABORT, 'synthetic delete failure'); END;",
    )
    .unwrap();
    assert!(writer.prepare_history_write().unwrap()(HistoryChange::ClearRange(&range)).is_err());
    assert!(reader.entry("synthetic-0").is_ok());
    db.execute_batch("DROP TRIGGER reject_history;").unwrap();
    writer.prepare_history_write().unwrap()(HistoryChange::ClearRange(&range)).unwrap();
    assert!(reader.entry("synthetic-0").is_err());
    assert!(reader.entry("synthetic-1").is_ok());
    assert!(reader.entry("synthetic-2").is_ok());
    let total: (i64, i64) = db.query_row(
        "SELECT (SELECT count(*) FROM api_history), (SELECT count(*) FROM api_history_snapshots)",
        [], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(total, (6666, 6666));
    assert_eq!(writer.load().unwrap(), workspace);
}

#[test]
fn shortcuts_round_trip_without_changing_tool_drafts() {
    use crate::preferences::{Shortcut, Shortcuts};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workspace.sqlite3");
    let store = Store::at(path.clone());
    let mut original = Workspace::default();
    let mut draft = Draft::new(Tool::Json);
    draft.input = "existing draft".into();
    original.remember_tool_draft(draft);
    store.save(&original).unwrap();
    let mut loaded = store.load().unwrap();
    assert_eq!(loaded, original);
    loaded
        .shortcuts
        .set(
            Shortcut::Search,
            &gpui_kit::Keystroke::parse("ctrl-shift-j").unwrap(),
        )
        .unwrap();
    store.save(&loaded).unwrap();
    assert_eq!(Store::at(path.clone()).load().unwrap(), loaded);
    loaded.shortcuts = Shortcuts::default();
    store.save(&loaded).unwrap();
    assert_eq!(Store::at(path).load().unwrap(), original);
}

#[test]
fn execution_history_is_portable_and_reads_full_details_only_on_request() {
    use crate::api::{Field, History, Request, RequestOutput, Response};
    use base64::{Engine, engine::general_purpose::STANDARD};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workspace.sqlite3");
    let store = Store::at(path.clone());
    let mut workspace = Workspace::default();
    let mut entry = History {
        id: "execution".into(),
        timestamp: "2026-01-01T00:00:00Z".into(),
        request: Request::default(),
        status: Some(204),
        duration_ms: 5,
        outcome: "通过".into(),
        output: Default::default(),
    };
    entry.request.body.kind = crate::api::BodyKind::Text;
    entry.request.body.text = "SYNTHETIC_HISTORY_INPUT".into();
    entry.request.name = "SYNTHETIC_HISTORY_NAME".into();
    entry.request.url = "https://example.test/SYNTHETIC_HISTORY_REQUEST_URL".into();
    entry
        .request
        .headers
        .push(Field::new("Authorization", "SYNTHETIC_HISTORY_AUTH"));
    entry.request.raw_headers = Some("Authorization:   SYNTHETIC_HISTORY_AUTH".into());
    entry.output = RequestOutput {
        response: Some(Response {
            status: 204,
            headers: vec![
                ("Set-Cookie".into(), "SYNTHETIC_HISTORY_COOKIE_1".into()),
                ("Set-Cookie".into(), "SYNTHETIC_HISTORY_COOKIE_2".into()),
            ],
            body: b"SYNTHETIC_HISTORY_BODY".as_slice().into(),
            url: "https://example.test/SYNTHETIC_HISTORY_RESPONSE_URL".into(),
            ..Default::default()
        }),
        ..Default::default()
    }
    .into();
    store
        .save_with_history(
            &workspace,
            &[HistoryChange::Append(std::slice::from_ref(&entry))],
        )
        .unwrap();
    assert_eq!(
        store.history_reader().unwrap().entry(&entry.id).unwrap(),
        entry
    );
    let bytes = fs::read(&path).unwrap();
    let public = String::from_utf8_lossy(&bytes);
    for marker in [
        "SYNTHETIC_HISTORY_AUTH",
        "SYNTHETIC_HISTORY_COOKIE",
        "SYNTHETIC_HISTORY_INPUT",
        "SYNTHETIC_HISTORY_NAME",
        "SYNTHETIC_HISTORY_REQUEST_URL",
        "SYNTHETIC_HISTORY_RESPONSE_URL",
    ] {
        assert!(public.contains(marker));
    }
    let copied_dir = tempfile::tempdir().unwrap();
    let copied_path = copied_dir.path().join("workspace.sqlite3");
    fs::copy(&path, &copied_path).unwrap();
    let copied = Store::at(copied_path);
    assert_eq!(
        copied.history_reader().unwrap().entry(&entry.id).unwrap(),
        entry
    );
    assert_eq!(
        copied
            .history_reader()
            .unwrap()
            .page("history_name", 0, &Default::default())
            .unwrap()
            .entries[0]
            .id,
        entry.id
    );

    let db = rusqlite::Connection::open(&path).unwrap();
    let plain_summary: String = db
        .query_row(
            "SELECT json_extract(request, '$.summary') FROM api_history WHERE id=?1",
            [&entry.id],
            |r| r.get(0),
        )
        .unwrap();
    let plain_snapshot: Vec<u8> = db
        .query_row(
            "SELECT ciphertext FROM api_history_snapshots WHERE history_id=?1",
            [&entry.id],
            |r| r.get(0),
        )
        .unwrap();
    let encrypt_legacy = |plain: &[u8], binding: &str| {
        super::protected::protect(
            &path,
            plain
                .strip_prefix(super::api_requests::PLAIN_JSON_PREFIX)
                .unwrap()
                .to_vec(),
            binding.as_bytes(),
            true,
        )
        .unwrap()
    };
    let legacy_summary = STANDARD.encode(encrypt_legacy(
        &STANDARD.decode(plain_summary).unwrap(),
        "DevKit/api-history-summary/execution",
    ));
    let legacy_snapshot = encrypt_legacy(&plain_snapshot, "DevKit/api-history/execution");
    db.execute(
        "UPDATE api_history SET request=json_set(request, '$.summary', ?1) WHERE id=?2",
        rusqlite::params![legacy_summary, &entry.id],
    )
    .unwrap();
    db.execute(
        "UPDATE api_history_snapshots SET ciphertext=?1 WHERE history_id=?2",
        rusqlite::params![legacy_snapshot, &entry.id],
    )
    .unwrap();
    assert_eq!(
        store.history_reader().unwrap().entry(&entry.id).unwrap(),
        entry
    );
    let count = || {
        db.query_row("SELECT count(*) FROM api_history_snapshots", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    assert_eq!(count(), 1);
    db.execute("DELETE FROM api_history_snapshots", []).unwrap();
    let store = Store::at(path);
    assert_eq!(store.load().unwrap(), workspace);
    let reader = store.history_reader().unwrap();
    for query in [
        "history_name",
        "history_request_url",
        "history_response_url",
    ] {
        let page = reader.page(query, 0, &Default::default()).unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(
            page.entries[0].address,
            entry.output.response.as_ref().unwrap().url
        );
        assert_eq!(page.entries[0].status, Some(204));
    }
    assert!(
        reader
            .entry(&entry.id)
            .unwrap_err()
            .to_string()
            .contains("执行历史缺少快照")
    );
    workspace.dark = !workspace.dark;
    store.save(&workspace).unwrap();
    assert_eq!(
        reader
            .page("", 0, &Default::default())
            .unwrap()
            .entries
            .len(),
        1
    );
    store
        .save_with_history(&workspace, &[HistoryChange::Delete(&entry.id)])
        .unwrap();
    assert_eq!(count(), 0);
    assert!(
        reader
            .page("", 0, &Default::default())
            .unwrap()
            .entries
            .is_empty()
    );
}

#[test]
fn history_pages_search_across_pages_and_preserve_existing_order() {
    use crate::api::{History, Request, RequestOutput};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workspace.sqlite3");
    let store = Store::at(path.clone());
    let workspace = Workspace::default();
    let entries = (0..52)
        .map(|n| History {
            id: format!("history-{n}"),
            timestamp: String::new(),
            request: Request {
                id: format!("request-{n}"),
                name: format!("合成请求 {n}"),
                ..Default::default()
            },
            status: None,
            duration_ms: 0,
            outcome: "失败".into(),
            output: RequestOutput {
                error: Some(format!("Synthetic error {n}")),
                ..Default::default()
            }
            .into(),
        })
        .collect::<Vec<_>>();
    store
        .save_with_history(&workspace, &[HistoryChange::Append(&entries)])
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let reader = store.history_reader().unwrap();
    let cancel = Default::default();
    let first = reader.page("", 0, &cancel).unwrap();
    let second = reader.page("", 1, &cancel).unwrap();
    assert_eq!(first.entries.len(), 50);
    assert!(first.has_next);
    assert_eq!(first.entries[0].id, "history-51");
    assert_eq!(
        second
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        ["history-1", "history-0"]
    );
    assert!(!second.has_next);
    let search = reader.page("合成请求 0", 0, &cancel).unwrap();
    assert_eq!(search.entries.len(), 1);
    assert_eq!(search.entries[0].id, "history-0");
    assert_eq!(reader.entry("history-0").unwrap(), entries[0]);
    let position = || {
        db.query_row(
            "SELECT position FROM api_history WHERE id = 'history-51'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    let original_position = position();
    let mut new = entries[0].clone();
    new.id = "new-record".into();
    let stale = Store::at(path.clone());
    stale.load().unwrap();
    let failed = [new.clone(), entries[0].clone()];
    assert!(
        store
            .save_with_history(&workspace, &[HistoryChange::Append(&failed)])
            .is_err()
    );
    assert!(reader.entry("new-record").is_err());
    store
        .save_with_history(
            &workspace,
            &[HistoryChange::Append(std::slice::from_ref(&new))],
        )
        .unwrap();
    assert_eq!(position(), original_position);
    assert_eq!(
        reader.page("", 0, &cancel).unwrap().entries[0].id,
        "new-record"
    );
    assert!(
        stale
            .save_with_history(&workspace, &[HistoryChange::Clear])
            .is_err()
    );
    assert_eq!(reader.entry("new-record").unwrap(), new);
    store
        .save_with_history(&workspace, &[HistoryChange::Clear])
        .unwrap();
    assert!(reader.page("", 0, &cancel).unwrap().entries.is_empty());
    let snapshots: i64 = db
        .query_row("SELECT count(*) FROM api_history_snapshots", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(snapshots, 0);
}

#[test]
fn changing_data_directory_preserves_api_data_and_redirects_saves() {
    use crate::api::{Container, Field, History, Request, RequestOutput, Response};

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
                body: [0, 255, 42].as_slice().into(),
                ..Response::default()
            }),
            ..RequestOutput::default()
        }
        .into(),
    );
    let history = History {
        id: "relocated-history".into(),
        timestamp: String::new(),
        output: workspace.api.request_outputs[&request.id].clone(),
        request: request.clone(),
        status: None,
        duration_ms: 0,
        outcome: "完成".into(),
    };
    workspace.api.requests.push(request);
    source
        .save_with_history(
            &workspace,
            &[HistoryChange::Append(std::slice::from_ref(&history))],
        )
        .unwrap();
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
    let reader = destination.history_reader().unwrap();
    let page = reader.page("", 0, &Default::default()).unwrap();
    assert_eq!(page.entries[0].id, history.id);
    assert_eq!(reader.entry(&history.id).unwrap(), history);
    assert!(stale.history_reader().unwrap().entry(&history.id).is_err());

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
    assert!(workspace.tool_memory.is_empty());
    assert!(!store.path().exists());
}

#[test]
fn jwt_draft_is_saved_only_as_ciphertext_and_removed_on_clear() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let mut w = Workspace::default();
    w.remember_tool_draft(Draft::new(Tool::Json));
    w.tool_memory_mut(Tool::Jwt).editor_sizes = Some([420., 380.]);
    store.save(&w).unwrap();
    let db = rusqlite::Connection::open(store.path()).unwrap();
    let ciphertext = || {
        db.query_row(
            "SELECT ciphertext FROM protected_tool_drafts WHERE tool='jwt'",
            [],
            |r| r.get::<_, Vec<u8>>(0),
        )
    };
    assert!(matches!(
        ciphertext(),
        Err(rusqlite::Error::QueryReturnedNoRows)
    ));
    let store = Store::at(store.path().to_owned());
    let mut w = store.load().unwrap();
    assert!(w.tool_draft(Tool::Jwt).is_none());

    let marker = "synthetic-draft-marker";
    let mut draft = Draft::new(Tool::Jwt);
    draft.input = marker.into();
    draft.secondary = marker.into();
    draft.options.insert("test-field".into(), marker.into());
    w.remember_tool_draft(draft);
    store.save(&w).unwrap();
    let bytes = fs::read(store.path()).unwrap();
    assert!(
        !bytes
            .windows(marker.len())
            .any(|bytes| bytes == marker.as_bytes())
    );
    assert_eq!(Store::at(store.path().to_owned()).load().unwrap(), w);

    let public: Option<String> = db
        .query_row(
            "SELECT last_draft FROM tool_memory WHERE tool='jwt'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(public.is_none());
    let saved = ciphertext().unwrap();
    w.dark = !w.dark;
    store.save(&w).unwrap();
    assert_eq!(ciphertext().unwrap(), saved);

    w.remember_tool_draft(Draft::new(Tool::Jwt));
    store.save(&w).unwrap();
    assert!(matches!(
        ciphertext(),
        Err(rusqlite::Error::QueryReturnedNoRows)
    ));
    let loaded = store.load().unwrap();
    assert!(loaded.tool_draft(Tool::Jwt).is_none());
    assert_eq!(
        loaded.tool_memory[&Tool::Jwt].editor_sizes,
        Some([420., 380.])
    );
}

#[test]
fn unreadable_jwt_draft_is_discarded_without_losing_connections() {
    use crate::database::{ConnectionConfig, ConnectionGroup, ConnectionProfile, SqliteConfig};

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    let mut workspace = Workspace::default();
    workspace.database.groups.push(ConnectionGroup {
        id: "local".into(),
        name: "Local databases".into(),
        collapsed: false,
    });
    workspace.database.connections.push(ConnectionProfile {
        id: "example".into(),
        name: "Example database".into(),
        group: Some("local".into()),
        config: ConnectionConfig::Sqlite(SqliteConfig {
            path: "example.db".into(),
        }),
        command: String::new(),
    });
    workspace.tool_memory_mut(Tool::Jwt).editor_sizes = Some([420., 380.]);
    let stale = Store::at(path.clone());
    stale.save(&workspace).unwrap();

    let db = rusqlite::Connection::open(&path).unwrap();
    let unreadable = super::protected::protect(
        &path,
        b"synthetic JWT draft".to_vec(),
        b"DevKit/test/other-draft-binding",
        true,
    )
    .unwrap();
    db.execute(
        "INSERT INTO protected_tool_drafts (tool, ciphertext) VALUES ('jwt', ?1)",
        [unreadable],
    )
    .unwrap();
    let has_ciphertext = || {
        db.prepare("SELECT 1 FROM protected_tool_drafts WHERE tool='jwt'")
            .unwrap()
            .exists([])
            .unwrap()
    };

    // A blocked cleanup leaves the workspace readable and retries on a later load.
    let store = Store::at(path.clone());
    let mut lock_db = rusqlite::Connection::open(&path).unwrap();
    let lock = lock_db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(store.load().unwrap(), workspace);
    assert!(!store.unavailable());
    assert!(has_ciphertext());
    drop(lock);

    let loaded = store.load().unwrap();
    assert_eq!(loaded, workspace);
    assert!(!has_ciphertext());

    let mut replacement = loaded;
    replacement.dark = !replacement.dark;
    assert!(matches!(
        stale
            .save(&replacement)
            .unwrap_err()
            .downcast::<SaveConflict>(),
        Ok(SaveConflict::Revision)
    ));
    let mut draft = Draft::new(Tool::Jwt);
    draft.input = "synthetic-replacement-input".into();
    replacement.remember_tool_draft(draft);
    store.save(&replacement).unwrap();
    assert_eq!(Store::at(path).load().unwrap(), replacement);
}

#[test]
fn api_request_snapshot_is_plaintext_and_preserves_legacy_requests_until_saved() {
    use crate::api::exchange::{CollectionFormat, export_projects};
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
                body: bytes.clone().into(),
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
            .body
            .as_ref(),
        bytes
    );
    let disk = String::from_utf8_lossy(&fs::read(store.path()).unwrap()).into_owned();
    let export = export_projects(
        &loaded.api,
        std::slice::from_ref(&loaded.api.containers[0].id),
        CollectionFormat::Talend,
    )
    .unwrap();
    for private in [
        "SYNTHETIC_AUTHORIZATION",
        "SYNTHETIC_QUERY_TOKEN",
        "SYNTHETIC_UNFINISHED_JSON",
        "synthetic-upload.bin",
        "synthetic-form-upload.bin",
        "SYNTHETIC_RESPONSE_COOKIE",
    ] {
        assert!(disk.contains(private));
        assert!(!export.contains(private));
    }
    let db = rusqlite::Connection::open(store.path()).unwrap();
    let snapshot = || {
        db.query_row("SELECT ciphertext FROM api_request_snapshots", [], |r| {
            r.get::<_, Vec<u8>>(0)
        })
        .unwrap()
    };
    let original = snapshot();
    let plain = original
        .strip_prefix(super::api_requests::PLAIN_JSON_PREFIX)
        .unwrap();
    let copy = tempfile::tempdir().unwrap();
    let copied_path = copy.path().join("workspace.sqlite3");
    fs::copy(store.path(), &copied_path).unwrap();
    assert_eq!(Store::at(copied_path).load().unwrap().api, loaded.api);

    let legacy = super::protected::protect(
        store.path(),
        plain.to_vec(),
        format!("DevKit/api-request/{}", request.id).as_bytes(),
        true,
    )
    .unwrap();
    db.execute("UPDATE api_request_snapshots SET ciphertext=?1", [&legacy])
        .unwrap();
    assert_eq!(store.load().unwrap().api, loaded.api);
    workspace.dark = !workspace.dark;
    store.save(&workspace).unwrap();
    assert_eq!(snapshot(), legacy);
    store.save_api_request(&workspace, &request.id).unwrap();
    assert_eq!(snapshot(), original);
    db.execute("UPDATE api_request_snapshots SET ciphertext=x'00'", [])
        .unwrap();
    let loaded = store.load().unwrap();
    assert!(
        loaded
            .api
            .request_is_unreadable(&workspace.api.requests[0].id)
    );
    assert!(loaded.api.request_outputs.is_empty());
    assert!(store.save(&workspace).is_err());
    assert_eq!(snapshot(), [0]);
}

#[test]
fn unreadable_api_snapshot_preserves_other_requests_connections_and_encrypted_data() {
    use crate::api::{Container, Field, Request};
    use crate::database::{ConnectionConfig, ConnectionProfile, SqliteConfig};

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    let store = Store::in_config_dir(tmp.path().to_owned());
    let project = Container::default();
    let unreadable_request = Request {
        parent: Some(project.id.clone()),
        headers: vec![Field::new("Authorization", "SYNTHETIC_AUTHORIZATION")],
        ..Request::default()
    };
    let unreadable_id = unreadable_request.id.clone();
    let readable_request = Request {
        parent: Some(project.id.clone()),
        headers: vec![Field::new("Authorization", "SYNTHETIC_READABLE")],
        ..Request::default()
    };
    let project_id = project.id.clone();
    let mut workspace = Workspace::default();
    workspace.api.containers.push(project);
    workspace.api.requests = vec![unreadable_request, readable_request.clone()];
    workspace.database.connections.push(ConnectionProfile {
        id: "example".into(),
        name: "Example database".into(),
        group: None,
        config: ConnectionConfig::Sqlite(SqliteConfig {
            path: "example.db".into(),
        }),
        command: String::new(),
    });
    store.save(&workspace).unwrap();

    let db = rusqlite::Connection::open(&path).unwrap();
    let ciphertext = |db: &rusqlite::Connection| -> Vec<u8> {
        db.query_row(
            "SELECT ciphertext FROM api_request_snapshots WHERE request_id=?1",
            [&unreadable_id],
            |r| r.get(0),
        )
        .unwrap()
    };
    let original = ciphertext(&db);
    let unreadable = super::protected::protect(
        &path,
        b"synthetic snapshot".to_vec(),
        b"DevKit/test/other-snapshot-binding",
        true,
    )
    .unwrap();
    db.execute(
        "UPDATE api_request_snapshots SET ciphertext=?1 WHERE request_id=?2",
        rusqlite::params![&unreadable, &unreadable_id],
    )
    .unwrap();

    let mut loaded = store.load().unwrap();
    assert!(!store.unavailable());
    assert_eq!(loaded.database, workspace.database);
    assert!(loaded.api.request_is_unreadable(&unreadable_id));
    assert_eq!(
        loaded.api.requests[0],
        workspace.api.requests[0].disk_snapshot()
    );
    assert_eq!(
        loaded.api.run_order(&project_id).unwrap(),
        [readable_request]
    );
    assert!(loaded.api.duplicate_resource(&project_id).is_err());
    let mut edited = loaded.clone();
    edited.api.requests[0].name = "Attempt to replace unavailable request".into();
    assert!(store.save(&edited).is_err());
    edited.api.unreadable_requests.clear();
    assert!(store.save(&edited).is_err());

    let other = Store::at(path.clone());
    let mut disk = other.load().unwrap();
    disk.dark = !disk.dark;
    other.save(&disk).unwrap();
    loaded.database.connections[0].name = "Renamed database".into();
    let new_request = Request {
        parent: Some(project_id),
        name: "New request".into(),
        ..Request::default()
    };
    loaded.api.requests.push(new_request.clone());
    workspace.api.requests.push(new_request);
    let (store, merged) = store
        .prepare_recovery(loaded)
        .unwrap()
        .commit(true, &[])
        .unwrap();
    assert!(merged.api.request_is_unreadable(&unreadable_id));
    assert_eq!(merged.dark, disk.dark);
    assert_eq!(merged.database.connections[0].name, "Renamed database");
    assert_eq!(ciphertext(&db), unreadable);

    let destination = tempfile::tempdir().unwrap();
    let moved = store.prepare_move(destination.path().to_owned()).unwrap()()
        .unwrap()
        .unwrap();
    let moved_db = rusqlite::Connection::open(moved.path()).unwrap();
    assert_eq!(ciphertext(&moved_db), unreadable);
    moved_db
        .execute(
            "UPDATE api_request_snapshots SET ciphertext=?1 WHERE request_id=?2",
            rusqlite::params![original, &unreadable_id],
        )
        .unwrap();
    let restored = moved.load().unwrap();
    assert!(restored.api.unreadable_requests.is_empty());
    assert_eq!(restored.database, merged.database);
    assert_eq!(restored.api, workspace.api);
    assert_eq!(ciphertext(&db), unreadable);

    moved_db
        .execute(
            "UPDATE api_request_snapshots SET ciphertext=?1 WHERE request_id=?2",
            rusqlite::params![&unreadable, &unreadable_id],
        )
        .unwrap();
    let mut remaining = moved.load().unwrap();
    remaining.api.remove_resource(&unreadable_id).unwrap();
    moved.save(&remaining).unwrap();
    assert_eq!(remaining.api.requests.len(), 2);
    assert_eq!(moved.load().unwrap(), remaining);
    assert!(
        !moved_db
            .prepare("SELECT 1 FROM api_request_snapshots WHERE request_id=?1")
            .unwrap()
            .exists([&unreadable_id])
            .unwrap()
    );
    assert_eq!(ciphertext(&db), unreadable);
}

#[test]
fn unreadable_history_summary_does_not_hide_new_history_or_break_search() {
    use crate::api::{History, Request};
    use std::sync::{Arc, atomic::AtomicBool};

    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let workspace = Workspace::default();
    let history = |id: &str, name: &str| History {
        id: id.into(),
        timestamp: "2026-01-01T00:00:00Z".into(),
        request: Request {
            name: name.into(),
            ..Request::default()
        },
        status: Some(200),
        duration_ms: 10,
        outcome: "passed".into(),
        output: Arc::default(),
    };
    store
        .save_with_history(
            &workspace,
            &[HistoryChange::Append(&[history("old", "Old history")])],
        )
        .unwrap();
    let db = rusqlite::Connection::open(store.path()).unwrap();
    db.execute(
        "UPDATE api_history SET request=json_set(request, '$.summary', 'AA==') WHERE id='old'",
        [],
    )
    .unwrap();
    store.prepare_history_write().unwrap()(HistoryChange::Append(&[history("new", "New history")]))
        .unwrap();

    let history = store.history_reader().unwrap();
    let cancel = AtomicBool::new(false);
    let page = history.page("", 0, &cancel).unwrap();
    assert_eq!(page.entries.len(), 2);
    assert!(
        page.entries
            .iter()
            .any(|entry| entry.id == "old" && entry.unreadable)
    );
    assert!(
        page.entries
            .iter()
            .any(|entry| entry.id == "new" && !entry.unreadable)
    );
    let filtered = history.page("new history", 0, &cancel).unwrap();
    assert_eq!(filtered.entries.len(), 1);
    assert_eq!(filtered.entries[0].id, "new");
}

#[test]
fn object_updates_are_atomic_and_leave_other_tool_drafts_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let mut original = Workspace::default();
    for (tool, input) in [(Tool::Json, "first"), (Tool::Base64, "second")] {
        original.remember_tool_draft(Draft {
            input: input.into(),
            ..Draft::new(tool)
        });
    }
    store.save(&original).unwrap();
    let db = rusqlite::Connection::open(store.path()).unwrap();
    db.execute_batch("CREATE TRIGGER keep_second BEFORE UPDATE ON tool_memory WHEN json_extract(OLD.last_draft, '$.input')='second' BEGIN SELECT RAISE(ABORT,'unexpected write'); END;").unwrap();
    let mut edited = original.clone();
    edited.dark = !original.dark;
    edited.remember_tool_draft(Draft {
        input: "updated".into(),
        ..Draft::new(Tool::Json)
    });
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
    second.tool_memory.remove(&Tool::Json);
    db.execute_batch("DROP TRIGGER keep_second; BEGIN IMMEDIATE")
        .unwrap();
    assert!(other.save(&second).is_err());
    db.execute_batch("ROLLBACK").unwrap();
    other.save(&second).unwrap();
    edited.remember_tool_draft(Draft {
        input: "stale".into(),
        ..Draft::new(Tool::Json)
    });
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
fn workspace_layout_and_chat2db_preferences_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    let store = Store::at(path.clone());
    let mut workspace = Workspace {
        database_sidebar_width: 332,
        api_sidebar_width: 279,
        es_index_details_width: 580,
        chat2db_width: 390,
        chat2db_model_id: Some("registered-model".to_owned()),
        ..Workspace::default()
    };
    workspace.general.sidebar_width = 318;
    store.save(&workspace).unwrap();
    assert_eq!(Store::at(path.clone()).load().unwrap(), workspace);

    workspace.general.sidebar_width = 275;
    workspace.chat2db_model_id = None;
    store.save(&workspace).unwrap();
    assert_eq!(Store::at(path).load().unwrap(), workspace);
}

#[test]
fn unreadable_or_unknown_database_blocks_all_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let workspace = Workspace::default();
    store.save(&workspace).unwrap();
    let updated = Workspace {
        dark: !workspace.dark,
        ..workspace.clone()
    };
    {
        let db = rusqlite::Connection::open(store.path()).unwrap();
        let version: i64 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        for unsupported in [version - 1, version + 1] {
            db.pragma_update(None, "user_version", unsupported).unwrap();
            let original = fs::read(store.path()).unwrap();
            assert_eq!(
                store.save(&updated).unwrap_err().to_string(),
                "工作区数据库版本无效"
            );
            assert_eq!(
                store.load().unwrap_err().to_string(),
                "工作区数据库版本无效"
            );
            assert!(store.unavailable());
            assert!(store.save(&updated).is_err());
            assert_eq!(fs::read(store.path()).unwrap(), original);
            db.pragma_update(None, "user_version", version).unwrap();
            assert_eq!(store.load().unwrap(), workspace);
        }
    }
    fs::write(store.path(), b"damaged").unwrap();
    assert!(store.load().is_err());
    assert!(store.save(&Workspace::default()).is_err());
    assert_eq!(fs::read(store.path()).unwrap(), b"damaged");
}

#[test]
fn connections_queries_widths_and_api_history_round_trip() {
    use crate::{
        api,
        database::{
            ConnectionConfig, ConnectionProfile, SqlDraft, SqliteConfig, TableColumnWidths,
            catalog::TableRef,
        },
    };
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let mut w = Workspace::default();
    w.models.local.claude = true;
    for id in ["second", "first"] {
        w.database.connections.push(ConnectionProfile {
            id: id.into(),
            name: "Database".into(),
            config: ConnectionConfig::Sqlite(SqliteConfig {
                path: "sample.db".into(),
            }),
            command: String::new(),
            group: None,
        });
        w.database.queries.insert(
            id.into(),
            vec![SqlDraft {
                id: 7,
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
    let entry = api::History {
        id: "h".into(),
        timestamp: "now".into(),
        request: api::Request {
            id: "removed".into(),
            ..Default::default()
        },
        status: Some(204),
        duration_ms: 4,
        outcome: "ok".into(),
        output: Default::default(),
    };
    w.database.object_column_widths = BTreeMap::from([
        ("first".into(), BTreeMap::from([("名称".into(), 280)])),
        ("second".into(), BTreeMap::from([("名称".into(), 160)])),
    ]);
    store
        .save_with_history(&w, &[HistoryChange::Append(std::slice::from_ref(&entry))])
        .unwrap();
    assert_eq!(store.load().unwrap(), w);
    assert_eq!(store.history_reader().unwrap().entry("h").unwrap(), entry);

    let mut invalid = w.clone();
    invalid
        .database
        .object_column_widths
        .insert("missing".into(), BTreeMap::from([("名称".into(), 200)]));
    assert!(store.save(&invalid).is_err());
    assert_eq!(store.load().unwrap(), w);

    w.database
        .object_column_widths
        .get_mut("first")
        .unwrap()
        .insert("名称".into(), 320);
    w.database.connections.remove(0);
    w.database.queries.remove("second");
    w.database.object_column_widths.remove("second");
    w.database.table_widths.remove("second");
    store.save(&w).unwrap();
    assert_eq!(store.load().unwrap(), w);
}
#[test]
fn recovery_merges_distinct_drafts_and_requires_a_choice_for_the_same_draft() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("workspace.sqlite3");
    let store = Store::at(path.clone());
    let mut base = Workspace::default();
    let update_draft = |workspace: &mut Workspace, tool, input: &str| {
        let mut draft = Draft::new(tool);
        draft.input = input.into();
        workspace.remember_tool_draft(draft);
    };
    for (tool, input) in [
        (Tool::Json, "first"),
        (Tool::Base64, "second"),
        (Tool::Diff, "third"),
    ] {
        update_draft(&mut base, tool, input);
    }
    store.save(&base).unwrap();
    let concurrent = Store::at(path.clone());
    let mut disk = concurrent.load().unwrap();
    let mut local = base.clone();
    update_draft(&mut local, Tool::Json, "local first");
    update_draft(&mut disk, Tool::Base64, "disk second");
    concurrent.save(&disk).unwrap();
    assert!(store.save(&local).unwrap_err().is::<super::SaveConflict>());
    let recovery = store.prepare_recovery(local.clone()).unwrap();
    assert!(!recovery.has_conflicts());
    let (store, merged) = recovery.commit(true, &[]).unwrap();
    assert_eq!(merged.tool_draft(Tool::Json).unwrap().input, "local first");
    assert_eq!(
        merged.tool_draft(Tool::Base64).unwrap().input,
        "disk second"
    );

    let concurrent = Store::at(path);
    let mut disk = concurrent.load().unwrap();
    local = merged;
    update_draft(&mut local, Tool::Json, "local collision");
    update_draft(&mut local, Tool::Diff, "local third");
    update_draft(&mut disk, Tool::Json, "disk collision");
    concurrent.save(&disk).unwrap();
    let recovery = store.prepare_recovery(local.clone()).unwrap();
    assert!(recovery.has_conflicts());

    update_draft(
        &mut disk,
        Tool::Base64,
        "new revision after confirmation appeared",
    );
    concurrent.save(&disk).unwrap();
    assert!(
        recovery
            .commit(true, &[])
            .err()
            .unwrap()
            .is::<super::SaveConflict>()
    );
    let recovery = store.prepare_recovery(local).unwrap();
    let (store, merged) = recovery.commit(false, &[]).unwrap();
    assert_eq!(
        merged.tool_draft(Tool::Json).unwrap().input,
        "disk collision"
    );
    assert_eq!(
        merged.tool_draft(Tool::Base64).unwrap().input,
        "new revision after confirmation appeared"
    );
    assert_eq!(merged.tool_draft(Tool::Diff).unwrap().input, "local third");
    assert_eq!(store.load().unwrap(), merged);
}

#[test]
fn recovery_reloads_a_moved_workspace_without_touching_the_original() {
    let temp = tempfile::tempdir().unwrap();
    let location = temp.path().join("original");
    let source = Store::in_config_dir(location.clone());
    let mut base = Workspace::default();
    base.remember_tool_draft(Draft::new(Tool::Json));
    source.save(&base).unwrap();
    let other = Store::in_config_dir(location);
    other.load().unwrap();
    let destination = temp.path().join("new");
    std::fs::create_dir(&destination).unwrap();
    other.prepare_move(destination.clone()).unwrap()()
        .unwrap()
        .unwrap();
    let mut local = base.clone();
    local.remember_tool_draft(Draft {
        input: "recover after move".into(),
        ..Draft::new(Tool::Json)
    });
    assert_eq!(
        source
            .save(&local)
            .unwrap_err()
            .downcast_ref::<super::SaveConflict>(),
        Some(&super::SaveConflict::Location)
    );
    let (recovered, workspace) = source
        .prepare_recovery(local.clone())
        .unwrap()
        .commit(true, &[])
        .unwrap();
    assert_eq!(workspace, local);
    assert_eq!(recovered.data_directory(), destination);
    assert_eq!(Store::at(source.path().to_owned()).load().unwrap(), base);
}
