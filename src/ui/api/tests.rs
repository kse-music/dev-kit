use crate::ui::Tool;
use crate::ui::test_support::Harness;
use devkit::api::exchange::CollectionFormat;
use gpui_kit::{
    AppContext, TestAppContext, base::test_support::texts, point, px, size, test::TestWindowExt,
};
#[allow(dead_code)]
#[path = "../../../tests/support/api_server.rs"]
mod api_server;

fn history_page(store: &devkit::workspace::Store) -> devkit::workspace::HistoryPage {
    store
        .history_reader()
        .unwrap()
        .page("", 0, &Default::default())
        .unwrap()
}

#[gpui_kit::test]
fn save_as_conflict_cannot_recover_a_copy_without_its_output(cx: &mut TestAppContext) {
    use devkit::{
        api::{Container, Request, RequestOutput},
        workspace::{Store, Workspace},
    };
    let mut initial = Workspace::default();
    let project = Container::default();
    let request = Request {
        parent: Some(project.id.clone()),
        ..Default::default()
    };
    let id = request.id.clone();
    initial.api.request_outputs.insert(
        id.clone(),
        RequestOutput {
            error: Some("synthetic response".into()),
            ..Default::default()
        }
        .into(),
    );
    initial.api.containers.push(project);
    initial.api.requests.push(request);
    let h = Harness::with_workspace(cx, initial);
    let other = Store::at(h.directory.path().join("workspace.sqlite3"));
    let mut external = other.load().unwrap();
    external.dark = !external.dark;
    other.save(&external).unwrap();
    h.update(cx, |view, window, cx| {
        assert!(view.api.needs_saved_output(&id));
        let parent = view.api.saved.requests[0].parent.clone();
        view.api_save_request_as(&id, "copy".into(), parent, window, cx)
            .unwrap();
    });
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(view.api.error);
        let draft = &view.saves.recovery.as_ref().unwrap().api;
        assert_eq!(draft.requests, external.api.requests);
        assert!(draft.deferred_outputs.contains(&id));
        assert_eq!(draft.open_tabs, external.api.open_tabs);
    });
}

#[gpui_kit::test]
fn request_save_preserves_a_concurrent_tree_move(cx: &mut TestAppContext) {
    use devkit::{
        api::{Container, Request},
        workspace::{Store, Workspace},
    };
    let mut initial = Workspace::default();
    let source = Container::default();
    let destination = Container::default();
    let request = Request {
        parent: Some(source.id.clone()),
        ..Default::default()
    };
    let id = request.id.clone();
    let target = destination.id.clone();
    initial.api.containers = vec![source, destination];
    initial.api.requests.push(request);
    initial.api.open_tabs.push(id.clone());
    initial.api.active_request = Some(id.clone());
    let h = Harness::with_workspace(cx, initial);
    h.click(cx, ("module", 2usize));
    h.update(cx, |view, window, cx| {
        let name = view.api.editor.as_ref().unwrap().name.clone();
        name.update(cx, |s, cx| s.replace_all("at click", window, cx));
        view.api_actions()
            .changed(super::Change::Request(id.clone(), false), window, cx);
        view.api_save_request(window, cx);
        assert!(view.saves.saving_request());
        view.api.move_tree_resource(&id, target.clone()).unwrap();
        view.persist(cx);
    });
    h.settle(cx);
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(saved.api.requests[0].name, "at click");
    assert_eq!(saved.api.requests[0].parent.as_ref(), Some(&target));
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests, saved.api.requests);
        assert!(!view.api.request_changed());
    });
}

#[gpui_kit::test]
fn saved_api_outputs_load_on_open_and_save_captures_the_click_state(cx: &mut TestAppContext) {
    use devkit::{
        api::{Container, Request, RequestOutput, Response, assertions::Assertion},
        workspace::{Store, Workspace},
    };
    use std::sync::Arc;

    let mut workspace = Workspace::default();
    let project = Container::default();
    let first = Request {
        name: "first".into(),
        parent: Some(project.id.clone()),
        assertions: vec![Assertion {
            expected: "200".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let second = Request {
        name: "second".into(),
        id: devkit::api::id(),
        ..first.clone()
    };
    let response = |body: &'static [u8], status| Response {
        body: body.into(),
        status,
        ..Default::default()
    };
    for (request, body) in [
        (&first, b"original".as_slice()),
        (&second, b"unopened".as_slice()),
    ] {
        workspace.api.request_outputs.insert(
            request.id.clone(),
            Arc::new(RequestOutput {
                response: Some(response(body, 200)),
                ..Default::default()
            }),
        );
    }
    workspace.api.active_request = Some(first.id.clone());
    workspace.api.open_tabs = vec![first.id.clone()];
    workspace.api.requests = vec![first.clone(), second.clone()];
    workspace.api.containers.push(project);
    let h = Harness::with_workspace(cx, workspace);
    h.update(cx, |view, _, _| {
        assert!(view.api.outputs.responses.is_empty());
        assert_eq!(view.api.saved.deferred_outputs.len(), 2);
    });
    h.click(cx, ("module", 2usize));
    h.update(cx, |view, window, cx| {
        assert_eq!(
            view.api.outputs.responses[&first.id].body.as_ref(),
            b"original"
        );
        assert!(!view.api.outputs.responses.contains_key(&second.id));
        let editor = view.api.editor.as_ref().unwrap();
        let name = editor.name.clone();
        let expected = editor.assertions[0].expected.clone();
        let change = super::Change::Request(first.id.clone(), false);
        name.update(cx, |s, cx| s.replace_all("at click", window, cx));
        view.api_actions().changed(change.clone(), window, cx);
        assert!(view.api.outputs.assertion_checks.is_empty());
        expected.update(cx, |s, cx| s.replace_all("201", window, cx));
        view.api_actions().changed(change.clone(), window, cx);
        assert!(view.api.outputs.assertion_checks.contains_key(&first.id));
        expected.update(cx, |s, cx| s.replace_all("200", window, cx));
        view.api_actions().changed(change.clone(), window, cx);
        view.api_save_request(window, cx);
        assert!(view.saves.saving_request());
        name.update(cx, |s, cx| s.replace_all("later edit", window, cx));
        view.api_actions().changed(change, window, cx);
        view.api
            .outputs
            .responses
            .insert(first.id.clone(), response(b"later response", 404));
    });
    h.settle(cx);
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap()
        .api;
    assert_eq!(saved.requests[0].name, "at click");
    let output = &saved.request_outputs[&first.id];
    assert_eq!(output.response.as_ref().unwrap().body.as_ref(), b"original");
    assert!(output.verdicts[0].passed);
    assert_eq!(
        saved.request_outputs[&second.id]
            .response
            .as_ref()
            .unwrap()
            .body
            .as_ref(),
        b"unopened"
    );
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.request().unwrap().name, "later edit");
        assert!(view.api.request_changed());
        assert!(!view.api.outputs.responses.contains_key(&second.id));
    });

    let lock = rusqlite::Connection::open(h.directory.path().join("workspace.sqlite3")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    h.click(cx, "api-save-request");
    h.update(cx, |view, _, _| {
        assert!(view.api.error);
        assert_eq!(view.api.request().unwrap().name, "later edit");
        assert!(view.api.request_changed());
    });
    lock.execute_batch("ROLLBACK").unwrap();
    h.click(cx, "api-save-request");
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(saved.api.requests[0].name, "later edit");
    assert_eq!(
        saved.api.request_outputs[&first.id]
            .response
            .as_ref()
            .unwrap()
            .body
            .as_ref(),
        b"later response"
    );
}

#[gpui_kit::test]
fn batch_large_responses_keep_history_detail_and_full_downloads(cx: &mut TestAppContext) {
    use super::{BatchEnd, ResourceAction};
    use devkit::{
        api::{Container, Request},
        workspace::Workspace,
    };
    let (count, bytes) = if std::env::var_os("DEVKIT_TEST_LARGE_API_BATCH").is_some() {
        (24, 16 * 1024 * 1024)
    } else {
        (4, 2 * 1024 * 1024)
    };
    let server = api_server::Server::new();
    let project = Container::default();
    let mut workspace = Workspace::default();
    workspace.api.requests = (0..count)
        .map(|index| Request {
            name: format!("Synthetic {index:02}"),
            parent: Some(project.id.clone()),
            url: server.url(&format!("/batch-binary/{bytes}/{}", 128 + index)),
            ..Request::default()
        })
        .collect();
    let first = workspace.api.requests[0].id.clone();
    workspace.api.active_request = Some(first.clone());
    workspace.api.open_tabs.push(first);
    workspace.api.containers.push(project.clone());
    let h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", 2usize));
    h.update(cx, |view, window, cx| {
        view.api_actions()
            .resource_action(ResourceAction::Run, project.id, window, cx);
    });
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        assert!(matches!(view.api.execution.batch_end, BatchEnd::Completed));
        assert_eq!(view.api.execution.steps.len(), count);
        assert!(view.api.execution.steps.iter().all(|step| step.passed()));
        assert_eq!(history_page(&view.store).entries.len(), count);
        println!(
            "Full response file reads avoided during history writes: {}",
            view.api.outputs.batch_body_buffer.history_reads_avoided()
        );
        if count == 4 {
            assert_eq!(view.api.outputs.batch_responses.len(), count);
            assert_eq!(view.api.outputs.responses.len(), 1);
            assert!(
                view.api.execution.steps.iter().all(|step| step
                    .response
                    .as_ref()
                    .unwrap()
                    .body
                    .is_empty())
            );
        }
    });
    println!("Batch and history writes complete ({count} responses, {bytes} bytes each)");

    let download = |cx: &mut TestAppContext, name, byte| {
        h.click(cx, "api-response-download");
        h.click(cx, "api-action-confirm");
        let file = h.directory.path().join(name);
        h.save_to(cx, &file);
        let payload = std::fs::read(file).unwrap();
        assert_eq!(payload.len(), bytes);
        assert!(payload.iter().all(|&value| value == byte));
    };
    h.click(cx, ("api-step-open", 1usize));
    h.click(cx, "api-response-view-raw");
    download(cx, "batch-live.bin", 129);

    page(&h, cx, 1);
    h.click(cx, ("api-history-open", 0usize));
    h.update(cx, |view, window, cx| {
        assert!(window.find("api-history-request-name").visible());
        let detail = view.api.history.detail.as_ref().unwrap();
        assert!(
            detail
                .address
                .read(cx)
                .value()
                .ends_with(&format!("/{}", 127 + count))
        );
        let body = &detail.entry.output.response.as_ref().unwrap().body;
        assert_eq!(body.len(), bytes);
        assert!(body.iter().all(|&value| value == 127 + count as u8));
    });
    download(cx, "batch-history.bin", 127 + count as u8);

    if count == 4 {
        h.update(cx, |view, window, cx| {
            view.api_write_history(super::HistoryMutation::Clear, window, cx);
        });
        h.settle(cx);
        h.update(cx, |view, _, _| {
            assert!(history_page(&view.store).entries.is_empty())
        });
        page(&h, cx, 0);
        h.click(cx, "api-response-view-results");
        h.click(cx, ("api-step-open", 0usize));
        h.click(cx, "api-response-view-raw");
        download(cx, "batch-live-after-history-clear.bin", 128);
    }
}

fn history_entries(store: &devkit::workspace::Store) -> Vec<devkit::api::History> {
    let reader = store.history_reader().unwrap();
    history_page(store)
        .entries
        .iter()
        .map(|row| reader.entry(&row.id).unwrap())
        .collect()
}

#[gpui_kit::test]
fn batch_plan_sends_only_checked_requests_in_displayed_order_and_stops_on_failure(
    cx: &mut TestAppContext,
) {
    use super::{BatchEnd, ResourceAction};
    use devkit::{
        api::{Container, Request},
        workspace::Workspace,
    };
    let server = api_server::Server::new();
    let project = Container::default();
    let mut workspace = Workspace::default();
    for (name, url) in [
        ("A omitted", "/echo/omit"),
        ("B failure", "/fail"),
        ("C success", "/echo/first"),
        ("D skipped", "/echo/skipped"),
    ] {
        workspace.api.requests.push(Request {
            name: name.into(),
            parent: Some(project.id.clone()),
            url: server.url(url),
            ..Request::default()
        });
    }
    workspace.api.containers.push(project.clone());
    let h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", 2usize));
    h.update(cx, |view, window, cx| {
        view.api_actions()
            .resource_action(ResourceAction::Run, project.id, window, cx);
    });
    h.settle(cx);
    h.click(cx, ("api-batch-choice", 0usize));
    h.click(cx, ("api-batch-up", 2usize));
    h.click(cx, "api-batch-stop-choice");
    h.click(cx, "api-action-confirm");
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].starts_with(b"GET /echo/first "));
    assert!(requests[1].starts_with(b"GET /fail "));
    h.update(cx, |view, _, _| {
        assert!(matches!(view.api.execution.batch_end, BatchEnd::Stopped));
        assert_eq!(
            view.api.execution.batch_names,
            ["C success", "B failure", "D skipped"]
        );
        assert_eq!(view.api.execution.steps.len(), 2);
        assert!(view.api.execution.steps[0].passed());
        assert!(!view.api.execution.steps[1].passed());
        assert_eq!(history_entries(&view.store).len(), 2);
    });
}

#[gpui_kit::test]
fn history_write_remains_queued_during_a_lock_and_retries_in_order(cx: &mut TestAppContext) {
    use super::{BatchBody, BatchBodyBuffer, HistoryMutation};
    use devkit::api::{History, Request, RequestOutput, Response};
    use std::sync::Arc;
    let h = Harness::new(cx, Tool::Base64, "");
    let db = rusqlite::Connection::open(h.directory.path().join("workspace.sqlite3")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let entry = |id: &str| History {
        id: id.into(),
        timestamp: "2026-12-03T00:00:00Z".into(),
        request: Request::default(),
        status: None,
        duration_ms: 0,
        outcome: "passed".into(),
        output: Default::default(),
    };
    let payload = [0, 255, 128, 42];
    let mut response = Response {
        status: 200,
        body: payload.as_slice().into(),
        ..Response::default()
    };
    let spooled = BatchBody::spool(&mut response, &BatchBodyBuffer::default())
        .unwrap()
        .unwrap();
    let last = History {
        output: Arc::new(RequestOutput {
            response: Some(response),
            ..RequestOutput::default()
        }),
        ..entry("last")
    };
    h.update(cx, |view, window, cx| {
        view.api_write_history(HistoryMutation::Append(entry("first"), None), window, cx);
        view.api_write_history(HistoryMutation::Clear, window, cx);
        view.api_write_history(HistoryMutation::Append(last, Some(spooled)), window, cx);
        assert!(view.api.history.writes.active);
        view.request_close(window, cx);
        assert!(view.saves.write.is_none());
    });
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(view.api.history.writes.error.is_some());
        assert!(history_entries(&view.store).is_empty());
    });
    db.execute_batch("ROLLBACK").unwrap();
    h.update(cx, |view, window, cx| view.retry_history_write(window, cx));
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(!view.api.history.writes.pending());
        let entries = history_entries(&view.store);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "last");
        assert_eq!(
            entries[0].output.response.as_ref().unwrap().body.as_ref(),
            payload
        );
    });
}

