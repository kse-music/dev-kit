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
    let db = rusqlite::Connection::open(&path).unwrap();
    assert!(
        db.prepare(
            "SELECT 1 FROM sqlite_schema WHERE type='index' AND name='api_history_execution_second'"
        )
        .unwrap()
        .exists([])
        .unwrap()
    );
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
            Shortcut::Run,
            &gpui_kit::Keystroke::parse("ctrl-shift-j").unwrap(),
        )
        .unwrap();
    store.save(&loaded).unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE workspace_state SET shortcuts = json_set(shortcuts, '$.search', 'f10')",
            [],
        )
        .unwrap();
    assert_eq!(Store::at(path.clone()).load().unwrap(), loaded);
    loaded.shortcuts = Shortcuts::default();
    store.save(&loaded).unwrap();
    assert_eq!(Store::at(path).load().unwrap(), original);
}

#[test]
fn execution_history_is_portable_and_reads_full_details_only_on_request() {
    use crate::api::{Field, History, Request, RequestOutput, Response};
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
fn history_search_keeps_literal_unicode_matches_after_external_updates() {
    use crate::api::{History, Request, RequestOutput, Response};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    let store = Store::at(path.clone());
    store.save(&Workspace::default()).unwrap();
    let request = Request {
        name: "Äudit 请求".into(),
        url: "https://example.test/original".into(),
        ..Default::default()
    };
    let mut entries = (0..270)
        .map(|i| History {
            id: format!("execution-{i}"),
            timestamp: "2026-12-04T12:00:00+08:00".into(),
            request: request.clone(),
            status: Some(200),
            duration_ms: 0,
            outcome: "passed".into(),
            output: Arc::default(),
        })
        .collect::<Vec<_>>();
    entries[0].output = Arc::new(RequestOutput {
        response: Some(Response {
            url: "https://example.test/Äredirect%_".into(),
            ..Default::default()
        }),
        ..Default::default()
    });
    store
        .history_writer()
        .unwrap()
        .write(HistoryChange::Append(&entries))
        .unwrap();
    let reader = store.history_reader().unwrap();
    let cancel = AtomicBool::new(false);
    let range = super::HistoryRange::new(
        "2026-12-04T04:00:00Z".parse().unwrap(),
        "2026-12-04T04:00:01Z".parse().unwrap(),
    )
    .unwrap();
    let first = reader
        .page_after("äUDIT", Some(&range), 0, None, &cancel)
        .unwrap();
    let second = reader
        .page_after("äUDIT", Some(&range), 1, first.next.as_ref(), &cancel)
        .unwrap();
    assert_eq!(second.entries[0].id, "execution-219");
    let search = || {
        reader
            .page_after("ÄREDIRECT%_", Some(&range), 0, None, &cancel)
            .unwrap()
    };
    assert_eq!(search().entries[0].id, "execution-0");
    assert_eq!(search().entries.len(), 1);
    assert!(
        reader
            .page("äredirectxx", 0, &cancel)
            .unwrap()
            .entries
            .is_empty()
    );

    let other = Store::at(path);
    let writer = other.history_writer().unwrap();
    writer.write(HistoryChange::Delete("execution-0")).unwrap();
    assert!(search().entries.is_empty());
    entries[0].request.name = "Replacement".into();
    entries[0].output = Arc::default();
    writer.append(entries.remove(0)).unwrap();
    assert_eq!(
        reader.page("replacement", 0, &cancel).unwrap().entries[0].id,
        "execution-0"
    );
    assert!(search().entries.is_empty());
    cancel.store(true, Ordering::Relaxed);
    assert!(reader.page("äUDIT", 0, &cancel).is_err());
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
fn new_workspace_starts_in_tools_without_tool_drafts() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let workspace = store.load().unwrap();
    assert_eq!(workspace.module, Module::Tools);
    assert!(workspace.follow_system_theme);
    assert_eq!(workspace.general.palette, None);
    assert!(workspace.tool_memory.is_empty());
    assert!(!store.path().exists());
}

#[test]
fn invalid_workspace_module_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    Store::at(path.clone()).save(&Workspace::default()).unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE workspace_state SET module='invalid' WHERE id=1", [])
        .unwrap();
    assert!(Store::at(path).load().is_err());
}