fn open_menu(h: &Harness, cx: &mut TestAppContext, trigger: impl Into<gpui_kit::ElementId>) {
    if h.update(cx, |view, _, _| view.api_modal_open()) {
        h.click(cx, "api-modal-close");
    }
    let trigger = trigger.into();
    if trigger == "api-request-more".into() || trigger == "api-send-more".into() {
        cx.update_window(h.window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.within(trigger).click("popup", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(h.window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
    } else {
        h.click(cx, trigger);
    }
}
fn choose_menu(
    h: &Harness,
    cx: &mut TestAppContext,
    trigger: impl Into<gpui_kit::ElementId>,
    label: &str,
) {
    open_menu(h, cx, trigger);
    click_menu_item(h, cx, label);
}

fn click_menu_item(h: &Harness, cx: &mut TestAppContext, label: &str) {
    cx.update_window(h.window.into(), |_, window, cx| {
        let target = window.within("popup-menu").find_by_label(label);
        assert!(target.visible());
        let id = target.path().last().unwrap().clone();
        window.within("popup-menu").click(id, cx);
    })
    .unwrap();
    h.settle(cx);
}

fn request_environment_deletion(h: &Harness, cx: &mut TestAppContext, id: &str) {
    open_menu(h, cx, "api-environment-switch");
    h.click(cx, format!("api-environment-delete-{id}"));
}

fn select_import_format(h: &Harness, cx: &mut TestAppContext, format: CollectionFormat) {
    h.click(cx, "api-import-type");
    click_menu_item(h, cx, format.label());
}

fn assert_format_menu_aligned(window: &gpui_kit::Window, id: &'static str) {
    let trigger = window.find(id).bounds();
    let popup = window.find("popup-menu").bounds();
    assert_eq!(trigger.size.width, popup.size.width);
    assert_eq!(trigger.left(), popup.left());
}

fn page(h: &Harness, cx: &mut TestAppContext, index: usize) {
    use devkit::workspace::Module;

    if h.update(cx, |view, _, _| view.workspace.module == Module::Settings) {
        h.click(cx, ("module", Module::Http as usize));
    }
    if h.update(cx, |view, _, _| view.api_modal_open()) {
        h.click(cx, "api-modal-close");
    }
    if index < 2 {
        h.click(cx, ("api-page", index));
    } else if index == 2 {
        let empty = h.update(cx, |view, _, _| view.api.saved.environments.is_empty());
        h.click(
            cx,
            if empty {
                "api-environment-add"
            } else {
                "api-environment-manage"
            },
        );
    } else {
        h.click(cx, ("api-page", 0usize));
        choose_menu(
            h,
            cx,
            "api-repository-more",
            ["导入集合", "导出集合"][index - 3],
        );
    }
}
fn name_resource(h: &Harness, cx: &mut TestAppContext, name: &str) {
    h.update(cx, |view, window, cx| {
        view.api
            .resource
            .as_ref()
            .unwrap()
            .name
            .as_ref()
            .unwrap()
            .update(cx, |s, cx| s.set_value(name, window, cx));
    });
}
fn new_request(h: &Harness, cx: &mut TestAppContext) {
    if h.update(cx, |view, _, _| view.api.saved.containers.is_empty()) {
        h.click(cx, "api-empty-new-project");
        h.update(cx, |view, _, cx| {
            assert!(
                view.api
                    .resource
                    .as_ref()
                    .unwrap()
                    .name
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .value()
                    .is_empty()
            )
        });
        name_resource(h, cx, "测试项目");
        h.click(cx, "api-resource-save");
    }
    let parent = h.update(cx, |view, _, _| view.api.request_parent().unwrap());
    choose_menu(
        h,
        cx,
        gpui_kit::SharedString::from(format!("api-resource-more-{parent}")),
        "新建请求",
    );
}

#[gpui_kit::test]
fn new_requests_have_the_same_menu_and_only_changed_requests_prompt_on_leave(
    cx: &mut TestAppContext,
) {
    use devkit::workspace::Module;

    let h = Harness::with_workspace(cx, Default::default());
    h.click(cx, ("module", Module::Http as usize));
    new_request(&h, cx);
    let first = h.update(cx, |view, window, cx| {
        let id = view.api.request().unwrap().id.clone();
        let saved = view.store.load().unwrap().api;
        assert_eq!(saved.requests.len(), 1);
        assert_eq!(saved.requests[0].id, id);
        assert_eq!(saved.active_request.as_deref(), Some(id.as_str()));
        assert!(view.guard_api_close(window, cx));
        id
    });
    h.click(cx, ("module", Module::Tools as usize));
    h.update(cx, |view, _, _| {
        assert_eq!(view.workspace.module, Module::Tools)
    });
    h.click(cx, ("module", Module::Http as usize));

    new_request(&h, cx);
    let second = h.update(cx, |view, _, _| {
        let id = view.api.request().unwrap().id.clone();
        assert_ne!(id, first);
        assert_eq!(view.store.load().unwrap().api.requests.len(), 2);
        id
    });
    for id in [&first, &second] {
        h.click(cx, format!("api-resource-more-{id}"));
        cx.update_window(h.window.into(), |_, window, cx| {
            let popup = window.within("popup-menu");
            let items = popup.find_all_by_role(gpui_kit::Role::MenuItem);
            assert!(items.iter().all(|item| item.visible()));
            let labels: Vec<_> = items.iter().map(|item| item.label().unwrap()).collect();
            assert_eq!(labels, ["复制", "移动", "重命名", "删除"]);
            window.press("escape", cx);
        })
        .unwrap();
        h.settle(cx);
    }
    h.update(cx, |view, window, cx| {
        view.api_actions().add_row("query", window, cx)
    });
    h.settle(cx);
    h.click(cx, format!("api-resource-{first}"));
    cx.update_window(h.window.into(), |_, window, _| {
        assert_eq!(window.find("api-action-confirm").label(), Some("放弃更改"));
        assert_eq!(window.find("api-close-save").label(), Some("保存并继续"));
    })
    .unwrap();
    h.click(cx, "api-action-confirm");
    h.click(cx, format!("api-resource-{second}"));
    h.update(cx, |view, _, _| {
        assert!(view.api.request().unwrap().query.is_empty());
        assert_eq!(view.store.load().unwrap().api.requests.len(), 2);
        assert!(!view.api_modal_open());
    });
}

#[gpui_kit::test]
fn repository_row_menus_align_with_the_repository_menu(cx: &mut TestAppContext) {
    use devkit::api::{Container, ContainerKind, Request};
    use devkit::workspace::{Module, Workspace};

    let mut workspace = Workspace::default();
    workspace.api.containers = vec![
        Container {
            id: "project".into(),
            name: "Project".into(),
            ..Container::default()
        },
        Container {
            id: "service".into(),
            name: "Longer service name".into(),
            kind: ContainerKind::Service,
            parent: Some("project".into()),
            ..Container::default()
        },
    ];
    workspace.api.requests = [
        ("short", "GET", "LLM".into()),
        (
            "long",
            "DELETE",
            "A request name wider than the sidebar ".repeat(3),
        ),
    ]
    .into_iter()
    .map(|(id, method, name)| Request {
        id: id.into(),
        name,
        method: method.into(),
        parent: Some("service".into()),
        ..Request::default()
    })
    .collect();
    let h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", Module::Http as usize));
    h.update(cx, |_, window, _| {
        let right = window.find("api-repository-more").bounds().right();
        for id in ["project", "service", "short", "long"] {
            let menu = window.find(format!("api-resource-more-{id}"));
            assert!(menu.visible());
            assert_eq!(menu.bounds().right(), right, "menu alignment for {id}");
        }
    });
}

#[gpui_kit::test]
fn new_request_reveals_its_saved_row_in_the_repository(cx: &mut TestAppContext) {
    use devkit::api::{Container, ContainerKind, Request};
    use devkit::workspace::{Module, Workspace};

    let mut workspace = Workspace::default();
    workspace.api.containers = vec![
        Container {
            id: "project".into(),
            name: "测试项目".into(),
            ..Container::default()
        },
        Container {
            id: "service".into(),
            name: "测试服务".into(),
            kind: ContainerKind::Service,
            parent: Some("project".into()),
            ..Container::default()
        },
    ];
    workspace.api.requests = (0..24)
        .map(|index| Request {
            id: format!("saved-{index}"),
            name: format!("Example {index:02}"),
            parent: Some("service".into()),
            ..Request::default()
        })
        .collect();
    let h = Harness::with_workspace(cx, workspace);
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", Module::Http as usize));
    h.click(cx, "api-resource-service");
    h.update(cx, |view, window, cx| {
        assert!(view.api.browser.collapsed.iter().any(|id| id == "service"));
        view.api.browser.search.update(cx, |input, cx| {
            input.set_value("无匹配结果", window, cx);
        });
    });
    h.settle(cx);
    choose_menu(&h, cx, "api-resource-more-service", "新建请求");
    let id = h.update(cx, |view, _, cx| {
        assert!(view.api.browser.search.read(cx).value().is_empty());
        let request = view.api.request().unwrap();
        assert_eq!(request.parent.as_deref(), Some("service"));
        assert_eq!(view.store.load().unwrap().api.requests.len(), 25);
        request.id.clone()
    });
    cx.update_window(h.window.into(), |_, window, _| {
        let viewport = window.find("api-resource-tree").bounds();
        let row = window.find(format!("api-resource-{id}")).bounds();
        assert!(row.top() >= viewport.top() && row.bottom() <= viewport.bottom());
    })
    .unwrap();
}

#[gpui_kit::test]
fn repository_collapse_all_folds_projects_and_services_while_filtering(cx: &mut TestAppContext) {
    use devkit::api::{Container, ContainerKind, Request};
    use devkit::workspace::{Module, Workspace};

    let mut workspace = Workspace::default();
    workspace.api.containers = vec![
        Container {
            id: "project".into(),
            name: "Project".into(),
            ..Container::default()
        },
        Container {
            id: "service".into(),
            name: "Service".into(),
            kind: ContainerKind::Service,
            parent: Some("project".into()),
            ..Container::default()
        },
        Container {
            id: "other".into(),
            name: "Other project".into(),
            ..Container::default()
        },
    ];
    workspace.api.requests = ["service", "other"]
        .into_iter()
        .map(|parent| Request {
            id: format!("request-{parent}"),
            name: "Search example".into(),
            parent: Some(parent.into()),
            ..Request::default()
        })
        .collect();
    let h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", Module::Http as usize));
    h.click(cx, "api-resource-request-service");
    h.update(cx, |view, window, cx| {
        let editor = view.api.editor.as_ref().unwrap();
        editor.name.update(cx, |input, cx| {
            input.replace_all("Unsaved request", window, cx);
        });
        view.api.browser.search.update(cx, |input, cx| {
            input.replace_all("Search", window, cx);
        });
    });
    h.settle(cx);
    h.update(cx, |_, window, _| {
        let collapse = window.find("api-collapse-all");
        assert_eq!(collapse.label(), Some("收起全部"));
        assert!(collapse.bounds().right() <= window.find("api-repository-more").bounds().left());
        assert!(window.find("api-resource-request-service").visible());
        assert!(window.find("api-resource-request-other").visible());
    });

    h.click(cx, "api-collapse-all");
    h.update(cx, |view, window, cx| {
        assert!(window.find("api-resource-project").visible());
        assert!(window.find("api-resource-other").visible());
        assert!(window.try_find("api-resource-service").is_none());
        assert!(window.try_find("api-resource-request-other").is_none());
        assert_eq!(view.api.browser.search.read(cx).value(), "Search");
        let draft = view.api.request().unwrap();
        assert_eq!(draft.id, "request-service");
        assert_eq!(draft.name, "Unsaved request");
        assert!(view.api.request_changed());
        assert!(window.find("api-send").visible());
    });
    h.click(cx, "api-resource-project");
    h.update(cx, |_, window, _| {
        assert!(window.find("api-resource-service").visible());
        assert!(window.try_find("api-resource-request-service").is_none());
    });
    h.click(cx, "api-resource-service");
    h.update(cx, |view, window, cx| {
        assert!(window.find("api-resource-request-service").visible());
        view.api.browser.search.update(cx, |input, cx| {
            input.replace_all("", window, cx);
        });
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        assert!(window.try_find("api-resource-service").is_none());
        assert!(window.try_find("api-resource-request-other").is_none());
        view.api.browser.search.update(cx, |input, cx| {
            input.replace_all("example", window, cx);
        });
    });
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.find("api-resource-request-service").visible());
        assert!(window.find("api-resource-request-other").visible());
    });
}

#[gpui_kit::test]
fn failed_request_creation_keeps_the_active_request_and_repository(cx: &mut TestAppContext) {
    use devkit::workspace::{Module, Store};
    let h = Harness::with_workspace(cx, Default::default());
    h.click(cx, ("module", Module::Http as usize));
    new_request(&h, cx);
    let blocked = h.directory.path().join("blocked");
    std::fs::write(&blocked, b"file blocks directory").unwrap();
    let id = h.update(cx, |view, _, _| {
        view.store = Store::at(blocked.join("workspace.sqlite3"));
        view.api.request().unwrap().id.clone()
    });
    new_request(&h, cx);
    h.update(cx, |view, _, _| {
        assert!(view.api.error);
        assert!(view.api.message.contains("新建请求失败"));
        assert_eq!(view.api.request().unwrap().id, id);
        assert_eq!(view.api.saved.requests.len(), 1);
        view.store = Store::at(h.directory.path().join("workspace.sqlite3"));
        assert_eq!(view.store.load().unwrap().api.requests.len(), 1);
    });
    new_request(&h, cx);
    h.update(cx, |view, _, _| {
        assert!(!view.api.error);
        assert_eq!(view.store.load().unwrap().api.requests.len(), 2);
    });
}

#[gpui_kit::test]
fn api_compact_repository_menus_enforce_project_and_folder_hierarchy(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 2usize));
    h.update(cx, |view, window, cx| {
        view.api_new_request(None, window, cx);
        assert!(view.api.saved.requests.is_empty());
        assert!(view.api.resource.as_ref().unwrap().parents == vec![None]);
    });
    name_resource(&h, cx, "测试项目");
    h.click(cx, "api-resource-save");
    let project = h.update(cx, |view, _, _| view.api.project_parent().unwrap());
    choose_menu(
        &h,
        cx,
        gpui_kit::SharedString::from(format!("api-resource-more-{project}")),
        "新建服务",
    );
    h.update(cx, |view, _, _| {
        assert_eq!(
            view.api.resource.as_ref().unwrap().parents,
            vec![Some(project.clone())]
        );
    });
    h.click(cx, "api-resource-save");
    let service = h.update(cx, |view, _, _| view.api.request_parent().unwrap());
    h.click(
        cx,
        gpui_kit::SharedString::from(format!("api-resource-more-{service}")),
    );
    cx.update_window(h.window.into(), |_, window, cx| {
        assert!(
            window
                .within("popup-menu")
                .try_find_by_label("新建服务")
                .is_none()
        );
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
    new_request(&h, cx);
    h.update(cx, |view, _, _| {
        view.api.saved.validate().unwrap();
        assert_eq!(
            view.api.request().unwrap().parent.as_deref(),
            Some(service.as_str())
        );
    });
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-new-request").is_none());
        assert_ne!(window.find("api-save-request").disabled(), Some(true));
        assert!(window.try_find("api-request-tabs").is_none());
        let workspace = window.find(("module-workspace", 2usize)).bounds();
        for id in [
            "api-send",
            "api-save-request",
            "api-response-copy",
            "api-response-download",
            "api-response-to-body",
            "api-response-more",
            "api-repository-more",
        ] {
            let control = window.find(id);
            assert!(control.visible(), "{id}");
            if id != "api-repository-more" {
                assert!(control.bounds().right() <= workspace.right());
                assert!(control.bounds().bottom() <= workspace.bottom());
            }
        }
    })
    .unwrap();
    for index in 0..5 {
        page(&h, cx, index);
    }
}

#[gpui_kit::test]
fn history_switches_only_the_sidebar_and_search_keeps_the_current_request(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    let active = h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().url.update(cx, |s, cx| {
            s.replace_all("http://example.test/current", window, cx)
        });
        let entries = [
            ("http://example.test/items?x=1", Some(200)),
            ("http://example.test/missing", Some(404)),
            ("https://other.test/timeout", None),
        ]
        .into_iter()
        .enumerate()
        .rev()
        .map(|(i, (url, status))| devkit::api::History {
            id: format!("history-{i}"),
            timestamp: "2026-11-15T16:30:00+08:00".into(),
            request: devkit::api::Request {
                name: format!("执行 {i}"),
                url: url.into(),
                ..Default::default()
            },
            status,
            duration_ms: 1200,
            outcome: "完成".into(),
            output: devkit::api::RequestOutput {
                response: status.map(|status| devkit::api::Response {
                    status,
                    ..Default::default()
                }),
                ..Default::default()
            }
            .into(),
        })
        .collect::<Vec<_>>();
        view.store.prepare_history_write().unwrap()(devkit::workspace::HistoryChange::Append(
            &entries,
        ))
        .unwrap();
        view.api.saved.active_request.clone().unwrap()
    });
    h.settle(cx);
    page(&h, cx, 1);
    h.update(cx, |view, _, cx| {
        assert!(view.api.history.open);
        assert!(!view.api_modal_open());
        assert_eq!(
            view.api.saved.active_request.as_deref(),
            Some(active.as_str())
        );
        assert_eq!(
            view.api.editor.as_ref().unwrap().url.read(cx).value(),
            "http://example.test/current"
        );
    });
    cx.update_window(h.window.into(), |_, window, _| {
        let sidebar = window.find(("module-explorer", 2usize)).bounds();
        let history = window.find("api-history").bounds();
        assert!(history.right() <= sidebar.right());
        assert!(window.find("api-send").visible());
        assert!(window.try_find("api-resource-tree").is_none());
    })
    .unwrap();
    h.update(cx, |view, window, cx| {
        view.api
            .browser
            .search
            .update(cx, |s, cx| s.replace_all("no such execution", window, cx))
    });
    cx.run_until_parked();
    h.update(cx, |view, window, cx| {
        view.api
            .browser
            .search
            .update(cx, |s, cx| s.replace_all("missing", window, cx));
    });
    cx.run_until_parked();
    h.update(cx, |view, _, _| {
        assert!(view.api.history.list.loading());
        assert!(view.api.history.list.data.entries.is_empty());
    });
    cx.executor()
        .advance_clock(super::history::HISTORY_SEARCH_DELAY);
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find(("api-history-row", 0usize)).visible());
        assert!(window.try_find(("api-history-row", 1usize)).is_none());
    })
    .unwrap();
    h.click(cx, ("api-history-open", 0usize));
    h.update(cx, |view, window, _| {
        assert!(window.find("api-history-detail").visible());
        assert_eq!(view.api.saved.requests.len(), 1);
        assert!(!view.api.error);
    });
    choose_menu(&h, cx, ("api-history-more", 0usize), "打开原请求");
    h.update(cx, |view, _, _| {
        assert!(view.api.error);
        assert!(!view.api_modal_open());
        assert_eq!(view.api.request().unwrap().id, active);
        assert_eq!(view.api.saved.requests.len(), 1);
    });
    choose_menu(&h, cx, ("api-history-more", 0usize), "恢复为新请求");
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        assert!(view.api.history.open);
        assert_eq!(view.api.history.selected.as_deref(), Some("history-1"));
        assert_eq!(
            view.api.request().unwrap().url,
            "http://example.test/missing"
        );
        view.api.saved.validate().unwrap();
    });
    h.click(cx, ("api-history-open", 0usize));
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 2);
        let saved = view.store.load().unwrap().api;
        assert_eq!(saved.requests.len(), 2);
        let restored = view.api.request().unwrap();
        assert_eq!(
            saved.request_outputs[&restored.id]
                .response
                .as_ref()
                .unwrap()
                .status,
            404
        );
    });
    page(&h, cx, 0);
    h.update(cx, |view, _, _| assert!(!view.api.history.open));
}

#[gpui_kit::test]
fn history_pages_after_reopen_and_an_unreadable_detail_keeps_the_editor(cx: &mut TestAppContext) {
    use devkit::{
        api::{History, Request, RequestOutput},
        workspace::HistoryChange,
    };

    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    let request_id = h.update(cx, |view, _, _| {
        let entries = (0..51)
            .map(|n| History {
                id: format!("history-{n}"),
                timestamp: String::new(),
                request: Request {
                    name: format!("测试历史 {n}"),
                    url: format!("https://example.test/entry/{n}"),
                    ..Request::default()
                },
                status: None,
                duration_ms: 0,
                outcome: "失败".into(),
                output: RequestOutput {
                    error: Some("合成超时".into()),
                    ..Default::default()
                }
                .into(),
            })
            .collect::<Vec<_>>();
        view.store.prepare_history_write().unwrap()(HistoryChange::Append(&entries)).unwrap();
        rusqlite::Connection::open(view.store.path())
            .unwrap()
            .execute(
                "DELETE FROM api_history_snapshots WHERE history_id = 'history-0'",
                [],
            )
            .unwrap();
        view.api.saved.active_request.clone().unwrap()
    });

    let h = h.reopen(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.workspace.module, devkit::workspace::Module::Tools);
        assert!(!view.store.unavailable());
        assert!(view.api.history.list.data.entries.is_empty());
        assert!(view.api.history_entry().is_none());
    });
    h.click(cx, ("module", 2usize));
    page(&h, cx, 1);
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.history.list.data.entries.len(), 50);
        assert!(view.api.history.list.data.has_next);
        assert!(view.api.history_entry().is_none());
    });
    h.click(cx, "api-history-next");
    h.update(cx, |view, _, _| {
        let entries = &view.api.history.list.data.entries;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "history-0");
        assert!(!view.api.history.list.data.has_next);
    });
    h.update(cx, |view, window, cx| {
        view.api
            .browser
            .search
            .update(cx, |s, cx| s.replace_all("entry/0", window, cx));
    });
    cx.run_until_parked();
    cx.executor()
        .advance_clock(super::history::HISTORY_SEARCH_DELAY);
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.history.list.page, 0);
        assert_eq!(view.api.history.list.data.entries.len(), 1);
        assert_eq!(view.api.history.list.data.entries[0].id, "history-0");
    });
    h.update(cx, |view, window, cx| {
        view.api
            .browser
            .search
            .update(cx, |s, cx| s.clean(window, cx));
    });
    h.settle(cx);
    h.click(cx, "api-history-next");
    h.click(cx, ("api-history-open", 0usize));
    h.update(cx, |view, window, _| {
        assert!(view.api.history_entry().is_none());
        assert!(view.api.error);
        assert!(view.api.message.contains("执行历史缺少快照"));
        assert_eq!(
            view.api.saved.active_request.as_deref(),
            Some(request_id.as_str())
        );
        assert!(window.find("api-send").visible());
    });
    choose_menu(&h, cx, ("api-history-more", 0usize), "删除记录");
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.history.list.page, 0);
        assert_eq!(view.api.history.list.data.entries.len(), 50);
        assert!(!history_page(&view.store).has_next);
    });
}

#[gpui_kit::test]
fn resource_modals_preserve_the_editor_block_background_actions_and_confirm_deletion(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, Tool::Json, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    let request = h.update(cx, |view, _, _| {
        view.api.saved.active_request.clone().unwrap()
    });
    choose_menu(&h, cx, "api-repository-more", "新建项目");
    h.update(cx, |view, _, cx| {
        assert_eq!(
            view.api.saved.active_request.as_deref(),
            Some(request.as_str())
        );
        assert!(
            view.api
                .resource
                .as_ref()
                .unwrap()
                .name
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .is_empty()
        );
    });
    h.click(cx, "api-resource-save");
    h.update(cx, |view, _, _| {
        assert!(view.api_modal_open());
        assert_eq!(view.api.saved.containers.len(), 1);
    });
    h.click(cx, ("module", 0usize));
    h.update(cx, |view, _, _| {
        assert_eq!(view.workspace.module, devkit::workspace::Module::Http)
    });
    cx.update_window(h.window.into(), |_, window, cx| window.press("escape", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |view, _, _| assert!(!view.api_modal_open()));
    let row_menu = gpui_kit::SharedString::from(format!("api-resource-more-{request}"));
    choose_menu(&h, cx, row_menu.clone(), "复制");
    h.update(cx, |view, _, _| {
        assert!(view.api_modal_open());
        assert_eq!(view.api.saved.requests.len(), 1);
    });
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-resource-description").is_none());
    })
    .unwrap();
    h.click(cx, "api-resource-save");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 2);
        assert_eq!(
            view.api.saved.active_request.as_deref(),
            Some(request.as_str())
        );
    });
    let project = h.update(cx, |view, _, _| view.api.project_parent().unwrap());
    choose_menu(&h, cx, format!("api-resource-more-{project}"), "导出");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.export.as_ref().unwrap().projects, [project]);
    });
    cx.update_window(h.window.into(), |_, window, _| {
        let dialog = window.find("api-modal").bounds();
        let export = window.find("api-export-selected").bounds();
        assert!(export.left() >= dialog.left() && export.right() <= dialog.right());
        assert!(window.find("api-send").visible());
    })
    .unwrap();
    choose_menu(&h, cx, row_menu.clone(), "删除");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 2)
    });
    h.click(cx, "api-action-cancel");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 2)
    });
    choose_menu(&h, cx, row_menu, "删除");
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        assert!(!view.api_modal_open());
        assert_eq!(view.api.saved.requests.len(), 1);
        assert!(!view.api.saved.requests.iter().any(|r| r.id == request));
        view.api.saved.validate().unwrap();
    });
}

#[gpui_kit::test]
fn request_menu_moves_and_renames_independently(cx: &mut TestAppContext) {
    use devkit::{
        api::{Container, ContainerKind, Request},
        workspace::{Module, Workspace},
    };

    let mut request = Request {
        id: "request".into(),
        name: "Original".into(),
        parent: Some("source".into()),
        url: "https://example.test/saved".into(),
        ..Default::default()
    };
    let mut workspace = Workspace::default();
    workspace.api.containers = vec![
        Container {
            id: "source".into(),
            name: "Source".into(),
            ..Default::default()
        },
        Container {
            id: "destination".into(),
            name: "Destination".into(),
            ..Default::default()
        },
        Container {
            id: "service".into(),
            name: "Service".into(),
            kind: ContainerKind::Service,
            parent: Some("destination".into()),
            ..Default::default()
        },
    ];
    workspace.api.requests.push(request.clone());
    let h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", Module::Http as usize));
    h.click(cx, "api-resource-request");
    let draft_url = "https://example.test/draft";
    h.update(cx, |view, window, cx| {
        view.api.browser.collapsed = vec!["destination".into(), "service".into()];
        view.api
            .editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.replace_all("Draft name", window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all(draft_url, window, cx));
    });
    h.settle(cx);

    choose_menu(&h, cx, "api-resource-more-request", "移动");
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("api-resource-parent").visible());
        assert!(window.try_find("api-resource-name").is_none());
    })
    .unwrap();
    h.update(cx, |view, window, cx| {
        let form = view.api.resource.as_ref().unwrap();
        let service = form
            .parents
            .iter()
            .position(|parent| parent.as_deref() == Some("service"))
            .unwrap();
        form.parent.as_ref().unwrap().update(cx, |select, cx| {
            select.set_selected_index(
                Some(gpui_kit::component::IndexPath::new(service)),
                window,
                cx,
            );
        });
    });
    h.click(cx, "api-resource-save");
    request.parent = Some("service".into());
    h.update(cx, |view, _, _| {
        assert_eq!(view.store.load().unwrap().api.requests, [request.clone()]);
        let active = view.api.request().unwrap();
        assert_eq!(active.id, request.id);
        assert_eq!(active.parent, request.parent);
        assert_eq!(active.name, "Draft name");
        assert_eq!(active.url, draft_url);
    });

    choose_menu(&h, cx, "api-resource-more-request", "重命名");
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("api-resource-name").visible());
        assert!(window.try_find("api-resource-parent").is_none());
    })
    .unwrap();
    name_resource(&h, cx, "Renamed");
    h.click(cx, "api-resource-save");
    request.name = "Renamed".into();
    h.update(cx, |view, _, cx| {
        assert_eq!(view.store.load().unwrap().api.requests, [request.clone()]);
        let active = view.api.request().unwrap();
        assert_eq!(active.name, request.name);
        assert_eq!(active.url, draft_url);
        assert_eq!(
            view.api.editor.as_ref().unwrap().name.read(cx).value(),
            request.name
        );
        assert!(view.api.request_changed());
    });
}

#[gpui_kit::test]
fn repeated_saves_update_only_the_selected_request(cx: &mut TestAppContext) {
    use devkit::{
        api::{Body, BodyKind, Container, Request},
        workspace::{Module, Workspace},
    };

    let project = Container::default();
    let sibling = Request {
        parent: Some(project.id.clone()),
        name: "llm".into(),
        method: "POST".into(),
        url: "https://example.test/chat".into(),
        body: Body {
            kind: BodyKind::Json,
            text: "{}".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut selected = sibling.clone();
    selected.id = devkit::api::id();
    let mut workspace = Workspace::default();
    workspace.api.containers.push(project);
    workspace.api.requests = vec![sibling.clone(), selected.clone()];
    let mut h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", Module::Http as usize));
    h.click(cx, format!("api-resource-{}", selected.id));
    for (page, body) in [("1", r#"{"value":1}"#), ("2", r#"{"value":2}"#)] {
        let url = format!("{}?page={page}", sibling.url);
        h.click(cx, ("api-request-section", 0usize));
        h.update(cx, |view, window, cx| {
            let editor = view.api.editor.as_ref().unwrap();
            if page == "1" {
                editor
                    .url
                    .update(cx, |s, cx| s.replace_all(&url, window, cx));
            } else {
                editor.query[0]
                    .input
                    .update(cx, |s, cx| s.replace_all(page, window, cx));
            }
        });
        selected.set_url(&url);
        h.click(cx, ("api-request-section", 2usize));
        h.update(cx, |view, window, cx| {
            view.api.editor.as_ref().unwrap().body.update(cx, |s, cx| {
                s.replace_all(body, window, cx);
            });
        });
        selected.body.text = body.into();
        for _ in 0..2 {
            h.click(cx, "api-save-request");
            h.update(cx, |view, _, _| {
                let saved = view.store.load().unwrap().api;
                assert_eq!(saved.requests, [sibling.clone(), selected.clone()]);
                assert_eq!(view.api.saved.requests, saved.requests);
                assert_eq!(saved.active_request.as_ref(), Some(&selected.id));
                assert_eq!(saved.open_tabs, [selected.id.clone()]);
            });
        }
        h = h.reopen(cx);
        h.click(cx, ("module", Module::Http as usize));
        h.update(cx, |view, _, _| {
            assert_eq!(view.api.request(), Some(&selected))
        });
    }
}

#[gpui_kit::test]
fn reopening_and_saving_params_preserves_the_header_and_single_repository_row(
    cx: &mut TestAppContext,
) {
    use devkit::{
        api::{Container, Environment, Field, Request},
        workspace::{Module, Store, Workspace},
    };

    let server = api_server::Server::new();
    let project = Container::default();
    let request = Request {
        name: "llm".into(),
        method: "POST".into(),
        url: "http://${ai_server}/v1/chat/completions".into(),
        parent: Some(project.id.clone()),
        headers: vec![Field::new("Authorization", "")],
        query: vec![Field::new("page", "1")],
        ..Default::default()
    };
    let id = request.id.clone();
    let mut workspace = Workspace::default();
    workspace.api.environments.push(Environment {
        id: "local".into(),
        name: "Local".into(),
        variables: vec![Field::new("ai_server", &server.address)],
    });
    workspace.api.containers.push(project);
    workspace.api.requests.push(request);
    let mut h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", Module::Http as usize));
    h.click(cx, format!("api-resource-{id}"));
    h.click(cx, ("api-request-section", 1usize));
    let value = "bearer synthetic-reopen-test";
    h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().headers[0]
            .input
            .update(cx, |s, cx| s.replace_all(value, window, cx));
    });
    h.click(cx, "api-send");
    h.click(cx, "api-save-request");

    for page in ["2", "3"] {
        h = h.reopen(cx);
        h.click(cx, ("module", Module::Http as usize));
        if page == "3" {
            h.click(cx, format!("api-resource-{id}"));
        }
        h.click(cx, ("api-request-section", 1usize));
        h.update(cx, |view, window, cx| {
            let editor = view.api.editor.as_ref().unwrap();
            assert_eq!(editor.id, id);
            assert_eq!(editor.headers[0].input.read(cx).value(), value);
            assert_eq!(
                window
                    .within("api-resource-tree")
                    .find_all_by_role(gpui_kit::Role::Button)
                    .iter()
                    .filter(|button| button.label() == Some("llm的更多操作"))
                    .count(),
                1
            );
        });
        h.click(cx, ("api-request-section", 0usize));
        h.update(cx, |view, window, cx| {
            view.api.editor.as_ref().unwrap().query[0]
                .input
                .update(cx, |s, cx| s.replace_all(page, window, cx));
        });
        h.click(cx, "api-save-request");
        let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
            .load()
            .unwrap()
            .api;
        assert_eq!(saved.requests.len(), 1);
        assert_eq!(saved.active_request.as_ref(), Some(&id));
        assert_eq!(saved.requests[0].id, id);
        assert_eq!(saved.requests[0].query[0].value, page);
        assert_eq!(saved.requests[0].headers[0].value, value);
        assert_eq!(
            saved.request_outputs[&id].response.as_ref().unwrap().status,
            200
        );
    }
    page(&h, cx, 1);
    choose_menu(&h, cx, ("api-history-more", 0usize), "打开原请求");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 1);
        assert_eq!(view.api.request().unwrap().query[0].value, "3");
        assert_eq!(view.api.request().unwrap().headers[0].value, value);
    });
    choose_menu(&h, cx, ("api-history-more", 0usize), "恢复为新请求");
    h.update(cx, |view, _, _| {
        let restored = view.api.request().unwrap();
        assert_ne!(restored.id, id);
        assert_eq!(restored.query[0].value, "1");
        assert_eq!(restored.headers[0].value, value);
        assert_eq!(view.api.saved.requests.len(), 2);
    });
    choose_menu(&h, cx, ("api-history-more", 0usize), "打开原请求");
    h.update(cx, |view, _, cx| {
        assert_eq!(view.api.editor.as_ref().unwrap().id, id);
        assert_eq!(
            view.api.editor.as_ref().unwrap().headers[0]
                .input
                .read(cx)
                .value(),
            value
        );
        assert_eq!(view.api.saved.requests.len(), 2);
    });
}

#[gpui_kit::test]
fn save_menu_saves_current_request_and_output_as_a_separate_request(cx: &mut TestAppContext) {
    use devkit::{
        api,
        preferences::Language,
        workspace::{Module, Workspace},
    };
    let mut workspace = Workspace::default();
    workspace.general.language = Language::English;
    let project = api::Container::default();
    let destination = api::Container {
        name: "Destination".into(),
        ..Default::default()
    };
    let original = api::Request {
        name: "Original".into(),
        parent: Some(project.id.clone()),
        ..Default::default()
    };
    workspace.api.requests.push(original.clone());
    workspace.api.active_request = Some(original.id.clone());
    workspace.api.open_tabs.push(original.id.clone());
    workspace.api.containers = vec![project, destination.clone()];
    let h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", Module::Http as usize));
    let edited_url = "https://example.test/current";
    let response = api::Response {
        status: 200,
        body: b"current response".as_slice().into(),
        ..Default::default()
    };
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.replace_all("Edited", window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all(edited_url, window, cx));
        view.api
            .outputs
            .responses
            .insert(original.id.clone(), response.clone());
    });
    h.settle(cx);
    open_menu(&h, cx, "api-request-more");
    cx.update_window(h.window.into(), |_, window, cx| {
        let popup = window.find("popup-menu");
        let arrow = window.within("api-request-more").find("popup").bounds();
        assert_eq!(popup.bounds().right(), arrow.right());
        assert!(popup.bounds().top() >= arrow.bottom());
        let items = window
            .within("popup-menu")
            .find_all_by_role(gpui_kit::Role::MenuItem);
        assert!(items.iter().all(|item| item.visible()));
        let labels: Vec<_> = items.iter().map(|item| item.label().unwrap()).collect();
        assert_eq!(labels, ["Save as", "Copy as cURL"]);
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
    choose_menu(&h, cx, "api-request-more", "Save as");
    h.click(cx, "api-resource-dismiss");
    h.update(cx, |view, _, _| {
        assert_eq!(view.store.load().unwrap().api.requests, [original.clone()]);
        assert_eq!(view.api.request().unwrap().url, edited_url);
    });
    choose_menu(&h, cx, "api-request-more", "Save as");
    h.update(cx, |view, window, cx| {
        let form = view.api.resource.as_ref().unwrap();
        assert_eq!(form.name.as_ref().unwrap().read(cx).value(), "Edited copy");
        form.parent.as_ref().unwrap().update(cx, |s, cx| {
            s.set_selected_index(Some(gpui_kit::component::IndexPath::new(1)), window, cx)
        });
    });
    name_resource(&h, cx, "Saved copy");
    h.click(cx, "api-resource-save");
    let copy_id = h.update(cx, |view, _, _| {
        let saved = view.store.load().unwrap().api;
        assert_eq!(saved.requests.len(), 2);
        assert_eq!(saved.requests[0], original);
        assert!(!saved.request_outputs.contains_key(&original.id));
        let copy = &saved.requests[1];
        assert_ne!(copy.id, original.id);
        assert_eq!(copy.name, "Saved copy");
        assert_eq!(copy.url, edited_url);
        assert_eq!(copy.parent.as_ref(), Some(&destination.id));
        assert_eq!(saved.active_request.as_ref(), Some(&copy.id));
        assert_eq!(view.api.request(), Some(copy));
        assert_eq!(view.api.outputs.responses[&copy.id], response);
        assert_eq!(
            saved.request_outputs[&copy.id].response.as_ref(),
            Some(&response)
        );
        assert!(!view.api_modal_open());
        copy.id.clone()
    });
    h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().url.update(cx, |s, cx| {
            s.replace_all("https://example.test/copy?page=2", window, cx)
        });
    });
    h.click(cx, "api-save-request");
    h.update(cx, |view, _, _| {
        let saved = view.store.load().unwrap().api;
        let [source, copy] = saved.requests.as_slice() else {
            panic!("saving the copy changed the number of requests");
        };
        assert_eq!(source, &original);
        assert_eq!(copy.id, copy_id);
        assert_eq!(copy.url, "https://example.test/copy");
        assert_eq!(copy.query[0].value, "2");
        assert_eq!(
            saved.request_outputs[&copy_id].response.as_ref(),
            Some(&response)
        );
    });
}