#[test]
fn jwt_draft_can_be_restored_from_a_single_file_and_removed_on_clear() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    let mut w = Workspace::default();
    w.remember_tool_draft(Draft::new(Tool::Json));
    w.tool_memory_mut(Tool::Jwt).editor_sizes = Some([420., 380.]);
    store.save(&w).unwrap();
    let db = rusqlite::Connection::open(store.path()).unwrap();
    let last_draft = || {
        db.query_row(
            "SELECT last_draft FROM tool_memory WHERE tool='jwt'",
            [],
            |r| r.get::<_, Option<String>>(0),
        )
        .unwrap()
    };
    assert!(last_draft().is_none());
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
    let destination = tempfile::tempdir().unwrap();
    let copied = destination.path().join("workspace.sqlite3");
    fs::copy(store.path(), &copied).unwrap();
    assert_eq!(Store::at(copied).load().unwrap(), w);

    let saved = last_draft().unwrap();
    assert_eq!(
        &serde_json::from_str::<Draft>(&saved).unwrap(),
        w.tool_draft(Tool::Jwt).unwrap()
    );
    w.dark = !w.dark;
    store.save(&w).unwrap();
    assert_eq!(last_draft().unwrap(), saved);

    w.remember_tool_draft(Draft::new(Tool::Jwt));
    store.save(&w).unwrap();
    assert!(last_draft().is_none());
    let loaded = store.load().unwrap();
    assert!(loaded.tool_draft(Tool::Jwt).is_none());
    assert_eq!(
        loaded.tool_memory[&Tool::Jwt].editor_sizes,
        Some([420., 380.])
    );
}