#[gpui_kit::test]
fn menu_actions_wait_for_confirmation_and_history_deletion_keeps_saved_requests(
    cx: &mut TestAppContext,
) {
    let server = api_server::Server::new();
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    let project = h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all(server.url("/echo"), window, cx));
        view.api.project_parent().unwrap()
    });
    h.settle(cx);
    h.click(cx, "api-save-request");
    h.update(cx, |view, window, cx| {
        let url = &view.api.editor.as_ref().unwrap().url;
        url.update(cx, |s, cx| s.replace_all(server.url("/fail"), window, cx));
    });
    h.settle(cx);
    choose_menu(&h, cx, "api-request-more", "复制为 cURL");
    h.update(cx, |view, _, cx| {
        assert!(view.api_modal_open());
        assert!(view.api.action_output.read(cx).value().contains("curl"));
        assert!(view.api.action_output.read(cx).value().contains("/fail"));
        assert!(!view.api.error);
    });
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(view.api.action_output.read(cx).value().as_ref())
        );
    });
    choose_menu(
        &h,
        cx,
        gpui_kit::SharedString::from(format!("api-resource-more-{project}")),
        "执行全部请求",
    );
    h.update(cx, |view, window, cx| {
        view.run_api(window, cx);
        assert!(!view.api.execution.busy);
        assert!(history_page(&view.store).entries.is_empty());
    });
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-response-view-results").is_none());
    })
    .unwrap();
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        let page = history_page(&view.store);
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].status, Some(200));
    });
    h.click(cx, "api-response-view-results");
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find(("api-step-open", 0usize)).visible());
    })
    .unwrap();
    page(&h, cx, 1);
    choose_menu(&h, cx, ("api-history-more", 0usize), "删除记录");
    h.click(cx, "api-action-cancel");
    h.update(cx, |view, _, _| {
        assert_eq!(history_page(&view.store).entries.len(), 1)
    });
    choose_menu(&h, cx, "api-history-more", "清空历史");
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        assert!(history_page(&view.store).entries.is_empty());
        assert_eq!(view.api.saved.requests.len(), 1);
    });
    h.click(cx, "api-send");
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-response-view-results").is_none());
        assert!(window.find("api-response-content").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn moving_a_request_preserves_open_edits(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.replace_all("Create", window, cx));
    });
    h.settle(cx);
    let (project, create) = h.update(cx, |view, _, _| {
        (
            view.api.project_parent().unwrap(),
            view.api.request().unwrap().id.clone(),
        )
    });
    choose_menu(
        &h,
        cx,
        gpui_kit::SharedString::from(format!("api-resource-more-{project}")),
        "新建服务",
    );
    name_resource(&h, cx, "Folder");
    h.click(cx, "api-resource-save");
    let folder = h.update(cx, |view, _, _| view.api.request_parent().unwrap());
    new_request(&h, cx);
    h.click(cx, "api-close-save");
    h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().url.update(cx, |s, cx| {
            s.replace_all("https://example.test/draft", window, cx)
        });
    });
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.drag_to(
            gpui_kit::SharedString::from(format!("api-resource-{create}")),
            gpui_kit::SharedString::from(format!("api-resource-{folder}")),
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        assert_eq!(
            view.api
                .saved
                .requests
                .iter()
                .find(|r| r.id == create)
                .unwrap()
                .parent
                .as_deref(),
            Some(folder.as_str())
        );
        let saved = &view.api.request().unwrap().url;
        assert_eq!(saved, "https://example.test/draft");
        assert_eq!(
            view.api
                .editor
                .as_ref()
                .unwrap()
                .url
                .read(cx)
                .value()
                .as_ref(),
            saved
        );
    });
}

#[gpui_kit::test]
fn history_restore_requires_a_project_and_never_creates_root_requests(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    h.update(cx, |view, _, _| {
        let entry = devkit::api::History {
            id: "failed-execution".into(),
            timestamp: "2026-11-15T10:00:00Z".into(),
            request: devkit::api::Request::default(),
            status: None,
            duration_ms: 0,
            outcome: "未发送".into(),
            output: devkit::api::RequestOutput {
                error: Some("合成请求超时".into()),
                ..Default::default()
            }
            .into(),
        };
        view.store.prepare_history_write().unwrap()(devkit::workspace::HistoryChange::Append(&[
            entry,
        ]))
        .unwrap();
    });
    page(&h, cx, 1);
    h.click(cx, ("api-history-open", 0usize));
    h.update(cx, |_, window, _| {
        let empty = window.find("api-response-empty");
        assert!(empty.visible());
        assert!(texts(window).iter().any(|text| {
            text.visible() && text.path().starts_with(empty.path()) && text.text() == "合成请求超时"
        }));
        assert_eq!(window.find("api-response-download").disabled(), Some(true));
    });
    choose_menu(&h, cx, ("api-history-more", 0usize), "打开原请求");
    h.update(cx, |view, _, _| {
        assert!(view.api.error);
        assert!(view.api.resource.is_none());
        assert!(view.api.saved.requests.is_empty());
    });
    choose_menu(&h, cx, ("api-history-more", 0usize), "恢复为新请求");
    h.update(cx, |view, _, _| {
        assert!(view.api.saved.requests.is_empty());
        assert!(view.api.resource.is_some());
    });
    name_resource(&h, cx, "历史项目");
    h.click(cx, "api-resource-save");
    page(&h, cx, 1);
    choose_menu(&h, cx, ("api-history-more", 0usize), "恢复为新请求");
    h.update(cx, |view, _, _| {
        view.api.saved.validate().unwrap();
        assert!(view.api.request().unwrap().parent.is_some());
        assert_eq!(view.api.saved.requests.len(), 1);
        assert_eq!(view.store.load().unwrap().api.requests.len(), 1);
    });
}

#[gpui_kit::test]
fn project_bar_tracks_the_open_request_when_browsing_other_projects(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    h.click(cx, "api-environment-add");
    h.click(cx, "api-env-save");
    h.click(cx, "api-modal-close");
    let first_request = h.update(cx, |view, _, _| view.api.request().unwrap().id.clone());
    open_menu(&h, cx, "api-repository-more");
    cx.update_window(h.window.into(), |_, window, cx| {
        let menu = window.within("popup-menu");
        let items = menu.find_all_by_role(gpui_kit::Role::MenuItem);
        let labels: Vec<_> = items
            .iter()
            .filter(|item| item.visible())
            .filter_map(|item| item.label())
            .collect();
        assert_eq!(labels, ["新建项目", "导入集合", "导出集合"]);
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
    choose_menu(&h, cx, "api-repository-more", "新建项目");
    name_resource(&h, cx, "第二项目");
    h.click(cx, "api-resource-save");
    let second = h.update(cx, |view, _, _| view.api.project_parent().unwrap());
    let check_bar = |cx: &mut TestAppContext, expected: &str| {
        cx.update_window(h.window.into(), |_, window, _| {
            let title = window.find("api-project-name");
            assert!(
                texts(window).iter().any(|text| {
                    text.visible()
                        && text.path().starts_with(title.path())
                        && text.text() == expected
                }),
                "顶栏应显示 {expected}"
            );
            let switch = window.find("api-environment-switch").bounds();
            let manage = window.find("api-environment-manage").bounds();
            let name = window.find("api-request-name").bounds();
            assert_eq!(title.bounds().left(), name.left());
            assert!(title.bounds().right() <= switch.left() && switch.right() <= manage.left());
            assert_eq!(
                manage.right(),
                window
                    .within("api-request-more")
                    .find("popup")
                    .bounds()
                    .right()
            );
        })
        .unwrap();
    };
    check_bar(cx, "测试项目");
    choose_menu(&h, cx, format!("api-resource-more-{second}"), "新建服务");
    name_resource(&h, cx, "子服务");
    h.click(cx, "api-resource-save");
    new_request(&h, cx);
    check_bar(cx, "第二项目");
    h.click(cx, format!("api-resource-{first_request}"));
    check_bar(cx, "测试项目");
}

#[gpui_kit::test]
fn environment_creation_requires_save_and_closing_discards_the_draft(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    cx.update_window(h.window.into(), |_, window, _| {
        assert_eq!(window.find("api-environment-add").label(), Some("添加环境"));
        assert!(window.try_find("api-environment-switch").is_none());
        assert!(window.try_find("api-environment-manage").is_none());
    })
    .unwrap();
    h.click(cx, "api-environment-add");
    h.update(cx, |view, _, cx| {
        assert!(view.api.saved.environments.is_empty());
        view.persist(cx);
        assert!(view.store.load().unwrap().api.environments.is_empty());
    });
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-env-copy").is_none());
        assert!(window.try_find("api-env-delete").is_none());
    })
    .unwrap();
    h.click(cx, "api-modal-close");
    h.update(cx, |view, _, _| assert!(view.api.environment.is_none()));
    h.click(cx, "api-environment-add");
    h.click(cx, "api-add-environment");
    h.update(cx, |view, window, cx| {
        view.api
            .environment
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.replace_all("   ", window, cx));
    });
    h.settle(cx);
    h.click(cx, "api-env-save");
    h.update(cx, |view, _, _| {
        assert!(view.api.error);
        assert!(view.api.message.contains("环境名称不能为空"));
        assert!(view.api.saved.environments.is_empty());
    });
    h.update(cx, |view, window, cx| {
        let e = view.api.environment.as_ref().unwrap();
        e.name
            .update(cx, |s, cx| s.replace_all("开发环境", window, cx));
        e.rows[0]
            .name
            .update(cx, |s, cx| s.replace_all("baseUrl", window, cx));
        e.rows[0]
            .input
            .update(cx, |s, cx| s.replace_all("http://example.test", window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        assert!(view.api.saved.environments.is_empty());
        view.persist(cx);
        assert!(view.store.load().unwrap().api.environments.is_empty());
    });
    h.click(cx, "api-env-save");
    h.update(cx, |view, _, _| {
        assert!(!view.api.error, "{}", view.api.message);
        assert_eq!(view.api.saved.environments.len(), 1);
        let saved = view.store.load().unwrap();
        assert_eq!(saved.api.environments[0].name, "开发环境");
        assert_eq!(
            saved.api.active_environment.as_ref(),
            Some(&saved.api.environments[0].id)
        );
        assert_eq!(view.api.saved.environment_variables()[0].name, "baseUrl");
        assert_eq!(saved.api.environments[0].variables[0].name, "baseUrl");
        assert_eq!(
            saved.api.environments[0].variables[0].value,
            "http://example.test"
        );
    });
    h.click(cx, "api-modal-close");
    choose_menu(&h, cx, "api-environment-switch", "添加环境");
    h.click(cx, "api-env-save");
    h.click(cx, "api-modal-close");
    open_menu(&h, cx, "api-environment-switch");
    cx.update_window(h.window.into(), |_, window, cx| {
        assert_eq!(
            window.find("api-environment-switch").label(),
            Some("开发环境")
        );
        let menu = window.within("popup-menu");
        assert!(menu.try_find_by_label("环境列表").is_none());
        assert!(menu.try_find_by_label("无环境").is_none());
        let mut names = Vec::new();
        for name in ["开发环境", "新建环境"] {
            let label = menu.find_by_label(name).bounds();
            let delete = menu.find_by_label(&format!("删除环境“{name}”")).bounds();
            assert!(label.right() <= delete.left());
            assert!(delete.top() <= label.center().y && label.center().y <= delete.bottom());
            names.push(label);
        }
        assert!(names[0].bottom() <= names[1].top());
        assert!(names[1].bottom() <= menu.find_by_label("添加环境").bounds().top());
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
    choose_menu(&h, cx, "api-environment-switch", "新建环境");
    let h = h.reopen(cx);
    h.click(cx, ("module", 2usize));
    cx.update_window(h.window.into(), |_, window, _| {
        assert_eq!(
            window.find("api-environment-switch").label(),
            Some("新建环境")
        );
    })
    .unwrap();
    let id = h.update(cx, |view, _, _| {
        view.api.saved.active_environment.clone().unwrap()
    });
    request_environment_deletion(&h, cx, &id);
    h.click(cx, "confirm-action");
    h.update(cx, |view, _, _| {
        assert!(!view.api_modal_open());
        let saved = view.store.load().unwrap().api;
        assert_eq!(saved.environments.len(), 1);
        assert_eq!(
            saved.active_environment.as_ref(),
            Some(&saved.environments[0].id)
        );
        assert_eq!(view.api.saved.environment_variables()[0].name, "baseUrl");
    });
}

#[gpui_kit::test]
fn environment_menu_deletes_only_the_confirmed_row(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    let generation = h.update(cx, |view, _, cx| {
        for (id, name) in [("keep", "开发环境"), ("remove", "测试环境")] {
            view.api.saved.environments.push(devkit::api::Environment {
                id: id.into(),
                name: name.into(),
                variables: vec![],
            });
        }
        view.api.saved.active_environment = Some("keep".into());
        view.persist(cx);
        view.api.execution.generation
    });
    request_environment_deletion(&h, cx, "remove");
    h.update(cx, |view, window, _| {
        assert!(window.try_find("popup-menu").is_none());
        assert_eq!(
            window.find("confirm-detail").label(),
            Some("确认删除环境“测试环境”及其变量？")
        );
        assert_eq!(view.api.saved.active_environment.as_deref(), Some("keep"));
    });
    h.click(cx, "confirm-cancel");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.environments.len(), 2);
        assert_eq!(view.store.load().unwrap().api.environments.len(), 2);
    });
    request_environment_deletion(&h, cx, "remove");
    h.click(cx, "confirm-action");
    h.update(cx, |view, window, _| {
        assert_eq!(view.api.execution.generation, generation);
        assert_eq!(
            window.find("api-environment-switch").label(),
            Some("开发环境")
        );
        let saved = view.store.load().unwrap().api;
        assert_eq!(saved.environments.len(), 1);
        assert_eq!(saved.environments[0].id, "keep");
        assert_eq!(saved.active_environment.as_deref(), Some("keep"));
    });
}

#[gpui_kit::test]
fn environment_edits_save_atomically_and_deleting_the_last_restores_the_add_button(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    h.update(cx, |view, _, cx| {
        view.api.saved.environments.push(devkit::api::Environment {
            id: "edit-env".into(),
            name: "原环境".into(),
            variables: vec![devkit::api::Field {
                name: "baseUrl".into(),
                value: "http://before.test".into(),
                ..Default::default()
            }],
        });
        view.api.saved.active_environment = Some("edit-env".into());
        view.persist(cx);
    });
    page(&h, cx, 2);
    h.update(cx, |view, window, cx| {
        let e = view.api.environment.as_ref().unwrap();
        e.name
            .update(cx, |s, cx| s.replace_all("修改后", window, cx));
        e.rows[0]
            .input
            .update(cx, |s, cx| s.replace_all("http://after.test", window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        view.persist(cx);
        assert_eq!(view.api.saved.environments[0].name, "原环境");
        assert_eq!(
            devkit::api::expand_variables("${baseUrl}", view.api.saved.environment_variables())
                .unwrap(),
            "http://before.test"
        );
        assert_eq!(
            view.store.load().unwrap().api.environments[0].name,
            "原环境"
        );
        view.store =
            devkit::workspace::Store::at(h.directory.path().join("blocked/workspace.sqlite3"));
    });
    std::fs::write(h.directory.path().join("blocked"), b"file blocks directory").unwrap();
    h.click(cx, "api-env-save");
    h.update(cx, |view, _, cx| {
        assert!(view.api.error);
        assert!(view.api.message.contains("保存环境失败"));
        assert_eq!(view.api.saved.environments[0].name, "原环境");
        assert_eq!(
            view.api.environment.as_ref().unwrap().name.read(cx).value(),
            "修改后"
        );
        view.store = devkit::workspace::Store::at(h.directory.path().join("workspace.sqlite3"));
    });
    h.click(cx, "api-env-save");
    h.update(cx, |view, window, cx| {
        assert!(!view.api.error, "{}", view.api.message);
        assert_eq!(view.api.saved.environments[0].name, "修改后");
        assert_eq!(
            devkit::api::expand_variables("${baseUrl}", view.api.saved.environment_variables())
                .unwrap(),
            "http://after.test"
        );
        assert_eq!(
            view.store.load().unwrap().api.environments[0].name,
            "修改后"
        );
        view.api
            .environment
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.replace_all("未保存修改", window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, _, _| assert!(view.api.message.is_empty()));
    h.click(cx, "api-modal-close");
    page(&h, cx, 2);
    h.update(cx, |view, _, cx| {
        assert_eq!(
            view.api.environment.as_ref().unwrap().name.read(cx).value(),
            "修改后"
        );
    });
    h.click(cx, "api-modal-close");
    request_environment_deletion(&h, cx, "edit-env");
    h.click(cx, "confirm-action");
    h.update(cx, |view, _, _| {
        assert!(!view.api_modal_open());
        assert!(view.api.saved.environments.is_empty());
        assert!(view.api.saved.active_environment.is_none());
        assert!(view.store.load().unwrap().api.environments.is_empty());
    });
    cx.update_window(h.window.into(), |_, window, _| {
        assert_eq!(window.find("api-environment-add").label(), Some("添加环境"));
        assert!(window.try_find("api-environment-switch").is_none());
        assert!(window.try_find("api-environment-manage").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn api_editing_import_and_environment_are_isolated(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "{\"kept\":true}");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    h.update(cx, |view, window, cx| {
        let e = view.api.editor.as_ref().unwrap();
        e.url.update(cx, |s, cx| {
            s.replace_all("http://127.0.0.1/items?x=1&x=2", window, cx)
        });
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        assert_eq!(view.api.request().unwrap().query.len(), 2);
        view.api.section = "Params";
        view.api_actions().add_row("query", window, cx);
        assert_eq!(view.api.editor.as_ref().unwrap().query.len(), 3);
    });
    h.click(cx, "api-environment-add");
    h.click(cx, "api-add-environment");
    h.update(cx, |view, window, cx| {
        let row = &view.api.environment.as_ref().unwrap().rows[0];
        row.name
            .update(cx, |s, cx| s.replace_all("token", window, cx));
        row.input
            .update(cx, |s, cx| s.replace_all("SESSION_SECRET_123", window, cx));
    });
    h.settle(cx);
    h.click(cx, "api-env-save");
    h.update(cx, |view, _, cx| {
        view.persist(cx);
        let saved = crate::ui::test_support::workspace_bytes_text(view.store.path());
        assert!(!saved.contains("SESSION_SECRET_123"));
        assert_eq!(
            view.api.saved.environments[0].variables[0].value,
            "SESSION_SECRET_123"
        );
        assert_eq!(view.store.load().unwrap().api.environments.len(), 1);
        assert_eq!(view.tools.tabs[0].draft.input, "{\"kept\":true}");
    });
    page(&h, cx, 3);
    let file = h.directory.path().join("postman.json");
    std::fs::write(
        &file,
        r#"{"info":{"name":"Imported","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"event":[{"listen":"test"}],"item":[{"name":"Get","request":{"method":"GET","url":"http://127.0.0.1/example"}}]}"#,
    )
    .unwrap();
    select_import_format(&h, cx, CollectionFormat::Postman);
    h.click(cx, "api-import-local");
    h.click(cx, "api-import-file");
    h.choose_path(cx, &file);
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 1);
    });
    h.click(cx, "api-import-apply");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 2);
        assert!(!view.api_modal_open());
        assert!(view.api.message.contains("集合级脚本未执行"));
    });
    h.click(cx, ("module", 0usize));
    h.update(cx, |view, _, cx| {
        assert_eq!(view.tools.tabs[0].input.read(cx).value(), "{\"kept\":true}")
    });
}
#[gpui_kit::test]
fn openapi_online_import_reports_http_failure_and_uses_the_document_address(
    cx: &mut TestAppContext,
) {
    use devkit::api::Field;

    let server = api_server::Server::new();
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    page(&h, cx, 3);
    select_import_format(&h, cx, CollectionFormat::OpenApi);
    h.click(cx, "api-import-online");
    h.update(cx, |view, window, cx| {
        view.api.import_url.update(cx, |s, cx| {
            s.replace_all(server.url("/fail"), window, cx);
        });
    });
    h.click(cx, "api-import-apply");
    h.update(cx, |view, window, cx| {
        assert!(view.api_modal_open());
        assert!(view.api.saved.requests.is_empty());
        let error = window.find("api-modal-message");
        let error = error.label().unwrap();
        assert!(error.contains("HTTP 500"), "{error}");
        view.api.import_url.update(cx, |s, cx| {
            s.replace_all(server.url("/docs/openapi.json"), window, cx);
        });
    });
    h.click(cx, "api-import-apply");
    let request_id = h.update(cx, |view, window, _| {
        assert!(!view.api_modal_open());
        assert!(window.find("api-workspace-message").visible());
        let saved = view.store.load().unwrap().api;
        assert_eq!(saved.requests.len(), 2);
        assert_eq!(saved.containers.len(), 2);
        let request = saved
            .requests
            .iter()
            .find(|request| request.name == "Get item")
            .unwrap();
        assert_eq!(saved.path(request), ["Items API", "catalog", "Get item"]);
        assert_eq!(request.path_params, [Field::new("item_id", "")]);
        assert_eq!(
            saved.environments[0].variables,
            [Field::new("baseUrl", server.url(""))]
        );
        assert_eq!(server.requests.lock().unwrap().len(), 2);
        request.id.clone()
    });
    h.click(cx, format!("api-resource-{request_id}"));
    h.click(cx, ("api-request-section", 0usize));
    h.update(cx, |_, window, _| {
        assert!(window.find(("api-path-value", 0usize)).visible());
    });
    h.click(cx, "api-send");
    h.update(cx, |view, _, _| {
        assert!(view.api.outputs.request_errors[&request_id].contains("item_id"));
        assert_eq!(server.requests.lock().unwrap().len(), 2);
    });
    h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().path_values[0].update(cx, |s, cx| {
            s.replace_all("part/a b", window, cx);
        });
    });
    h.click(cx, "api-save-request");
    h.update(cx, |view, _, _| {
        let saved = view.store.load().unwrap();
        let request = saved
            .api
            .requests
            .iter()
            .find(|r| r.id == request_id)
            .unwrap();
        assert_eq!(request.path_params, [Field::new("item_id", "part/a b")]);
        assert_eq!(saved.api.environment_variables().len(), 1);
    });
    h.click(cx, "api-send");
    {
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[2].starts_with(b"GET /items/part%2Fa%20b HTTP/1.1\r\n"));
    }
    page(&h, cx, 1);
    h.click(cx, ("api-history-open", 0usize));
    h.update(cx, |view, window, _| {
        assert!(window.find("api-path-parameters").visible());
        let entry = view.api.history_entry().unwrap();
        assert_eq!(
            entry.request.path_params,
            [Field::new("item_id", "part/a b")]
        );
    });
}

#[gpui_kit::test]
fn cancelling_online_import_stops_the_download_and_discards_the_form(cx: &mut TestAppContext) {
    use std::{
        sync::atomic::Ordering,
        time::{Duration, Instant},
    };

    let server = api_server::Server::new();
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    page(&h, cx, 3);
    select_import_format(&h, cx, CollectionFormat::OpenApi);
    h.click(cx, "api-import-online");
    h.update(cx, |view, window, cx| {
        view.api.import_url.update(cx, |s, cx| {
            s.replace_all(server.url("/stall"), window, cx);
        });
    });
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.click("api-import-apply", cx);
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while server.requests.lock().unwrap().is_empty() {
        assert!(
            Instant::now() < deadline,
            "import did not start downloading"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    h.click(cx, "api-collection-cancel");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !server.closed.load(Ordering::Relaxed) {
        assert!(Instant::now() < deadline, "import download did not stop");
        std::thread::sleep(Duration::from_millis(10));
    }
    page(&h, cx, 3);
    h.update(cx, |view, window, cx| {
        assert!(view.api.import_url.read(cx).value().is_empty());
        assert!(view.store.load().unwrap().api.requests.is_empty());
        assert!(window.try_find("api-modal-message").is_none());
    });
}

#[gpui_kit::test]
fn api_file_dialogs_response_previews_and_resource_forms(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    let file = h.directory.path().join("api.json");
    std::fs::write(
        &file,
        include_str!("../../../tests/fixtures/api/talend.json"),
    )
    .unwrap();
    page(&h, cx, 3);
    select_import_format(&h, cx, CollectionFormat::Postman);
    h.click(cx, "api-import-local");
    h.click(cx, "api-import-file");
    cx.simulate_path_prompt_response(|_| None);
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert_eq!(window.find("api-import-apply").disabled(), Some(true));
    });
    h.click(cx, "api-import-file");
    h.choose_path(cx, &file);
    h.update(cx, |view, window, _| {
        assert_eq!(view.api.saved.requests.len(), 1);
        assert_eq!(window.find("api-import-filename").label(), Some("api.json"));
    });
    h.click(cx, "api-import-apply");
    h.update(cx, |view, window, _| {
        assert!(view.api_modal_open());
        let message = window.find("api-modal-message");
        let message = message.label().unwrap();
        assert!(message.contains("Postman Collection") && message.contains("Talend API Tester"));
        assert_eq!(view.store.load().unwrap().api.requests.len(), 1);
    });
    select_import_format(&h, cx, CollectionFormat::Talend);
    let blocked = h.directory.path().join("blocked");
    std::fs::write(&blocked, b"file blocks directory").unwrap();
    let store = h.update(cx, |view, _, _| {
        std::mem::replace(
            &mut view.store,
            devkit::workspace::Store::at(blocked.join("workspace.sqlite3")),
        )
    });
    h.click(cx, "api-import-apply");
    h.update(cx, |view, window, _| {
        assert!(view.api_modal_open());
        assert!(
            window
                .find("api-modal-message")
                .label()
                .unwrap()
                .contains("保存导入结果失败")
        );
        assert_eq!(view.api.saved.requests.len(), 1);
        assert_eq!(store.load().unwrap().api.requests.len(), 1);
        view.store = store;
    });
    h.click(cx, "api-import-apply");
    h.update(cx, |view, _, _| {
        assert!(!view.api_modal_open());
        assert_eq!(view.store.load().unwrap().api.requests.len(), 2);
        assert!(view.api.message.starts_with("导入成功"));
    });
    let project = h.update(cx, |view, _, _| view.api.project_parent().unwrap());
    choose_menu(
        &h,
        cx,
        gpui_kit::SharedString::from(format!("api-resource-more-{project}")),
        "新建服务",
    );
    name_resource(&h, cx, "Service");
    h.click(cx, "api-resource-save");
    let service = h.update(cx, |view, _, _| {
        view.api
            .saved
            .containers
            .iter()
            .find(|c| c.name == "Service")
            .unwrap()
            .id
            .clone()
    });
    h.update(cx, |view, window, cx| {
        let request = view.api.saved.requests[0].id.clone();
        view.api
            .move_tree_resource(&request, service.clone())
            .unwrap();
        view.api_actions().resource_form(
            super::ResourceOperation::Edit(service.clone()),
            window,
            cx,
        );
    });
    h.settle(cx);
    choose_menu(
        &h,
        cx,
        gpui_kit::SharedString::from(format!("api-resource-more-{service}")),
        "复制",
    );
    h.click(cx, "api-resource-save");
    h.update(cx, |view, _, _| {
        assert!(
            view.api
                .saved
                .containers
                .iter()
                .any(|c| c.name == "Service 副本")
        )
    });
    page(&h, cx, 4);
    h.update(cx, |_, window, _| {
        assert_eq!(window.find("api-export-selected").disabled(), Some(true));
        assert_eq!(
            window.find("api-export-format").label(),
            Some("Talend v6 JSON")
        );
        assert_eq!(
            window.find("api-export-count").label(),
            Some("已选项目 0 / 2")
        );
        assert!(
            window
                .try_find(format!("api-export-project-{service}"))
                .is_none()
        );
    });
    h.click(cx, "api-export-toggle-all");
    h.update(cx, |view, window, _| {
        assert_eq!(view.api.export.as_ref().unwrap().projects.len(), 2);
        assert_eq!(
            window.find("api-export-count").label(),
            Some("已选项目 2 / 2")
        );
    });
    h.click(cx, "api-export-toggle-all");
    h.click(cx, format!("api-export-project-{project}"));
    h.update(cx, |_, window, _| {
        assert_eq!(
            window.find("api-export-count").label(),
            Some("已选项目 1 / 2")
        );
    });
    h.click(cx, "api-export-format");
    cx.update_window(h.window.into(), |_, window, cx| {
        assert_format_menu_aligned(window, "api-export-format");
        let mut menu = window.within("popup-menu");
        for label in [
            "Talend v6 JSON",
            "Postman v2.1 JSON",
            "OpenAPI 3.1 JSON",
            "HAR 1.2",
        ] {
            assert!(menu.find_by_label(label).visible());
        }
        let id = menu
            .find_by_label("OpenAPI 3.1 JSON")
            .path()
            .last()
            .unwrap()
            .clone();
        menu.click(id, cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert_eq!(
            window.find("api-export-format").label(),
            Some("OpenAPI 3.1 JSON")
        );
    });
    h.click(cx, "api-export-format");
    cx.update_window(h.window.into(), |_, window, cx| {
        assert_format_menu_aligned(window, "api-export-format");
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, "api-export-selected");
    cx.simulate_new_path_selection(|_| None);
    h.settle(cx);
    h.click(cx, "api-export-selected");
    h.save_to(cx, &blocked.join("exported.json"));
    h.update(cx, |view, window, _| {
        assert!(view.api_modal_open());
        assert!(
            window
                .find("api-modal-message")
                .label()
                .unwrap()
                .contains("保存导出文件失败")
        );
    });
    h.click(cx, "api-export-selected");
    let exported = h.directory.path().join("openapi.json");
    h.save_to(cx, &exported);
    h.update(cx, |view, _, _| assert!(!view.api_modal_open()));
    let exported = devkit::api::exchange::import_as(
        &std::fs::read_to_string(exported).unwrap(),
        None,
        devkit::api::exchange::CollectionFormat::OpenApi,
    )
    .unwrap()
    .api;
    assert_eq!(exported.requests.len(), 2);
    assert_eq!(exported.containers.len(), 3);
    assert!(exported.environments.is_empty());
    assert!(
        exported
            .requests
            .iter()
            .all(|request| exported.path(request)[0] == "测试项目")
    );
    let request = h.update(cx, |view, _, _| view.api.saved.requests[0].id.clone());
    h.click(
        cx,
        gpui_kit::SharedString::from(format!("api-resource-{request}")),
    );
    let bytes = vec![0, 255, 128, 42];
    h.update(cx, |view, window, cx| {
        let id = view.api.saved.active_request.clone().unwrap();
        view.api.outputs.responses.insert(
            id,
            devkit::api::Response {
                status: 200,
                url: "http://example.test/image".into(),
                headers: vec![("content-type".into(), "application/octet-stream".into())],
                body: bytes.clone().into(),
                ..devkit::api::Response::default()
            },
        );
        view.api_actions().refresh_output(window, cx);
    });
    h.settle(cx);
    h.click(cx, "api-response-download");
    h.click(cx, "api-action-confirm");
    let download = h.directory.path().join("response.bin");
    h.save_to(cx, &download);
    assert_eq!(std::fs::read(download).unwrap(), bytes);
    h.click(cx, "api-modal-close");
    h.click(cx, "api-response-to-body");
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        let request = view.api.request().unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.body.kind, devkit::api::BodyKind::Binary);
        assert_eq!(request.body.binary.as_deref(), Some(bytes.as_slice()));
    });
    page(&h, cx, 0);
    h.click(cx, ("api-request-section", 2usize));
    h.click(cx, "api-binary-file");
    h.choose_path(cx, &file);
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.request().unwrap().body.path.as_ref(), Some(&file));
    });
    h.click(cx, "api-save-request");
    for i in 0..5usize {
        page(&h, cx, i);
    }
}
#[gpui_kit::test]
fn api_sends_through_production_handlers_and_keeps_cancelled_results_out(cx: &mut TestAppContext) {
    let server = api_server::Server::new();
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all(server.url("/html"), window, cx))
    });
    h.settle(cx);
    h.click(cx, "api-send");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.outputs.responses.len(), 1);
        assert_eq!(history_page(&view.store).entries.len(), 1);
        assert!(!view.api.error, "{}", view.api.message);
        assert!(view.store.load().unwrap().api.requests[0].url.is_empty());
    });
    h.click(cx, "api-response-view-preview");
    h.click(cx, ("api-html-form", 0usize));
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        view.api.saved.validate().unwrap();
        let r = view.api.request().unwrap();
        assert_eq!(r.method, "POST");
        assert_eq!(r.body.fields[0].name, "message");
    });
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all(server.url("/stall"), window, cx));
    });
    h.settle(cx);
    // Dispatch and invalidate immediately; a late completion cannot replace active data.
    h.update(cx, |view, window, cx| {
        view.run_api(window, cx);
        assert!(view.api.execution.busy);
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all(server.url("/echo"), window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(!view.api.execution.busy);
        assert!(view.api.request().unwrap().url.ends_with("/echo"));
        assert_eq!(history_page(&view.store).entries.len(), 1);
    });
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all(server.url("/stall"), window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| view.run_api(window, cx));
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("api-cancel").label(), Some("取消"));
        assert_eq!(
            window.find("api-request-name").bounds().right(),
            window.find("api-request-url").bounds().right()
        );
    })
    .unwrap();
    h.click(cx, "api-cancel");
    h.update(cx, |view, _, _| {
        assert!(!view.api.execution.busy);
        assert_eq!(history_page(&view.store).entries.len(), 1);
    });
}

#[gpui_kit::test]
fn send_menu_selects_redirect_policy_for_subsequent_requests(cx: &mut TestAppContext) {
    use devkit::workspace::Module;
    let server = api_server::Server::new();
    let h = Harness::with_workspace(cx, Default::default());
    h.click(cx, ("module", Module::Http as usize));
    new_request(&h, cx);
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |state, cx| {
                state.replace_all(server.url("/redirect"), window, cx);
            });
    });
    h.settle(cx);

    for (follow, status, path) in [(true, 200, "/echo"), (false, 302, "/redirect")] {
        let requests_before = server.requests.lock().unwrap().len();
        open_menu(&h, cx, "api-send-more");
        cx.update_window(h.window.into(), |_, window, cx| {
            let popup = window.within("popup-menu");
            let items = popup.find_all_by_role(gpui_kit::Role::MenuItem);
            let labels: Vec<_> = items.iter().map(|item| item.label().unwrap()).collect();
            assert_eq!(labels, ["跟随重定向", "不跟随重定向"]);
            assert_eq!(items[0].checked().unwrap_or(false), !follow);
            assert_eq!(items[1].checked().unwrap_or(false), follow);
            let target = if follow { &items[0] } else { &items[1] };
            let id = target.path().last().unwrap().clone();
            window.within("popup-menu").click(id, cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |view, _, _| {
            let saved = view.store.load().unwrap().api;
            assert_eq!(saved.settings.follow_redirects, follow);
            assert!(saved.requests[0].url.is_empty());
        });
        assert_eq!(server.requests.lock().unwrap().len(), requests_before);
        h.click(cx, "api-send");
        h.update(cx, |view, _, _| {
            let response = &view.api.outputs.responses[&view.api.request().unwrap().id];
            assert_eq!(response.status, status);
            assert_eq!(response.url, server.url(path));
        });
    }
}

#[gpui_kit::test]
fn failed_send_never_displays_an_earlier_successful_response(cx: &mut TestAppContext) {
    let server = api_server::Server::new();
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all(server.url("/echo"), window, cx))
    });
    h.settle(cx);
    h.click(cx, "api-send");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.outputs.responses.len(), 1)
    });
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all("http://127.0.0.1:0/", window, cx))
    });
    h.settle(cx);
    h.click(cx, "api-send");
    h.update(cx, |view, _, cx| {
        assert!(view.api.error);
        assert!(view.api.execution.steps[0].error.is_some());
        assert!(view.api.outputs.responses.is_empty());
        assert!(view.api.response_display.body.read(cx).value().is_empty());
        let history = history_entries(&view.store);
        let failure = history[0].output.as_ref();
        assert!(failure.response.is_none());
        assert_eq!(failure.error, view.api.execution.steps[0].error);
        assert!(history[1].output.as_ref().response.is_some());
    });
}