#[test]
fn invalid_jwt_draft_blocks_workspace_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    let workspace = Workspace::default();
    Store::at(path.clone()).save(&workspace).unwrap();

    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "INSERT INTO tool_memory (tool, last_draft) VALUES ('jwt', '{')",
        [],
    )
    .unwrap();
    let store = Store::at(path.clone());
    let before = fs::read(&path).unwrap();
    let error = store.load().unwrap_err();
    assert!(format!("{error:#}").contains("工作区字段 last_draft 格式无效"));
    assert!(store.unavailable());
    assert!(store.save(&workspace).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn deferred_api_outputs_respect_revision_checks_and_follow_disk_on_recovery() {
    use crate::api::{Container, Request, RequestOutput, Response};
    use std::sync::Arc;

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    let store = Store::at(path.clone());
    let project = Container::default();
    let request = Request {
        parent: Some(project.id.clone()),
        ..Request::default()
    };
    let id = request.id.clone();
    let output = |status| {
        Arc::new(RequestOutput {
            response: Some(Response {
                status,
                ..Response::default()
            }),
            ..RequestOutput::default()
        })
    };
    let mut workspace = Workspace::default();
    workspace.api.containers.push(project);
    workspace.api.requests.push(request);
    workspace
        .api
        .request_outputs
        .insert(id.clone(), output(200));
    store.save(&workspace).unwrap();
    let mut local = store.load_for_workbench().unwrap();
    let other = Store::at(path);
    let mut disk = other.load().unwrap();
    disk.api.request_outputs.insert(id.clone(), output(201));
    other.save(&disk).unwrap();

    assert!(
        store.prepare_request_output()(&id)
            .unwrap_err()
            .is::<super::SaveConflict>()
    );
    local.api.open_tabs.push(id.clone());
    local.api.active_request = Some(id.clone());
    assert!(store.save(&local).unwrap_err().is::<super::SaveConflict>());
    let mut second = local.clone();
    second.api.requests[0].name = "pending rename".into();
    let local = store.accumulate_recovery(&local, &second).unwrap();
    assert!(local.api.deferred_outputs.contains(&id));
    let recovery = store.prepare_recovery(local).unwrap();
    assert!(!recovery.has_conflicts());
    let (store, merged) = recovery.commit(false, &[]).unwrap();
    assert_eq!(merged.api.requests[0].name, "pending rename");
    assert_eq!(merged.api.active_request.as_ref(), Some(&id));
    assert_eq!(merged.api.request_outputs[&id], output(201));

    let mut local = store.load_for_workbench().unwrap();
    let loaded_output = store.prepare_request_output()(&id).unwrap();
    local.api.requests[0].name = "local rename".into();
    local.api.deferred_outputs.remove(&id);
    local
        .api
        .request_outputs
        .insert(id.clone(), Arc::new(loaded_output));
    let mut disk = other.load().unwrap();
    disk.dark = !disk.dark;
    other.save(&disk).unwrap();
    assert!(store.save(&local).unwrap_err().is::<super::SaveConflict>());
    let recovery = store.prepare_recovery(local).unwrap();
    assert!(!recovery.has_conflicts());
    let (_, merged) = recovery.commit(false, &[]).unwrap();
    assert_eq!(merged.api.requests[0].name, "local rename");
    assert_eq!(merged.api.request_outputs[&id], output(201));
    assert_eq!(merged.dark, disk.dark);
}

#[test]
fn api_request_definition_and_output_are_independent_and_exports_are_redacted() {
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
    let mut startup = store.load_for_workbench().unwrap();
    assert_eq!(startup.api.requests, [request.clone()]);
    assert!(startup.api.request_outputs.is_empty());
    assert!(startup.api.deferred_outputs.contains(&request.id));
    startup.api.active_request = Some(request.id.clone());
    startup.api.open_tabs.push(request.id.clone());
    store.autosave(&startup, &Default::default()).unwrap();
    assert_eq!(
        &store.prepare_request_output()(&request.id).unwrap(),
        workspace.api.request_outputs[&request.id].as_ref()
    );
    startup.api.requests[0].name = "重命名后保留响应".into();
    store.save(&startup).unwrap();
    assert_eq!(
        &store.prepare_request_output()(&request.id).unwrap(),
        workspace.api.request_outputs[&request.id].as_ref()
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
    let definition = || {
        db.query_row("SELECT definition FROM api_requests", [], |r| {
            r.get::<_, Vec<u8>>(0)
        })
        .unwrap()
    };
    let json: serde_json::Value = serde_json::from_slice(&definition()).unwrap();
    assert_eq!(json["request"]["cookies"], true);
    assert!(json.get("output").is_none());
    let copy = tempfile::tempdir().unwrap();
    let copied_path = copy.path().join("workspace.sqlite3");
    fs::copy(store.path(), &copied_path).unwrap();
    let copied = Store::at(copied_path.clone());
    assert_eq!(copied.load().unwrap().api, loaded.api);
    let copy_db = rusqlite::Connection::open(copied_path).unwrap();
    copy_db
        .execute("UPDATE api_request_outputs SET output=x'00'", [])
        .unwrap();
    let mut deferred = copied.load_for_workbench().unwrap();
    assert_eq!(deferred.api.requests, [request.clone()]);
    assert!(deferred.api.deferred_outputs.contains(&request.id));
    assert!(copied.prepare_request_output()(&request.id).is_err());
    deferred.api.requests[0].name = "rename without loading output".into();
    copied.save(&deferred).unwrap();
    deferred.api.requests.clear();
    deferred.api.deferred_outputs.clear();
    copied.save(&deferred).unwrap();
    let remaining: i64 = copy_db
        .query_row("SELECT count(*) FROM api_request_outputs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining, 0);

    db.execute("UPDATE api_requests SET definition=x'00'", [])
        .unwrap();
    let error = store.load().unwrap_err();
    assert!(format!("{error:#}").contains("API 数据格式无效"));
    assert!(store.unavailable());
    assert!(store.save(&workspace).is_err());
    assert_eq!(definition(), [0]);
}

#[test]
fn invalid_history_summary_reports_an_error_without_changing_the_snapshot() {
    use crate::api::{History, Request};

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    let store = Store::at(path.clone());
    let workspace = Workspace::default();
    let entry = History {
        id: "execution".into(),
        timestamp: "2026-01-01T00:00:00Z".into(),
        request: Request::default(),
        status: Some(200),
        duration_ms: 10,
        outcome: "passed".into(),
        output: Default::default(),
    };
    store
        .save_with_history(
            &workspace,
            &[HistoryChange::Append(std::slice::from_ref(&entry))],
        )
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE api_history SET summary='invalid summary'", [])
        .unwrap();

    let before = fs::read(&path).unwrap();
    let reader = store.history_reader().unwrap();
    let Err(error) = reader.page("", 0, &Default::default()) else {
        panic!("invalid history summary was accepted");
    };
    assert!(format!("{error:#}").contains("读取执行历史摘要失败"));
    assert_eq!(reader.entry(&entry.id).unwrap(), entry);
    assert_eq!(store.load().unwrap(), workspace);
    assert_eq!(fs::read(&path).unwrap(), before);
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
        assert_eq!(version, 2);
        let application: i64 = db
            .pragma_query_value(None, "application_id", |r| r.get(0))
            .unwrap();
        db.pragma_update(None, "application_id", 0).unwrap();
        let original = fs::read(store.path()).unwrap();
        assert_eq!(
            store.save(&updated).unwrap_err().to_string(),
            "工作区数据库标识无效"
        );
        assert_eq!(
            store.load().unwrap_err().to_string(),
            "工作区数据库标识无效"
        );
        assert_eq!(fs::read(store.path()).unwrap(), original);
        db.pragma_update(None, "application_id", application)
            .unwrap();
        assert_eq!(store.load().unwrap(), workspace);
        for unsupported in [version - 1, version + 1] {
            let message = "工作区数据库版本无效";
            db.pragma_update(None, "user_version", unsupported).unwrap();
            let original = fs::read(store.path()).unwrap();
            assert_eq!(store.save(&updated).unwrap_err().to_string(), message);
            assert_eq!(store.load().unwrap_err().to_string(), message);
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
fn legacy_connection_settings_load_without_rewriting_the_workspace() {
    use crate::database::ConnectionConfig;
    use serde_json::json;

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    Store::at(path.clone()).save(&Workspace::default()).unwrap();
    let drivers = [
        "dameng",
        "oracle",
        "mysql",
        "mariadb",
        "postgres",
        "kingbase",
        "sql-server",
    ];
    let db = rusqlite::Connection::open(&path).unwrap();
    for (position, driver) in (0_i64..).zip(drivers) {
        let server = json!({
            "host": "localhost", "port": 1234, "user": "example", "database": "example", "tls": true
        });
        let settings = if driver == "sql-server" {
            json!({"server": server})
        } else {
            server
        };
        let config = json!({"driver": driver, "settings": settings});
        db.execute(
            "INSERT INTO db_connections (id, position, name, config, command) VALUES (?1, ?2, ?1, ?3, '')",
            rusqlite::params![driver, position, config.to_string()],
        ).unwrap();
    }
    db.execute(
        "INSERT INTO db_queries (connection_id, query_id, position, database_name, command)
         VALUES ('dameng', 1, 0, 'example', 'SELECT 1')",
        [],
    )
    .unwrap();
    drop(db);

    let before = fs::read(&path).unwrap();
    let store = Store::at(path.clone());
    let mut workspace = store.load_for_workbench().unwrap();
    assert!(!store.unavailable());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(workspace.database.connections.len(), drivers.len());
    assert_eq!(workspace.database.queries["dameng"][0].command, "SELECT 1");
    for connection in &mut workspace.database.connections {
        assert_eq!(connection.config.system_objects_visibility(), Some(false));
        if let ConnectionConfig::SqlServer {
            trust_server_certificate,
            ..
        } = &mut connection.config
        {
            assert!(!*trust_server_certificate);
            *trust_server_certificate = true;
        }
        connection.config.set_system_objects_visibility(true);
    }
    store.save(&workspace).unwrap();
    assert_eq!(Store::at(path).load().unwrap(), workspace);
}

#[test]
fn invalid_connection_settings_still_block_workspace_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workspace.sqlite3");
    Store::at(path.clone()).save(&Workspace::default()).unwrap();
    let config = serde_json::json!({
        "driver": "oracle",
        "settings": {
            "host": "localhost", "port": 1234, "user": "example", "database": "example",
            "tls": false, "show_system_objects": "invalid-flag"
        }
    });
    rusqlite::Connection::open(&path).unwrap().execute(
        "INSERT INTO db_connections (id, position, name, config, command) VALUES ('db', 0, 'db', ?1, '')",
        [config.to_string()],
    ).unwrap();
    let before = fs::read(&path).unwrap();
    let store = Store::at(path.clone());
    let error = store.load_for_workbench().unwrap_err();
    assert_eq!(error.to_string(), "读取数据库连接配置失败");
    assert!(format!("{error:#}").contains("工作区字段 config 格式无效"));
    assert!(!format!("{error:#}").contains("invalid-flag"));
    assert!(store.unavailable());
    assert!(store.save(&Workspace::default()).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn query_scope_is_checked_on_both_save_and_load() {
    use crate::database::{ConnectionConfig, ConnectionProfile, ServerConfig, SqlDraft};
    let server = ServerConfig {
        host: "localhost".into(),
        port: 1234,
        user: "example".into(),
        database: "example".into(),
        tls: false,
    };
    for config in [
        ConnectionConfig::Oracle {
            server: server.clone(),
            show_system_objects: false,
        },
        ConnectionConfig::SqlServer {
            server: server.clone(),
            show_system_objects: false,
            trust_server_certificate: false,
        },
        ConnectionConfig::Dameng {
            server: server.clone(),
            show_system_objects: false,
        },
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.sqlite3"));
        let mut w = Workspace::default();
        let dameng = matches!(config, ConnectionConfig::Dameng { .. });
        w.database.connections.push(ConnectionProfile {
            id: "connection".into(),
            name: "example".into(),
            config,
            command: String::new(),
            group: None,
        });
        let mut draft = SqlDraft {
            database: "example".into(),
            schema: (!dameng).then(|| "example".into()),
            command: "SELECT 1".into(),
            ..Default::default()
        };
        w.database
            .queries
            .insert("connection".into(), vec![draft.clone()]);
        store.save(&w).unwrap();
        let saved = store.load().unwrap();
        if dameng {
            draft.database.clear();
        } else {
            draft.schema = None;
        }
        w.database.queries.insert("connection".into(), vec![draft]);
        assert!(store.save(&w).is_err());
        assert_eq!(store.load().unwrap(), saved);
        rusqlite::Connection::open(store.path())
            .unwrap()
            .execute(
                "UPDATE db_queries SET database_name='', schema_name=NULL",
                [],
            )
            .unwrap();
        assert!(store.load().is_err());
    }
}

#[test]
fn recovery_keeps_an_incompatible_driver_change_and_query_edit_separate() {
    use crate::database::{
        ConnectionConfig, ConnectionProfile, ServerConfig, SqlDraft, SqliteConfig,
    };
    for keep_local in [true, false] {
        let mut initial = Workspace::default();
        initial.database.connections.push(ConnectionProfile {
            id: "db".into(),
            name: "example".into(),
            config: ConnectionConfig::Sqlite(SqliteConfig {
                path: "sample.db".into(),
            }),
            group: None,
            command: String::new(),
        });
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.sqlite3"));
        store.save(&initial).unwrap();
        let other = Store::at(store.path().to_owned());
        let mut disk = other.load().unwrap();
        disk.database.connections[0].config = ConnectionConfig::Oracle {
            server: ServerConfig {
                host: "localhost".into(),
                port: 1234,
                user: "example".into(),
                database: "example".into(),
                tls: false,
            },
            show_system_objects: false,
        };
        other.save(&disk).unwrap();
        let mut local = initial;
        local
            .database
            .save_query(
                "db",
                SqlDraft {
                    name: Some("local".into()),
                    database: "main".into(),
                    command: "SELECT 1".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        let recovery = store.prepare_recovery(local.clone()).unwrap();
        assert!(recovery.has_conflicts());
        let (_, merged) = recovery.commit(keep_local, &[]).unwrap();
        assert_eq!(
            merged.database,
            if keep_local {
                local.database
            } else {
                disk.database
            }
        );
    }
}

#[test]
fn recovery_separates_new_query_ids_and_keeps_real_conflicts() {
    use crate::database::{ConnectionConfig, ConnectionProfile, ServerConfig, SqlDraft};

    let query = |id, name: &str, sql: &str| SqlDraft {
        id,
        name: Some(name.into()),
        database: "main".into(),
        command: sql.into(),
        ..Default::default()
    };
    let mut initial = Workspace::default();
    initial.database.connections.push(ConnectionProfile {
        id: "db".into(),
        name: "example".into(),
        config: ConnectionConfig::postgres(ServerConfig {
            host: "localhost".into(),
            port: 5432,
            user: "example".into(),
            database: "main".into(),
            tls: false,
        }),
        group: None,
        command: String::new(),
    });
    initial
        .database
        .save_query("db", query(0, "original", "SELECT 0"))
        .unwrap();
    for keep_local in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.sqlite3"));
        store.save(&initial).unwrap();
        let other = Store::at(store.path().to_owned());
        let mut disk = other.load().unwrap();
        let mut local = initial.clone();
        for (workspace, side, sql) in [
            (&mut disk, "disk", "SELECT 1"),
            (&mut local, "local", "SELECT 2"),
        ] {
            for draft in [
                query(0, side, sql),
                query(1, &format!("{side}-new"), sql),
                query(2, "shared", sql),
                SqlDraft {
                    schema: Some(side.into()),
                    ..query(3, "scoped", sql)
                },
            ] {
                workspace.database.save_query("db", draft).unwrap();
            }
        }
        other.save(&disk).unwrap();
        assert!(store.save(&local).unwrap_err().is::<SaveConflict>());
        let mut retry = local.clone();
        retry
            .database
            .save_query("db", query(1, "renamed", "SELECT 3"))
            .unwrap();
        let pending = store.accumulate_recovery(&local, &retry).unwrap();
        assert_eq!(pending.database, retry.database);
        let recovery = store.prepare_recovery(pending).unwrap();
        assert!(recovery.has_conflicts());
        let (_, merged) = recovery.commit(keep_local, &[]).unwrap();
        let saved = other.load().unwrap();
        assert_eq!(saved.database, merged.database);
        let queries = &saved.database.queries["db"];
        let preferred = if keep_local { &retry } else { &disk };
        assert_eq!(queries.len(), 6);
        for index in [0, 2] {
            assert!(queries.contains(&preferred.database.queries["db"][index]));
        }
        for index in [1, 3] {
            assert!(queries.contains(&disk.database.queries["db"][index]));
            let local = &retry.database.queries["db"][index];
            assert!(queries.iter().any(|q| {
                q.id != local.id
                    && q.same_scope(local)
                    && q.name == local.name
                    && q.command == local.command
            }));
        }
    }
}

#[test]
fn recovery_resolves_colliding_query_names_without_losing_independent_edits() {
    use crate::database::{ConnectionConfig, ConnectionProfile, SqlDraft, SqliteConfig};
    let query = |id, name: &str| SqlDraft {
        id,
        database: "main".into(),
        name: Some(name.into()),
        command: format!("SELECT {id}"),
        ..Default::default()
    };
    for keep_local in [true, false] {
        let mut initial = Workspace::default();
        initial.database.connections.push(ConnectionProfile {
            id: "db".into(),
            name: "example".into(),
            config: ConnectionConfig::Sqlite(SqliteConfig {
                path: "sample.db".into(),
            }),
            group: None,
            command: String::new(),
        });
        for (id, name) in ["one", "two", "three", "four"].into_iter().enumerate() {
            initial.database.save_query("db", query(id, name)).unwrap();
        }
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::at(tmp.path().join("workspace.sqlite3"));
        store.save(&initial).unwrap();
        let other = Store::at(store.path().to_owned());
        let mut disk = other.load().unwrap();
        disk.database.save_query("db", query(1, "shared")).unwrap();
        disk.database.save_query("db", query(2, "disk")).unwrap();
        other.save(&disk).unwrap();
        let mut local = initial;
        local.database.save_query("db", query(0, "shared")).unwrap();
        local.database.save_query("db", query(3, "local")).unwrap();
        let recovery = store.prepare_recovery(local).unwrap();
        assert!(recovery.has_conflicts());
        let (_, merged) = recovery.commit(keep_local, &[]).unwrap();
        let names: Vec<_> = merged.database.queries["db"]
            .iter()
            .map(SqlDraft::display_name)
            .collect();
        assert_eq!(
            names,
            if keep_local {
                ["shared", "two", "disk", "local"]
            } else {
                ["one", "shared", "disk", "local"]
            }
        );
        assert_eq!(other.load().unwrap().database, merged.database);
    }
}

#[test]
fn recovery_resolves_query_changes_with_their_deleted_connection_and_group() {
    use crate::database::{
        ConnectionConfig, ConnectionGroup, ConnectionProfile, SavedPassword, SqlDraft, SqliteConfig,
    };
    let query = |id, command: &str| SqlDraft {
        id,
        database: "main".into(),
        name: Some(format!("q{id}")),
        command: command.into(),
        ..Default::default()
    };
    let mut initial = Workspace::default();
    initial.database.groups.push(ConnectionGroup {
        id: "group".into(),
        name: "example".into(),
        collapsed: false,
    });
    initial.database.connections.push(ConnectionProfile {
        id: "db".into(),
        name: "example".into(),
        config: ConnectionConfig::Sqlite(SqliteConfig {
            path: "sample.db".into(),
        }),
        command: String::new(),
        group: Some("group".into()),
    });
    initial
        .database
        .passwords
        .insert("db".into(), SavedPassword::new("synthetic".into()).unwrap());
    initial.database.queries.insert(
        "db".into(),
        vec![query(1, "SELECT 1"), query(2, "SELECT 2")],
    );
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::at(tmp.path().join("workspace.sqlite3"));
    store.save(&initial).unwrap();
    let other = Store::at(store.path().to_owned());
    let mut disk = other.load().unwrap();
    disk.database.queries.get_mut("db").unwrap()[1] = query(2, "SELECT 20");
    other.save(&disk).unwrap();
    let mut local = initial.clone();
    local.database.queries.get_mut("db").unwrap()[0] = query(1, "SELECT 10");
    let recovery = store.prepare_recovery(local).unwrap();
    assert!(!recovery.has_conflicts());
    let (_, merged) = recovery.commit(false, &[]).unwrap();
    assert_eq!(
        merged.database.queries["db"],
        [query(1, "SELECT 10"), query(2, "SELECT 20")]
    );

    for delete_group in [false, true] {
        let mut removed = initial.clone();
        removed.database = Default::default();
        if !delete_group {
            removed.database.groups.clone_from(&initial.database.groups);
        }
        let mut edited = initial.clone();
        let queries = edited.database.queries.get_mut("db").unwrap();
        if delete_group {
            queries.push(query(3, "SELECT 3"));
        } else {
            queries[0].command = "SELECT 4".into();
        }
        check_subtree_conflict(&initial, &edited, &removed);
    }
}

#[test]
fn recovery_resolves_request_changes_with_their_deleted_project() {
    use crate::api::{Container, ContainerKind, Request, RequestOutput, Response};
    let mut initial = Workspace::default();
    let project = Container::default();
    let service = Container {
        parent: Some(project.id.clone()),
        kind: ContainerKind::Service,
        ..Default::default()
    };
    let make_request = || Request {
        parent: Some(service.id.clone()),
        ..Request::default()
    };
    initial.api.containers = vec![project.clone(), service.clone()];
    initial.api.requests = vec![make_request(), make_request()];
    let mut removed = initial.clone();
    removed.api.remove_resource(&project.id).unwrap();
    for add in [true, false] {
        let mut edited = initial.clone();
        if add {
            edited.api.requests.push(make_request());
        } else {
            edited.api.requests[0].name = "changed".into();
        }
        let id = edited.api.requests.last().unwrap().id.clone();
        edited.api.request_outputs.insert(
            id,
            std::sync::Arc::new(RequestOutput {
                response: Some(Response {
                    status: 201,
                    ..Default::default()
                }),
                ..Default::default()
            }),
        );
        check_subtree_conflict(&initial, &edited, &removed);
    }
}

#[test]
fn recovery_resolves_moves_between_projects_deleted_on_opposite_sides() {
    use crate::api::{Container, Request};
    let mut initial = Workspace::default();
    let source = Container::default();
    let target = Container::default();
    let request = Request {
        parent: Some(source.id.clone()),
        ..Default::default()
    };
    initial.api.containers = vec![source.clone(), target.clone()];
    initial.api.requests.push(request.clone());
    let mut moved = initial.clone();
    moved
        .api
        .move_resource(&request.id, Some(target.id.clone()))
        .unwrap();
    moved.api.remove_resource(&source.id).unwrap();
    let mut removed = initial.clone();
    removed.api.remove_resource(&target.id).unwrap();
    check_subtree_conflict(&initial, &moved, &removed);
}

fn check_subtree_conflict(initial: &Workspace, edited: &Workspace, removed: &Workspace) {
    for (left, right) in [(edited, removed), (removed, edited)] {
        for keep_local in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("workspace.sqlite3");
            let store = Store::at(path.clone());
            store.save(initial).unwrap();
            let other = Store::at(path.clone());
            other.load().unwrap();
            let mut local = left.clone();
            local.dark = !initial.dark;
            let mut disk = right.clone();
            disk.database_sidebar_width += 10;
            other.save(&disk).unwrap();
            assert!(store.save(&local).unwrap_err().is::<SaveConflict>());
            let recovery = store.prepare_recovery(local).unwrap();
            assert!(recovery.has_conflicts());
            let (_, merged) = recovery.commit(keep_local, &[]).unwrap();
            let expected = if keep_local { left } else { right };
            assert_eq!(merged.database, expected.database);
            assert_eq!(merged.api, expected.api);
            assert_eq!(merged.dark, !initial.dark);
            assert_eq!(merged.database_sidebar_width, disk.database_sidebar_width);
            assert_eq!(Store::at(path).load().unwrap(), merged);
        }
    }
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