fn assert_dialog_controls(
    h: &Harness,
    cx: &mut TestAppContext,
    controls: &[&'static str],
    max_height: f32,
) {
    cx.update_window(h.window.into(), |_, window, _| {
        let dialog = window.find("api-modal").bounds();
        let header = window.find("workbench-dialog-header").bounds();
        let title = window.find("workbench-dialog-title").bounds();
        let close = window.find("api-modal-close").bounds();
        assert!(header.top() >= dialog.top() && header.right() <= dialog.right());
        assert!(title.right() <= close.left() && close.bottom() <= header.bottom());
        assert!(
            dialog.size.height <= px(max_height),
            "dialog too tall: {dialog:?}"
        );
        for id in controls {
            let control = window.find(*id);
            assert!(control.visible(), "{id} is hidden");
            let bounds = control.bounds();
            assert!(
                bounds.left() >= dialog.left() && bounds.right() <= dialog.right(),
                "{id}: {bounds:?} outside {dialog:?}"
            );
            assert!(
                bounds.top() >= dialog.top() && bounds.bottom() <= dialog.bottom(),
                "{id}: {bounds:?} outside {dialog:?}"
            );
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn response_views_follow_media_type_and_hex_is_in_the_menu(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    cx.simulate_window_resize(h.window.into(), size(px(1440.), px(940.)));
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    let show = |cx: &mut TestAppContext, kind: &str, data: &[u8]| {
        h.update(cx, |view, window, cx| {
            let id = view.api.saved.active_request.clone().unwrap();
            view.api.outputs.responses.insert(
                id,
                devkit::api::Response {
                    url: "https://example.test/".into(),
                    status: 200,
                    headers: vec![
                        ("Content-Type".into(), kind.into()),
                        ("Cache-Control".into(), "no-cache".into()),
                        ("Cache-Control".into(), "private".into()),
                    ],
                    sent_headers: vec![devkit::api::Field::new("Accept", "text/plain")],
                    body: data.into(),
                    ..devkit::api::Response::default()
                },
            );
            view.api_actions().refresh_output(window, cx);
        });
        h.settle(cx);
    };
    show(cx, "text/event-stream", b"data: hello\n\n");
    cx.update_window(h.window.into(), |_, window, _| {
        let tabs = window.within("api-response-views");
        for label in ["Pretty", "Raw"] {
            assert!(tabs.find_by_label(label).visible());
        }
        for label in ["Hex", "Preview", "运行结果", "链接", "响应头", "发送头"] {
            assert!(tabs.try_find_by_label(label).is_none());
        }
        let headers = window.find("api-response-headers-panel").bounds();
        let body = window.find("api-response-body-panel").bounds();
        let format = window.find("api-response-headers-format");
        assert_eq!(headers.size.width, px(496.));
        assert!(headers.right() <= body.left());
        assert_eq!(headers.top(), body.top());
        assert!(window.find("api-response-summary").bounds().bottom() <= body.top());
        assert_eq!(format.label(), Some("Pretty"));
        assert!(format.bounds().left() >= window.find("api-response-view-sent").bounds().right());
        assert!(format.bounds().right() <= headers.right());
        let pretty_tab = window.find("api-response-view-pretty").bounds();
        assert!(format.bounds().size.width >= pretty_tab.size.width + window.rem_size());
        let pretty = window.find("api-received-headers-pretty");
        let cells: Vec<_> = texts(window)
            .into_iter()
            .filter(|text| text.visible() && text.path().starts_with(pretty.path()))
            .collect();
        assert_eq!(
            cells.iter().map(|cell| cell.text()).collect::<Vec<_>>(),
            [
                "Content-Type",
                "text/event-stream",
                "Cache-Control",
                "no-cache",
                "Cache-Control",
                "private"
            ]
        );
        for row in cells.chunks_exact(2) {
            assert_eq!(row[0].bounds().top(), row[1].bounds().top());
            assert_eq!(row[0].bounds().left(), cells[0].bounds().left());
            assert_eq!(row[1].bounds().left(), cells[1].bounds().left());
            assert!(row[0].bounds().right() <= row[1].bounds().left());
        }
        assert!(window.find("api-response-content").visible());
        for (id, label) in [
            ("api-response-copy", "复制正文"),
            ("api-response-download", "下载"),
            ("api-response-to-body", "转请求体"),
        ] {
            let button = window.find(id);
            assert!(button.visible());
            assert_eq!(button.label(), Some(label));
            assert_ne!(button.disabled(), Some(true));
            assert!(
                button.bounds().left() >= body.left() && button.bounds().right() <= body.right()
            );
        }
    })
    .unwrap();
    choose_menu(&h, cx, "api-response-headers-format", "Raw");
    cx.update_window(h.window.into(), |_, window, _| {
        assert_eq!(
            window.find("api-response-headers-format").label(),
            Some("Raw")
        );
        assert!(window.find("api-received-headers-raw").visible());
        assert!(window.try_find("api-received-headers-pretty").is_none());
    })
    .unwrap();
    h.update(cx, |view, _, cx| {
        assert_eq!(
            view.api.response_display.headers.read(cx).value(),
            "Content-Type: text/event-stream\nCache-Control: no-cache\nCache-Control: private"
        );
        assert_eq!(view.api.response_display.view, "pretty");
        assert_eq!(
            view.api.response_display.body.read(cx).value(),
            "data: hello\n\n"
        );
    });
    h.click(cx, "api-response-view-sent");
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find(("api-sent-reuse", 0usize)).visible());
        assert!(window.try_find("api-response-headers-format").is_none());
        assert!(window.find("api-response-content").visible());
    })
    .unwrap();
    h.click(cx, "api-response-view-headers");
    assert!(
        cx.update_window(h.window.into(), |_, window, _| {
            window.find("api-received-headers-raw").visible()
        })
        .unwrap()
    );
    choose_menu(&h, cx, "api-response-headers-format", "Pretty");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, _| {
        let response = window.find("api-response-panel").bounds();
        let headers = window.find("api-response-headers-panel").bounds();
        let body = window.find("api-response-body-panel").bounds();
        assert!(window.find("api-received-headers-pretty").visible());
        assert!(headers.right() <= body.left());
        assert!(body.right() <= response.right());
        assert!(body.size.width >= px(250.));
        assert!(window.find("api-response-more").bounds().right() <= body.right());
    })
    .unwrap();
    choose_menu(&h, cx, "api-response-more", "查看 Hex");
    h.update(cx, |view, _, cx| {
        let text = view.api.response_display.body.read(cx).value();
        assert!(text.starts_with("00000000  64 61 74 61"), "{text}");
    });

    show(cx, "Text/HTML; charset=UTF-8", b"<p>Hello</p>");
    h.click(cx, "api-response-view-preview");
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("api-html-preview").visible());
    })
    .unwrap();
    let json = "{\"answer\":42}\n";
    show(cx, "application/json", json.as_bytes());
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-response-view-preview").is_none());
        assert!(window.find("api-response-content").visible());
    })
    .unwrap();
    h.update(cx, |view, _, cx| {
        assert!(
            view.api
                .response_display
                .body
                .read(cx)
                .value()
                .contains(r#""answer": 42"#)
        );
    });
    h.click(cx, "api-response-copy");
    h.update(cx, |view, _, cx| {
        assert!(!view.api_modal_open());
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("{\n  \"answer\": 42\n}"),
        );
    });
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(1, 1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    show(cx, "IMAGE/PNG", png.get_ref());
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("api-response-view-preview").visible());
        assert!(window.find("api-image-preview").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn request_body_copy_uses_the_current_unsaved_text(cx: &mut TestAppContext) {
    use devkit::{
        api::{Body, BodyKind, Container, Request},
        workspace::{Module, Workspace},
    };
    let project = Container::default();
    let request = Request {
        parent: Some(project.id.clone()),
        body: Body {
            kind: BodyKind::Json,
            secret: true,
            ..Body::default()
        },
        ..Request::default()
    };
    let mut workspace = Workspace::default();
    workspace.api.active_request = Some(request.id.clone());
    workspace.api.containers.push(project);
    workspace.api.requests.push(request.clone());
    let h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", Module::Http as usize));
    h.update(cx, |_, window, _| {
        assert_eq!(window.find("api-body-copy").disabled(), Some(true));
    });

    let body = " {\n  \"message\": \"示例 ${value}\"\n}\n";
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .body
            .update(cx, |editor, cx| editor.replace_all(body, window, cx));
    });
    h.settle(cx);
    h.click(cx, "api-body-copy");
    h.update(cx, |view, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(body)
        );
        assert!(view.api.request_changed());
        let draft = view.api.request().unwrap();
        assert!(draft.body.secret);
        assert!(draft.disk_snapshot().body.text.is_empty());
        assert_eq!(view.store.load().unwrap().api.requests, [request]);
    });
}

#[gpui_kit::test]
fn response_body_actions_use_the_selected_text_format(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    let raw_bytes = b"{\"answer\":\"caf\xe9\"}\r\n";
    h.update(cx, |view, window, cx| {
        let id = view.api.saved.active_request.clone().unwrap();
        view.api.outputs.responses.insert(
            id,
            devkit::api::Response {
                status: 200,
                headers: vec![(
                    "content-type".into(),
                    "application/json; charset=windows-1252".into(),
                )],
                body: raw_bytes.as_slice().into(),
                ..devkit::api::Response::default()
            },
        );
        view.api_actions().refresh_output(window, cx);
    });
    h.settle(cx);

    let pretty = "{\n  \"answer\": \"café\"\n}";
    for (format, text, bytes) in [
        ("pretty", pretty, pretty.as_bytes()),
        ("raw", "{\"answer\":\"café\"}\r\n", raw_bytes.as_slice()),
    ] {
        h.click(
            cx,
            gpui_kit::SharedString::from(format!("api-response-view-{format}")),
        );
        h.click(cx, "api-response-copy");
        h.update(cx, |view, _, cx| {
            assert!(!view.api_modal_open());
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some(text)
            );
        });

        h.click(cx, "api-response-download");
        h.click(cx, "api-action-confirm");
        let path = h.directory.path().join(format!("{format}.txt"));
        h.save_to(cx, &path);
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        h.click(cx, "api-modal-close");

        h.click(cx, "api-response-to-body");
        h.click(cx, "api-action-confirm");
        h.update(cx, |view, _, _| {
            let request = view.api.request().unwrap();
            assert_eq!(request.method, "POST");
            assert_eq!(request.body.kind, devkit::api::BodyKind::Json);
            assert_eq!(request.body.text, text);
        });
    }
}

#[gpui_kit::test]
fn headers_use_filtered_dropdowns_and_save_values_in_portable_storage(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    h.click(cx, ("api-request-section", 1usize));
    h.click(cx, "api-add-headers");
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-header-suggestions").is_none());
        assert!(window.try_find("api-header-hint-0-0").is_none());
    })
    .unwrap();

    h.click(cx, "api-row-name-headers-0");
    cx.update_window(h.window.into(), |_, window, _| {
        let input = window.find("api-row-name-headers-0").bounds();
        let menu = window.find("api-header-suggestions").bounds();
        assert_eq!(menu.left(), input.left());
        assert!(menu.top() >= input.bottom());
        assert_eq!(
            window.find(("api-header-suggestion", 0usize)).label(),
            Some("Accept")
        );
    })
    .unwrap();
    h.update(cx, |view, window, cx| {
        let row = &view.api.editor.as_ref().unwrap().headers[0];
        row.name.update(cx, |s, cx| s.replace_all("au", window, cx));
    });
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        assert_eq!(
            window.find(("api-header-suggestion", 0usize)).label(),
            Some("Authorization")
        );
        assert!(window.try_find(("api-header-suggestion", 1usize)).is_none());
        window.press("down", cx);
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| window.press("enter", cx))
        .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-header-suggestions").is_none());
    })
    .unwrap();
    h.update(cx, |view, window, cx| {
        assert_eq!(view.api.request().unwrap().headers[0].name, "Authorization");
        view.api.editor.as_ref().unwrap().headers[0]
            .input
            .update(cx, |s, cx| s.replace_all("Bearer synthetic", window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        let header = &view.api.editor.as_ref().unwrap().headers[0];
        assert_eq!(header.input.read(cx).value(), "Bearer synthetic");
        assert!(!header.input.read(cx).presentation().is_masked());
        view.persist(cx);
        assert!(
            view.store.load().unwrap().api.requests[0]
                .headers
                .is_empty()
        );
    });
    h.click(cx, "api-save-request");
    h.update(cx, |view, _, _| {
        assert_eq!(
            view.store.load().unwrap().api.requests[0].headers[0].value,
            "Bearer synthetic"
        );
        let file = crate::ui::test_support::workspace_bytes_text(view.store.path());
        assert!(file.contains("Bearer synthetic"));
    });

    h.click(cx, "api-add-headers");
    h.click(cx, "api-row-name-headers-1");
    h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().headers[1]
            .name
            .update(cx, |s, cx| s.replace_all("content-", window, cx));
    });
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        for key in ["down", "down", "down", "up", "down", "enter"] {
            window.press(key, cx);
        }
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, "api-row-value-headers-1");
    h.click(cx, ("api-header-suggestion", 0usize));
    h.update(cx, |view, _, _| {
        let header = &view.api.request().unwrap().headers[1];
        assert_eq!(header.name, "Content-Type");
        assert_eq!(header.value, "application/json");
    });
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-value-hint-1-0").is_none());
        assert!(window.try_find("api-header-suggestions").is_none());
    })
    .unwrap();

    h.click(cx, "api-add-headers");
    h.click(cx, "api-row-name-headers-2");
    cx.update_window(h.window.into(), |_, window, cx| window.press("escape", cx))
        .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-header-suggestions").is_none());
    })
    .unwrap();
    h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().headers[2]
            .name
            .update(cx, |s, cx| s.replace_all("X-DevKit-Custom", window, cx));
    });
    h.settle(cx);
    h.click(cx, "api-toggle-raw-headers");
    h.click(cx, "api-toggle-raw-headers");
    h.update(cx, |view, _, cx| {
        let editor = view.api.editor.as_ref().unwrap();
        assert_eq!(editor.headers[2].name.read(cx).value(), "X-DevKit-Custom");
        assert!(!editor.headers[0].input.read(cx).presentation().is_masked());
    });
}

#[gpui_kit::test]
fn each_send_automatically_saves_its_own_history_and_can_be_saved_as(cx: &mut TestAppContext) {
    use devkit::{
        api::{Container, Field, Request, assertions::Assertion},
        workspace::{Store, Workspace},
    };
    let server = api_server::Server::new();
    let project = Container::default();
    let request = Request {
        name: "两次执行".into(),
        url: server.url("/echo"),
        parent: Some(project.id.clone()),
        headers: vec![Field {
            secret: true,
            ..Field::new("Authorization", "Bearer synthetic-history")
        }],
        assertions: vec![Assertion::default()],
        ..Default::default()
    };
    let mut workspace = Workspace::default();
    workspace.api.requests.push(request.clone());
    workspace.api.containers.push(project);
    workspace.api.active_request = Some(request.id.clone());
    workspace.api.open_tabs.push(request.id.clone());
    let mut h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", 2usize));
    h.click(cx, "api-send");
    h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().url.update(cx, |s, cx| {
            s.replace_all(server.url("/binary?page=2"), window, cx)
        });
    });
    h.click(cx, "api-send");
    let store = Store::at(h.directory.path().join("workspace.sqlite3"));
    let saved = store.load().unwrap().api;
    assert_eq!(saved.requests, [request.clone()]);
    assert!(saved.request_outputs.is_empty());
    let history = history_entries(&store);
    let [second, first] = history.as_slice() else {
        panic!("each completed execution needs one history entry")
    };
    assert_ne!(first.id, second.id);
    assert_eq!(first.request, request);
    assert_eq!(second.request.id, request.id);
    assert_eq!(second.request.query[0].value, "2");
    let first_output = first.output.as_ref();
    assert!(first_output.verdicts[0].passed);
    let echo = first_output.response.as_ref().unwrap();
    assert_eq!(echo.status, 200);
    assert!(echo.text().contains("Bearer synthetic-history"));
    assert_eq!(echo.media_type(), "application/json");
    assert!(echo.sent_headers.iter().any(
        |f| f.name.eq_ignore_ascii_case("authorization") && f.value == request.headers[0].value
    ));
    let binary = second.output.as_ref().response.as_ref().unwrap();
    assert_eq!(binary.body.as_ref(), [0, 255, 13, 10, 128, 42]);
    assert_eq!(binary.media_type(), "application/octet-stream");
    assert_eq!(binary.url, server.url("/binary?page=2"));

    h.click(cx, ("module", 0usize));
    h.click(cx, "api-action-confirm");
    h = h.reopen(cx);
    cx.simulate_window_resize(h.window.into(), size(px(1440.), px(940.)));
    h.click(cx, ("module", 2usize));
    page(&h, cx, 1);
    h.click(cx, ("api-history-open", 0usize));
    h.update(cx, |view, window, cx| {
        assert!(window.find("api-history-request-name").visible());
        assert!(window.find("api-history-badge").visible());
        assert!(window.find("api-history-save-as").visible());
        for id in [
            "api-send",
            "api-send-more",
            "api-save-request",
            "api-request-more",
            "api-add-query",
            "api-response-to-body",
        ] {
            assert!(window.try_find(id).is_none());
        }
        let field = window.find(("api-history-field-query", 0usize));
        let response = window.find("api-response-summary").bounds();
        let headers = window.find("api-response-headers-panel").bounds();
        let body = window.find("api-response-body-panel").bounds();
        assert!(field.visible());
        assert!(field.bounds().bottom() < response.top());
        assert!(headers.right() <= body.left());
        assert_eq!(headers.top(), body.top());
        for expected in ["page", "2"] {
            assert!(texts(window).iter().any(|cell| {
                cell.visible() && cell.path().starts_with(field.path()) && cell.text() == expected
            }));
        }
        let detail = view.api.history.detail.as_ref().unwrap();
        assert_eq!(detail.address.read(cx).value(), binary.url);
        assert!(
            detail
                .response
                .body
                .read(cx)
                .value()
                .contains("00 ff 0d 0a 80 2a")
        );
        view.run_api(window, cx);
        assert!(!view.api.execution.busy);
    });
    choose_menu(&h, cx, "api-response-headers-format", "Raw");
    h.update(cx, |view, window, cx| {
        assert!(window.find("api-received-headers-raw").visible());
        assert!(window.find("api-response-content").visible());
        assert!(
            view.api
                .displayed_response()
                .headers
                .read(cx)
                .value()
                .contains("application/octet-stream")
        );
    });
    h.click(cx, "api-response-download");
    h.click(cx, "api-action-confirm");
    let binary_path = h.directory.path().join("history-response.bin");
    h.save_to(cx, &binary_path);
    assert_eq!(std::fs::read(binary_path).unwrap(), binary.body.as_ref());
    h.click(cx, "api-modal-close");

    h.click(cx, ("api-history-open", 1usize));
    h.update(cx, |view, window, cx| {
        assert!(window.find("api-received-headers-pretty").visible());
        assert_eq!(
            view.api.displayed_response().body.read(cx).value().as_ref(),
            devkit::api::preview::pretty(echo)
        );
    });
    h.click(cx, "api-response-view-raw");
    h.click(cx, "api-response-copy");
    h.update(cx, |view, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(echo.text().as_str())
        );
        assert_eq!(view.api.response_display.view, "pretty");
    });
    h.click(cx, ("api-request-section", 1usize));
    h.click(cx, "api-toggle-raw-headers");
    h.update(cx, |view, window, cx| {
        assert!(window.find("api-raw-headers-editor").visible());
        assert!(
            view.api
                .history
                .detail
                .as_ref()
                .unwrap()
                .raw_headers
                .read(cx)
                .value()
                .contains("Authorization: Bearer synthetic-history")
        );
    });
    h.click(cx, ("api-request-section", 3usize));
    h.click(cx, "api-response-view-sent");
    h.update(cx, |_, window, _| {
        assert!(window.find(("api-history-assertion", 0usize)).visible());
        let sent = window.find("api-history-sent-headers");
        assert!(sent.visible());
        assert!(texts(window).iter().any(|cell| {
            cell.visible()
                && cell.path().starts_with(sent.path())
                && cell.text() == request.headers[0].value
        }));
        assert!(window.try_find(("api-sent-reuse", 0usize)).is_none());
        assert!(window.find("api-response-content").visible());
    });
    h.click(cx, "api-history-save-as");
    h.click(cx, "api-resource-dismiss");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 1)
    });
    h.click(cx, "api-history-save-as");
    name_resource(&h, cx, "第一次响应");
    h.click(cx, "api-resource-save");
    let saved_copy = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap()
        .api;
    let [original, copy] = saved_copy.requests.as_slice() else {
        panic!("save as should create one copy")
    };
    assert_eq!(original, &request);
    assert_ne!(copy.id, original.id);
    assert_eq!(copy.name, "第一次响应");
    assert_eq!(copy.url, request.url);
    assert_eq!(saved_copy.request_outputs[&copy.id].as_ref(), first_output);
    assert_eq!(history_entries(&store), history);
    assert_eq!(server.requests.lock().unwrap().len(), 2);
}

#[gpui_kit::test]
fn save_and_reopen_restores_raw_authorization_and_the_response_at_save(cx: &mut TestAppContext) {
    let server = api_server::Server::new();
    let mut h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    h.click(cx, ("api-request-section", 1usize));
    h.click(cx, "api-toggle-raw-headers");
    let authorization = "Bearer synthetic-snapshot";
    let raw = format!("Authorization:   {authorization}\nX-Snapshot:  save   ");
    h.update(cx, |view, window, cx| {
        let editor = view.api.editor.as_ref().unwrap();
        editor
            .url
            .update(cx, |s, cx| s.replace_all(server.url("/echo"), window, cx));
        editor
            .raw_headers
            .update(cx, |s, cx| s.replace_all(&raw, window, cx));
    });
    h.click(cx, ("api-request-section", 3usize));
    h.click(cx, "api-add-assertion");
    h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().assertions[0]
            .expected
            .update(cx, |s, cx| s.replace_all("200", window, cx));
    });
    h.click(cx, "api-send");
    let (id, saved_body) = h.update(cx, |view, _, _| {
        let request = view.api.request().unwrap();
        let response = &view.api.outputs.responses[&request.id];
        assert!(response.text().contains(authorization));
        assert!(view.api.outputs.verdicts[&request.id][0].passed);
        assert!(view.store.load().unwrap().api.request_outputs.is_empty());
        (request.id.clone(), response.body.clone())
    });
    h.click(cx, "api-save-request");
    h.update(cx, |view, window, cx| {
        let file = crate::ui::test_support::workspace_bytes_text(view.store.path());
        assert!(file.contains(authorization));
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all(server.url("/binary"), window, cx));
    });
    h.click(cx, "api-send");
    h.update(cx, |view, _, _| {
        assert_ne!(view.api.outputs.responses[&id].body, saved_body);
        assert_eq!(
            view.store.load().unwrap().api.request_outputs[&id]
                .response
                .as_ref()
                .unwrap()
                .body,
            saved_body
        );
    });
    h.click(cx, ("module", 0usize));
    h.click(cx, "api-action-confirm");

    h = h.reopen(cx);
    h.click(cx, ("module", 2usize));
    h.click(cx, ("api-request-section", 1usize));
    h.update(cx, |view, window, cx| {
        let request = view.api.request().unwrap();
        assert_eq!(request.url, server.url("/echo"));
        assert_eq!(request.headers[0].value, authorization);
        assert!(window.find("api-raw-headers-editor").visible());
        assert_eq!(
            view.api
                .editor
                .as_ref()
                .unwrap()
                .raw_headers
                .read(cx)
                .value()
                .as_ref(),
            raw
        );
        let response = &view.api.outputs.responses[&id];
        assert_eq!(response.status, 200);
        assert_eq!(response.body, saved_body);
        assert!(
            response
                .sent_headers
                .iter()
                .any(|f| f.name == "authorization" && f.value == authorization)
        );
        assert!(
            view.api
                .response_display
                .headers
                .read(cx)
                .value()
                .contains("application/json")
        );
        assert!(
            view.api
                .response_display
                .body
                .read(cx)
                .value()
                .contains(authorization)
        );
        assert!(view.api.outputs.verdicts[&id][0].passed);
    });
    assert_eq!(server.requests.lock().unwrap().len(), 2);
}

#[gpui_kit::test]
fn saved_request_edits_require_explicit_save_and_guard_leaving(cx: &mut TestAppContext) {
    use devkit::{api, workspace};
    let project = api::Container::default();
    let mut workspace = workspace::Workspace::default();
    workspace.api.requests = ["first", "second"]
        .map(|id| api::Request {
            id: id.into(),
            name: id.into(),
            parent: Some(project.id.clone()),
            url: format!("https://example.test/{id}"),
            ..api::Request::default()
        })
        .into();
    workspace.api.containers.push(project);
    let h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", 2usize));
    h.click(cx, "api-resource-first");
    let edit = |cx: &mut TestAppContext, value: &str| {
        h.update(cx, |view, window, cx| {
            view.api.editor.as_ref().unwrap().url.update(cx, |s, cx| {
                s.replace_all(format!("https://example.test/first?q={value}"), window, cx)
            });
        });
        h.settle(cx);
    };
    edit(cx, "saved");
    h.update(cx, |view, _, cx| {
        view.persist(cx);
        assert!(view.store.load().unwrap().api.requests[0].query.is_empty());
    });
    h.click(cx, "api-save-request");
    h.update(cx, |view, _, _| {
        let saved = view.store.load().unwrap();
        assert_eq!(saved.api.requests.len(), 2);
        assert_eq!(saved.api.requests[0].query[0].value, "saved");
    });

    edit(cx, "changed");
    h.click(cx, "api-resource-second");
    h.click(cx, "api-modal-close");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.request().unwrap().id, "first");
        assert_eq!(view.api.request().unwrap().query[0].value, "changed");
        assert_eq!(view.api.saved.requests[0].query[0].value, "saved");
    });
    h.click(cx, ("module", 0usize));
    h.click(cx, "api-modal-close");
    h.update(cx, |view, window, cx| {
        assert_eq!(view.workspace.module, workspace::Module::Http);
        assert!(!view.guard_api_close(window, cx));
    });
    h.settle(cx);
    h.click(cx, "api-modal-close");
    h.click(cx, "api-resource-second");
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.request().unwrap().id, "second")
    });
    h.click(cx, "api-resource-first");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.request().unwrap().query[0].value, "saved")
    });

    edit(cx, "reverted");
    edit(cx, "saved");
    h.click(cx, "api-resource-second");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.request().unwrap().id, "second");
        assert!(!view.api_modal_open());
    });
    h.click(cx, "api-resource-first");
    edit(cx, "saved-on-leave");
    h.click(cx, "api-resource-second");
    let blocked = h.directory.path().join("blocked");
    std::fs::write(&blocked, b"file blocks directory").unwrap();
    h.update(cx, |view, _, _| {
        view.store = workspace::Store::at(blocked.join("workspace.sqlite3"))
    });
    h.click(cx, "api-close-save");
    h.update(cx, |view, _, _| {
        assert!(view.api_modal_open());
        assert!(view.api.error);
        assert_eq!(view.api.request().unwrap().query[0].value, "saved-on-leave");
        view.store = workspace::Store::at(h.directory.path().join("workspace.sqlite3"));
    });
    h.click(cx, "api-close-save");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.request().unwrap().id, "second");
        assert_eq!(
            view.store.load().unwrap().api.requests[0].query[0].value,
            "saved-on-leave"
        );
    });
}

#[gpui_kit::test]
fn api_split_positions_survive_reopening_the_workspace(cx: &mut TestAppContext) {
    use devkit::{api, workspace::Workspace};

    let project = api::Container::default();
    let request = api::Request {
        parent: Some(project.id.clone()),
        url: "https://example.test/".into(),
        ..api::Request::default()
    };
    let mut workspace = Workspace::default();
    workspace.api.active_request = Some(request.id.clone());
    workspace.api.open_tabs.push(request.id.clone());
    workspace.api.containers.push(project);
    workspace.api.requests.push(request);
    let mut h = Harness::with_workspace(cx, workspace);
    let large = size(px(1440.), px(940.));
    let small = size(px(1050.), px(700.));
    cx.simulate_window_resize(h.window.into(), large);
    h.click(cx, ("module", 2usize));
    cx.update_window(h.window.into(), |_, window, cx| {
        let split = window.find("api-request-response").bounds();
        let response = window.find("api-response-panel").bounds();
        let x = response.center().x;
        assert_eq!(response.top() - split.top(), px(240.));
        window.drag(
            point(x, response.top()),
            point(x, split.top() + px(480.)),
            cx,
        );
        window.render_frame(cx);

        let headers = window.find("api-response-headers-panel").bounds();
        let y = headers.center().y;
        assert_eq!(headers.size.width, px(496.));
        window.drag(
            point(headers.right(), y),
            point(headers.left() + px(680.), y),
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    let saved = h.update(cx, |view, _, _| view.store.load().unwrap());
    assert_eq!(saved.api.request_pane_height, Some(480.));
    assert_eq!(saved.api.response_headers_width, Some(680.));

    for dimensions in [large, small] {
        h = h.reopen(cx);
        cx.simulate_window_resize(h.window.into(), dimensions);
        h.click(cx, ("module", 2usize));
        h.settle(cx);
        cx.update_window(h.window.into(), |_, window, _| {
            let split = window.find("api-request-response").bounds();
            let response = window.find("api-response-panel").bounds();
            let headers = window.find("api-response-headers-panel").bounds();
            let body = window.find("api-response-body-panel").bounds();
            let height = px(480.).min(split.size.height - px(160.));
            let width = px(680.).min(response.size.width - px(250.));
            assert_eq!(response.top() - split.top(), height);
            assert_eq!(headers.size.width, width);
            assert!(response.bottom() <= split.bottom());
            assert!(body.right() <= response.right());
        })
        .unwrap();
        h.update(cx, |view, _, _| {
            let restored = view.store.load().unwrap();
            assert_eq!(
                restored.api.request_pane_height,
                saved.api.request_pane_height
            );
            assert_eq!(
                restored.api.response_headers_width,
                saved.api.response_headers_width
            );
        });
    }
}

#[gpui_kit::test]
fn api_request_section_controls_align_across_modes(cx: &mut TestAppContext) {
    use devkit::api::{BodyKind, Response};
    use gpui_kit::ElementId;

    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    h.click(cx, ("api-request-section", 0usize));
    h.click(cx, "api-add-query");
    h.click(cx, ("api-name-encoded", 0usize));
    h.click(cx, ("api-value-encoded", 0usize));
    h.update(cx, |view, _, _| {
        let query = &view.api.request().unwrap().query[0];
        assert!(query.name_encoded && query.value_encoded);
    });
    h.click(cx, ("api-request-section", 1usize));
    h.click(cx, "api-add-headers");
    h.update(cx, |view, window, cx| {
        let header = &view.api.editor.as_ref().unwrap().headers[0];
        header
            .name
            .update(cx, |input, cx| input.set_value("Accept", window, cx));
        header.input.update(cx, |input, cx| {
            input.set_value("application/json", window, cx)
        });
    });
    h.click(cx, ("api-request-section", 3usize));
    h.click(cx, "api-add-assertion");
    h.update(cx, |view, _, cx| {
        let id = view.api.request().unwrap().id.clone();
        view.api.outputs.responses.insert(
            id,
            Response {
                status: 200,
                ..Response::default()
            },
        );
        view.api_actions().revalidate(cx);
    });

    let check_row = |cx: &mut TestAppContext, ids: &[ElementId]| {
        h.update(cx, |_, window, _| {
            let cells = ids
                .iter()
                .map(|id| window.find(id.clone()))
                .collect::<Vec<_>>();
            assert!(cells.iter().all(|cell| cell.visible()));
            let y = cells[0].bounds().center().y;
            for pair in cells.windows(2) {
                let left = pair[0].bounds();
                let right = pair[1].bounds();
                assert!(left.right() <= right.left(), "controls overlap: {ids:?}");
                assert!(
                    (right.center().y - y).abs() <= px(1.),
                    "controls are misaligned: {ids:?}"
                );
            }
        });
    };
    let check_toolbar = |cx: &mut TestAppContext, action: &str| {
        h.update(cx, |_, window, _| {
            let nav = window.find("api-request-sections").bounds();
            let toolbar = window.find("api-request-section-toolbar").bounds();
            let button = window
                .within("api-request-section-toolbar")
                .find(action.to_owned())
                .bounds();
            assert_eq!(toolbar.top(), nav.bottom(), "{action}");
            assert_eq!(toolbar.size.height, px(44.));
            assert!((button.center().y - toolbar.center().y).abs() <= px(1.));
            assert!((toolbar.right() - button.right() - window.rem_size()).abs() <= px(1.));
        });
    };
    let check_columns = |cx: &mut TestAppContext, name: &str, value: &str| {
        h.update(cx, |_, window, _| {
            for (index, input) in [name, value].into_iter().enumerate() {
                assert_eq!(
                    window.find(("api-field-column", index)).bounds().left(),
                    window.find(input.to_owned()).bounds().left()
                );
            }
        });
    };

    for dimensions in [size(px(1050.), px(700.)), size(px(1440.), px(940.))] {
        cx.simulate_window_resize(h.window.into(), dimensions);
        h.click(cx, ("api-request-section", 0usize));
        check_toolbar(cx, "api-add-query");
        check_columns(cx, "api-row-name-query-0", "api-row-value-query-0");
        check_row(
            cx,
            &[
                "api-query-enabled-0".into(),
                "api-row-name-query-0".into(),
                ("api-name-encoded", 0usize).into(),
                "api-row-value-query-0".into(),
                ("api-value-encoded", 0usize).into(),
                "api-query-delete-0".into(),
            ],
        );

        h.click(cx, ("api-request-section", 1usize));
        check_toolbar(cx, "api-toggle-raw-headers");
        check_columns(cx, "api-row-name-headers-0", "api-row-value-headers-0");
        check_row(
            cx,
            &[
                "api-headers-enabled-0".into(),
                "api-row-name-headers-0".into(),
                "api-row-value-headers-0".into(),
                "api-headers-delete-0".into(),
            ],
        );
        h.click(cx, "api-toggle-raw-headers");
        check_toolbar(cx, "api-toggle-raw-headers");
        h.update(cx, |_, window, _| {
            assert!(window.find("api-raw-headers-editor").visible())
        });
        h.click(cx, "api-toggle-raw-headers");

        h.click(cx, ("api-request-section", 2usize));
        for (kind, content) in [
            (BodyKind::None, "api-empty-body"),
            (BodyKind::Json, "api-body-editor"),
            (BodyKind::Urlencoded, "api-rows-form"),
            (BodyKind::Multipart, "api-rows-form"),
            (BodyKind::Binary, "api-binary-body"),
        ] {
            h.update(cx, |view, window, cx| {
                let editor = view.api.editor.as_ref().unwrap();
                let id = editor.id.clone();
                editor.body_kind.update(cx, |state, cx| {
                    state.set_selected_value(&kind.label().into(), window, cx)
                });
                view.api_actions()
                    .changed(super::Change::Request(id, false), window, cx);
            });
            h.settle(cx);
            let form = matches!(kind, BodyKind::Urlencoded | BodyKind::Multipart);
            if form {
                check_toolbar(cx, "api-add-form");
            } else if kind == BodyKind::Json {
                check_toolbar(cx, "api-body-copy");
            }
            h.update(cx, |_, window, _| {
                assert!(window.find(content).visible());
                assert!(window.try_find("api-body-private").is_none());
                assert_eq!(
                    window.try_find("api-body-copy").is_some(),
                    kind == BodyKind::Json
                );
                assert_eq!(
                    window.try_find("api-format-body").is_some(),
                    kind == BodyKind::Json
                );
            });
            if kind == BodyKind::Multipart {
                if h.update(cx, |view, _, _| {
                    view.api.editor.as_ref().unwrap().form.is_empty()
                }) {
                    h.click(cx, "api-add-form");
                    h.click(cx, ("api-form-file", 0usize));
                }
                check_columns(cx, "api-row-name-form-0", "api-row-value-form-0");
                check_row(
                    cx,
                    &[
                        ("api-form-pick", 0usize).into(),
                        ("api-form-filename", 0usize).into(),
                        ("api-form-content-type", 0usize).into(),
                    ],
                );
            }
        }

        h.click(cx, ("api-request-section", 3usize));
        check_toolbar(cx, "api-add-assertion");
        check_row(
            cx,
            &[
                ("api-assert-enabled", 0usize).into(),
                ("api-assert-target", 0usize).into(),
                ("api-assert-operator", 0usize).into(),
                ("api-assert-selector", 0usize).into(),
                ("api-assert-expected", 0usize).into(),
                ("api-assert-delete", 0usize).into(),
            ],
        );
        check_row(
            cx,
            &[
                ("api-actual-copy", 0usize).into(),
                ("api-actual-use", 0usize).into(),
            ],
        );
    }
    h.click(cx, ("api-actual-use", 0usize));
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.request().unwrap().assertions[0].expected, "200")
    });
}

#[gpui_kit::test]
fn api_layout_keeps_forms_compact_and_fields_usable_at_supported_window_sizes(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    h.click(cx, ("api-request-section", 0usize));
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("api-rows-empty-query").visible());
        assert!(window.find("api-add-query").visible());
    })
    .unwrap();
    h.click(cx, "api-add-query");
    cx.update_window(h.window.into(), |_, window, _| {
        let add = window.find("api-add-query").bounds();
        let encoded = window.find(("api-value-encoded", 0usize)).bounds();
        assert!(add.bottom() <= encoded.top());
        assert!(add.right() > window.find("api-row-value-query-0").bounds().right());
    })
    .unwrap();
    h.click(cx, ("api-request-section", 1usize));
    h.click(cx, "api-add-headers");
    cx.update_window(h.window.into(), |_, window, _| {
        for (index, label) in ["Params", "Headers", "Body", "断言"]
            .into_iter()
            .enumerate()
        {
            let tab = window.find(("api-request-section", index));
            assert_eq!(tab.label(), Some(label));
        }
        assert!(window.try_find(("api-request-section", 4usize)).is_none());
        assert!(window.try_find("api-headers-expr-0").is_none());
        assert!(window.try_find("api-headers-secret-0").is_none());
        assert!(window.find("api-headers-delete-0").visible());
    })
    .unwrap();
    h.click(cx, ("api-request-section", 0usize));
    let project = h.update(cx, |view, _, _| view.api.project_parent().unwrap());
    h.update(cx, |view, window, cx| {
        view.api
            .saved
            .containers
            .extend((0..12).map(|i| devkit::api::Container {
                id: format!("layout-project-{i:02}"),
                name: format!("参考项目 {i:02}"),
                ..devkit::api::Container::default()
            }));
        view.api
            .saved
            .requests
            .extend((0..10).map(|i| devkit::api::Request {
                name: format!("参考请求 {i}"),
                parent: Some(project.clone()),
                ..devkit::api::Request::default()
            }));
        let id = view.api.saved.active_request.clone().unwrap();
        view.api.outputs.responses.insert(
            id,
            devkit::api::Response {
                status: 200,
                body: br#"{"id":42}"#.as_slice().into(),
                ..devkit::api::Response::default()
            },
        );
        view.api_actions().refresh_output(window, cx);
        view.api.saved.environments.push(devkit::api::Environment {
            id: "layout-env".into(),
            name: "布局验证".into(),
            variables: vec![devkit::api::Field::new("base", "http://example.test")],
        });
        view.api.saved.active_environment = Some("layout-env".into());
    });
    for dimensions in [size(px(1050.), px(700.)), size(px(1440.), px(940.))] {
        cx.simulate_window_resize(h.window.into(), dimensions);
        for _ in 0..2 {
            h.update(cx, |view, _, _| {
                view.api.message = "执行完成：1/1 通过".into()
            });
            h.settle(cx);
            cx.update_window(h.window.into(), |_, window, _| {
                assert_eq!(
                    window.find("api-sidebar-header").bounds().bottom(),
                    window.find("api-project-bar").bounds().bottom()
                );
                let name = window.find("api-request-name").bounds();
                let url = window.find("api-request-url").bounds();
                let send = window.find("api-send").bounds();
                let save = window.find("api-save-request").bounds();
                let method = window.find("api-request-method").bounds();
                let save_arrow = window.within("api-request-more").find("popup").bounds();
                let send_arrow = window.within("api-send-more").find("popup").bounds();
                assert_eq!(name.left(), method.left());
                assert_eq!(name.right(), url.right());
                assert!(url.size.width >= px(280.));
                assert_eq!(send.size.height, url.size.height);
                assert_eq!(save.left(), send.left());
                assert_eq!(save_arrow.left(), send_arrow.left());
                assert_eq!(save_arrow.right(), send_arrow.right());
                assert_eq!(save_arrow.size, send_arrow.size);
                assert_eq!(save.right(), save_arrow.left());
                assert_eq!(send.right(), send_arrow.left());
                assert_eq!(save.size, send.size);
                assert_eq!(save.top(), name.top());
                assert_eq!(save.size.height, name.size.height);
                assert!(save.left() >= name.right() && save.left() <= name.right() + px(12.));
                assert!(send.left() >= url.right() && send.left() <= url.right() + px(12.));
                assert!(window.try_find("api-request-tabs").is_none());
                assert!(window.try_find("api-url-expression").is_none());
                assert!(window.try_find("api-cancel").is_none());
                let key = window.find("api-row-name-query-0").bounds();
                let value = window.find("api-row-value-query-0").bounds();
                let delete = window.find("api-query-delete-0").bounds();
                let fields = window.find("api-rows-query").bounds();
                assert!(key.size.width >= px(120.) && value.size.width >= px(120.));
                assert!(key.right() <= value.left() && value.right() <= delete.left());
                assert!(delete.right() <= fields.right());
            })
            .unwrap();
            for section in [2usize, 1, 3, 0] {
                h.click(cx, ("api-request-section", section));
                cx.update_window(h.window.into(), |_, window, _| {
                    let response = window.find("api-response-panel").bounds();
                    let content = window.find("api-response-content").bounds();
                    let message = window.find("api-workspace-message").bounds();
                    assert!(response.size.height >= px(160.));
                    assert!(
                        content.size.height >= px(80.),
                        "response squeezed by section {section}: {content:?}"
                    );
                    assert!(
                        content.bottom() <= message.top(),
                        "response overlaps status: {content:?} / {message:?}"
                    );
                })
                .unwrap();
            }
            h.click(cx, ("api-request-section", 0usize));
            choose_menu(&h, cx, "api-repository-more", "新建项目");
            h.update(cx, |view, _, cx| {
                assert!(
                    view.api
                        .resource
                        .as_ref()
                        .unwrap()
                        .name
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .value()
                        .is_empty()
                )
            });
            assert_dialog_controls(
                &h,
                cx,
                &[
                    "api-resource-name",
                    "api-resource-dismiss",
                    "api-resource-save",
                ],
                210.,
            );
            cx.update_window(h.window.into(), |_, window, _| {
                assert!(window.try_find("api-resource-description").is_none());
            })
            .unwrap();
            choose_menu(
                &h,
                cx,
                gpui_kit::SharedString::from(format!("api-resource-more-{project}")),
                "删除",
            );
            assert_dialog_controls(&h, cx, &["api-action-cancel", "api-action-confirm"], 210.);
            h.click(cx, "api-action-cancel");
            for (index, controls, height) in [
                (
                    2,
                    vec!["api-env-name", "api-env-save", "api-add-environment"],
                    400.,
                ),
                (
                    3,
                    vec![
                        "api-import-type",
                        "api-import-local",
                        "api-import-online",
                        "api-import-file",
                        "api-import-apply",
                        "api-collection-cancel",
                    ],
                    420.,
                ),
                (
                    4,
                    vec![
                        "api-export-format",
                        "api-export-toggle-all",
                        "api-export-projects",
                        "api-export-selected",
                        "api-collection-cancel",
                    ],
                    490.,
                ),
            ] {
                page(&h, cx, index);
                if index == 3 {
                    h.update(cx, |_, window, _| {
                        assert_eq!(
                            window.find("api-import-type").label(),
                            Some("请选择导入类型")
                        );
                        assert_eq!(window.find("api-import-local").disabled(), Some(true));
                        assert_eq!(window.find("api-import-apply").disabled(), Some(true));
                        assert!(window.try_find("api-import-report").is_none());
                    });
                    h.click(cx, "api-import-type");
                    cx.update_window(h.window.into(), |_, window, _| {
                        assert_format_menu_aligned(window, "api-import-type");
                        let menu = window.within("popup-menu");
                        for format in CollectionFormat::ALL {
                            assert!(menu.find_by_label(format.label()).visible());
                        }
                    })
                    .unwrap();
                    click_menu_item(&h, cx, CollectionFormat::Talend.label());
                    h.click(cx, "api-import-type");
                    cx.update_window(h.window.into(), |_, window, cx| {
                        assert_format_menu_aligned(window, "api-import-type");
                        assert_eq!(
                            window.find("api-import-type").label(),
                            Some("Talend API Tester v6")
                        );
                        window.press("escape", cx);
                    })
                    .unwrap();
                    h.settle(cx);
                    h.click(cx, "api-import-local");
                    h.update(cx, |_, window, _| {
                        let format = window.find("api-import-type").bounds();
                        let source = window.find("api-import-local").bounds();
                        let file = window.find("api-import-file").bounds();
                        let submit = window.find("api-import-apply").bounds();
                        assert!(format.bottom() <= source.top() && source.bottom() <= file.top());
                        assert!(file.bottom() <= submit.top());
                        assert!(window.try_find("api-import-url").is_none());
                    });
                    h.click(cx, "api-import-online");
                    h.update(cx, |_, window, _| {
                        let url = window.find("api-import-url");
                        assert!(url.visible());
                        assert!(
                            url.bounds().bottom()
                                <= window.find("api-import-replace").bounds().top()
                        );
                        assert!(window.try_find("api-import-file").is_none());
                    });
                    h.click(cx, "api-import-local");
                }
                if matches!(index, 3 | 4) {
                    h.update(cx, |_, window, _| {
                        let body = window.find("api-collection-body").bounds();
                        let footer = window.find("api-collection-footer").bounds();
                        assert_eq!(body.bottom(), footer.top());
                        assert!(footer.bottom() <= window.find("api-modal").bounds().bottom());
                    });
                }
                if index == 4 {
                    let (list, footer) = cx
                        .update_window(h.window.into(), |_, window, cx| {
                            let list = window.find("api-export-projects").bounds();
                            let footer = window.find("api-collection-footer").bounds();
                            let first =
                                window.find("api-export-project-layout-project-00").bounds();
                            let last = window.find("api-export-project-layout-project-11").bounds();
                            assert!(first.top() >= list.top() && first.bottom() <= list.bottom());
                            assert!(last.bottom() > list.bottom());
                            window.scroll(
                                "api-export-projects",
                                gpui_kit::ScrollDelta::Lines(point(0., -50.)),
                                cx,
                            );
                            (list, footer)
                        })
                        .unwrap();
                    h.settle(cx);
                    h.update(cx, |_, window, _| {
                        let last = window.find("api-export-project-layout-project-11").bounds();
                        assert!(last.top() >= list.top() && last.bottom() <= list.bottom());
                        assert_eq!(window.find("api-collection-footer").bounds(), footer);
                    });
                }
                if index == 2 {
                    h.update(cx, |view, _, _| {
                        assert_eq!(view.api.environment.as_ref().unwrap().id, "layout-env")
                    });
                    cx.update_window(h.window.into(), |_, window, _| {
                        let content = window.find("api-modal-content").bounds();
                        let detail = window.find("api-environment-detail").bounds();
                        let footer = window.find("api-environment-footer").bounds();
                        let rows = window.find("api-rows-environment").bounds();
                        assert!(window.try_find("api-env-delete").is_none());
                        let save = window.find("api-env-save").bounds();
                        assert!(window.try_find("api-environment-list").is_none());
                        assert!(window.try_find("api-env-new").is_none());
                        assert!(window.try_find(("api-env-edit", 0usize)).is_none());
                        assert_eq!(detail.left(), content.left());
                        assert_eq!(detail.right(), content.right());
                        assert!(detail.size.width >= px(500.));
                        assert!(window.try_find("api-env-copy").is_none());
                        assert!(footer.top() >= rows.bottom());
                        assert_eq!(footer.bottom(), detail.bottom());
                        assert!(save.top() >= footer.top() && save.bottom() <= footer.bottom());
                    })
                    .unwrap();
                }
                assert_dialog_controls(&h, cx, &controls, height);
            }
            h.click(cx, "api-modal-close");
            cx.update_window(h.window.into(), |_, window, cx| {
                window.press("ctrl-shift-l", cx)
            })
            .unwrap();
            h.settle(cx);
        }
    }
}

#[gpui_kit::test]
fn api_preferences_save_defaults_without_reopening_the_active_request(cx: &mut TestAppContext) {
    use crate::ui::SettingsCategory;
    use devkit::workspace::Module;
    use gpui_kit::ScrollDelta;

    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", Module::Http as usize));
    new_request(&h, cx);
    let (id, editor) = h.update(cx, |view, _, _| {
        let editor = view.api.editor.as_ref().unwrap();
        (editor.id.clone(), editor.url.clone())
    });

    choose_menu(&h, cx, "api-send-more", "跟随重定向");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(650.)));
    h.click(cx, ("module", Module::Settings as usize));
    cx.update_window(h.window.into(), |_, window, cx| {
        let pane = ("settings-content", SettingsCategory::Preferences as usize);
        let viewport = window.find(pane).bounds();
        let api = window.find("api-settings-form").bounds();
        window.scroll(
            pane,
            ScrollDelta::Pixels(point(px(0.), viewport.top() + px(12.) - api.top())),
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, window, _| {
        assert_eq!(view.workspace.module, Module::Settings);
        assert!(matches!(
            view.settings.category,
            crate::ui::SettingsCategory::Preferences
        ));
        let viewport = window
            .find(("settings-content", view.settings.category as usize))
            .bounds();
        let api = window.find("api-settings-form").bounds();
        assert!(view.settings.preferences_scroll.offset().y < px(0.));
        assert!(api.top() >= viewport.top() - px(1.) && api.top() < viewport.bottom());
        assert!(window.find("api-setting-save").bounds().bottom() <= viewport.bottom());
        let response_view = window.within("api-settings-form").find("api-setting-view");
        assert_eq!(response_view.label(), Some("默认响应视图"));
        assert_eq!(response_view.value(), Some("Pretty"));
        assert!(window.try_find("api-setting-redirects").is_none());
        assert!(response_view.bounds().bottom() < window.find("api-setting-save").bounds().top());
        assert!(window.try_find("api-modal-backdrop").is_none());
    });
    h.update(cx, |view, window, cx| {
        view.api.setting_methods.update(cx, |state, cx| {
            state.set_value("post, report", window, cx);
        });
        view.api.setting_timeout.update(cx, |state, cx| {
            state.set_value("0", window, cx);
        });
    });
    h.click(cx, "api-setting-save");
    h.update(cx, |view, window, _| {
        assert_eq!(view.store.load().unwrap().api.settings.timeout_ms, 30_000);
        assert_eq!(
            window.find("api-settings-feedback").label(),
            Some("超时必须大于零")
        );
    });
    h.update(cx, |view, window, cx| {
        view.api.setting_timeout.update(cx, |state, cx| {
            state.set_value("1500", window, cx);
        });
    });
    h.click(cx, "api-setting-save");
    h.select(cx, "api-setting-view", 2);
    h.update(cx, |view, window, _| {
        let settings = view.store.load().unwrap().api.settings;
        assert_eq!(settings.timeout_ms, 1500);
        assert_eq!(settings.methods, ["POST", "REPORT"]);
        assert!(settings.follow_redirects);
        assert_eq!(settings.response_view, "preview");
        assert_eq!(
            view.api
                .response_display
                .visible_view(None, view.api.execution.batch_run),
            "pretty"
        );
        assert_eq!(view.workspace.module, Module::Settings);
        assert_eq!(
            window.find("api-settings-feedback").label(),
            Some("API 设置已保存")
        );
    });
    h.click(cx, ("module", Module::Http as usize));
    h.update(cx, |view, window, cx| {
        let request_editor = view.api.editor.as_ref().unwrap();
        assert_eq!(request_editor.id, id);
        assert_eq!(request_editor.url, editor);
        assert!(
            view.api
                .saved
                .requests
                .iter()
                .any(|request| request.id == id)
        );
        assert!(window.find("api-request-url").visible());
        let method = &request_editor.method;
        assert_eq!(method.read(cx).selected_value(), Some(&"GET".into()));
        method.update(cx, |state, cx| {
            state.set_selected_value(&"REPORT".into(), window, cx);
        });
        assert_eq!(method.read(cx).selected_value(), Some(&"REPORT".into()));
        request_editor.url.update(cx, |state, cx| {
            state.replace_all("https://example.test/draft", window, cx)
        });
    });
    h.click(cx, ("module", Module::Settings as usize));
    h.click(cx, "api-modal-close");
    h.update(cx, |view, _, _| {
        assert_eq!(view.workspace.module, Module::Http);
        assert_eq!(
            view.api.request().unwrap().url,
            "https://example.test/draft"
        );
    });
    h.click(cx, ("module", Module::Settings as usize));
    h.click(cx, "api-close-save");
    h.update(cx, |_, window, _| {
        let response_view = window.find("api-setting-view");
        assert_eq!(response_view.expanded(), Some(false));
        assert_eq!(response_view.value(), Some("Preview（图片 / HTML）"));
    });
}

#[gpui_kit::test]
fn finishing_api_preferences_save_does_not_show_feedback_on_shortcuts(cx: &mut TestAppContext) {
    use crate::ui::SettingsCategory;
    use devkit::workspace::Module;

    let h = Harness::with_workspace(cx, Default::default());
    h.click(cx, ("module", Module::Settings as usize));
    h.update(cx, |view, window, cx| {
        let mut settings = view.api.saved.settings.clone();
        settings.timeout_ms = 1500;
        view.save_api_settings(settings, window, cx);
        // Switch before the asynchronous save can dispatch its completion.
        view.settings.category = SettingsCategory::Shortcuts;
    });
    h.settle(cx);
    h.update(cx, |view, window, _| {
        assert_eq!(view.store.load().unwrap().api.settings.timeout_ms, 1500);
        assert!(window.find("settings-workbench-shortcuts").visible());
        assert!(window.try_find("shortcut-feedback").is_none());
    });
}

#[gpui_kit::test]
fn api_default_response_view_keeps_saved_selection_on_write_failure(cx: &mut TestAppContext) {
    use crate::ui::{SettingsCategory, Workspace};
    use devkit::workspace::{Module, Store};
    use gpui_kit::ScrollDelta;

    let mut workspace = Workspace::default();
    workspace.api.settings.response_view = "raw".into();
    let h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", Module::Settings as usize));
    cx.update_window(h.window.into(), |_, window, cx| {
        window.scroll(
            ("settings-content", SettingsCategory::Preferences as usize),
            ScrollDelta::Lines(point(0., -60.)),
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    let blocked = h.directory.path().join("blocked");
    std::fs::write(&blocked, b"file blocks directory").unwrap();
    h.update(cx, |view, window, _| {
        assert_eq!(window.find("api-setting-view").value(), Some("Raw"));
        view.store = Store::at(blocked.join("workspace.sqlite3"));
    });
    h.select(cx, "api-setting-view", 1);
    h.update(cx, |view, window, _| {
        assert_eq!(window.find("api-setting-view").value(), Some("Raw"));
        assert!(
            window
                .find("api-settings-feedback")
                .label()
                .unwrap()
                .contains("保存 API 设置失败")
        );
        assert_eq!(view.api.response_display.view, "raw");
        view.store = Store::at(h.directory.path().join("workspace.sqlite3"));
        assert_eq!(view.store.load().unwrap().api.settings.response_view, "raw");
    });
}
