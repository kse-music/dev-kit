use super::Page;
use crate::ui::Tool;
use crate::ui::tests::Harness;
use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};
#[allow(dead_code)]
#[path = "../../tests/support/api_server.rs"]
mod api_server;

#[gpui_kit::test]
fn api_compact_layout_keeps_navigation_and_primary_actions_reachable(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 2usize));
    cx.update_window(h.window.into(), |_, window, _| {
        let sidebar = window.find(("module-explorer", 2usize)).bounds();
        for i in 0..7usize {
            let entry = window.find(("api-page", i));
            assert!(entry.visible());
            let bounds = entry.bounds();
            assert!(bounds.left() >= sidebar.left() && bounds.right() <= sidebar.right());
            assert!(bounds.top() >= sidebar.top() && bounds.bottom() <= sidebar.bottom());
        }
        assert_eq!(
            window.find(("api-page", 0usize)).bounds().top(),
            window.find(("api-page", 2usize)).bounds().top()
        );
    })
    .unwrap();
    h.click(cx, "api-empty-import");
    h.update(cx, |view, _, _| assert!(view.api.page == Page::Import));
    h.click(cx, ("api-page", 0usize));
    h.click(cx, "api-empty-new-request");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 1)
    });
    cx.update_window(h.window.into(), |_, window, _| {
        let workspace = window.find(("module-workspace", 2usize)).bounds();
        for id in [
            "api-send",
            "api-save-request",
            "api-response-copy",
            "api-response-download",
        ] {
            let action = window.find(id);
            assert!(action.visible(), "{id} must remain visible");
            let bounds = action.bounds();
            assert!(
                bounds.left() >= workspace.left() && bounds.right() <= workspace.right(),
                "{id} is clipped horizontally"
            );
            assert!(
                bounds.top() >= workspace.top() && bounds.bottom() <= workspace.bottom(),
                "{id} is clipped vertically"
            );
        }
        assert!(
            window.find("api-response-copy").bounds().bottom()
                <= window.find(("api-response-view", 0usize)).bounds().top()
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn api_editing_import_and_environment_are_isolated(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "{\"kept\":true}");
    h.click(cx, ("module", 2usize));
    h.click(cx, "api-new-request");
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
        view.api_add_row("query", window, cx);
        assert_eq!(view.api.editor.as_ref().unwrap().query.len(), 3);
        view.api.page = Page::Environments;
    });
    h.click(cx, "api-env-new");
    h.click(cx, "api-add-environment");
    h.update(cx, |view, window, cx| {
        let row = &view.api.environment.as_ref().unwrap().rows[0];
        row.name
            .update(cx, |s, cx| s.replace_all("token", window, cx));
        row.input
            .update(cx, |s, cx| s.replace_all("SESSION_SECRET_123", window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        view.persist(cx);
        let saved = std::fs::read_to_string(view.store.path()).unwrap();
        assert!(!saved.contains("SESSION_SECRET_123"));
        assert_eq!(view.workspace.tabs[0].input, "{\"kept\":true}");
        assert_eq!(view.workspace.version, 3);
    });
    h.click(cx, ("api-page", 3usize));
    h.update(cx,|view,window,cx|view.api.source.update(cx,|s,cx|s.replace_all(r#"{"info":{"name":"Imported"},"item":[{"name":"Get","request":{"method":"GET","url":"http://127.0.0.1/example"}}]}"#,window,cx)));
    h.settle(cx);
    h.click(cx, "api-import-preview");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 1);
        assert_eq!(view.api.import.as_ref().unwrap().api.requests.len(), 1);
    });
    h.click(cx, "api-import-apply");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 2);
        assert!(!view.api.busy);
    });
    h.click(cx, ("module", 0usize));
    h.update(cx, |view, _, cx| {
        assert_eq!(view.tabs[0].input.read(cx).value(), "{\"kept\":true}")
    });
}
#[gpui_kit::test]
fn api_file_dialogs_response_previews_and_resource_forms(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    h.click(cx, "api-new-request");
    let file = h.directory.path().join("api.json");
    std::fs::write(&file, include_str!("../../tests/fixtures/api/talend.json")).unwrap();
    h.click(cx, ("api-page", 3usize));
    h.click(cx, "api-import-file");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![file.clone()]));
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.import.as_ref().unwrap().api.requests.len(), 1)
    });
    h.click(cx, "api-import-apply");
    h.click(cx, ("api-page", 4usize));
    h.click(cx, "api-export-all");
    assert!(cx.did_prompt_for_new_path());
    let exported = h.directory.path().join("exported.json");
    cx.simulate_new_path_selection(|_| Some(exported.clone()));
    h.settle(cx);
    assert_eq!(
        devkit::api::exchange::import(&std::fs::read_to_string(exported).unwrap())
            .unwrap()
            .api
            .requests
            .len(),
        2
    );
    h.click(cx, ("api-new-container", 2usize));
    h.update(cx, |view, window, cx| {
        view.api
            .resource
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.set_value("Scenario", window, cx))
    });
    h.click(cx, "api-resource-save");
    let scenario = h.update(cx, |view, _, _| {
        view.api
            .saved
            .containers
            .iter()
            .find(|c| c.name == "Scenario")
            .unwrap()
            .id
            .clone()
    });
    h.update(cx, |view, window, cx| {
        let request = view.api.saved.requests[0].id.clone();
        view.api
            .saved
            .move_resource(&request, Some(scenario.clone()))
            .unwrap();
        view.api_resource_form(
            Some(scenario.clone()),
            devkit::api::ContainerKind::Scenario,
            window,
            cx,
        );
    });
    h.settle(cx);
    h.click(cx, "api-container-copy");
    h.update(cx, |view, _, _| {
        assert!(
            view.api
                .saved
                .containers
                .iter()
                .any(|c| c.name == "Scenario 副本")
        )
    });
    h.click(cx, "api-resource-dismiss");
    let bytes = vec![0, 255, 128, 42];
    h.update(cx, |view, window, cx| {
        let id = view.api.saved.active_request.clone().unwrap();
        view.api.responses.insert(
            id,
            devkit::api::Response {
                status: 200,
                url: "http://example.test/image".into(),
                headers: vec![("content-type".into(), "application/octet-stream".into())],
                body: bytes.clone(),
                ..devkit::api::Response::default()
            },
        );
        view.api_refresh_output(window, cx);
    });
    h.settle(cx);
    h.click(cx, "api-response-download");
    let download = h.directory.path().join("response.bin");
    cx.simulate_new_path_selection(|_| Some(download.clone()));
    h.settle(cx);
    assert_eq!(std::fs::read(download).unwrap(), bytes);
    h.click(cx, "api-response-to-request");
    h.update(cx, |view, _, _| {
        let request = view.api.request().unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.body.kind, devkit::api::BodyKind::Binary);
        assert_eq!(
            std::fs::read(request.body.path.as_ref().unwrap()).unwrap(),
            bytes
        );
    });
    for i in 0..7usize {
        h.click(cx, ("api-page", i));
    }
}
#[gpui_kit::test]
fn api_sends_through_production_handlers_and_keeps_cancelled_results_out(cx: &mut TestAppContext) {
    let server = api_server::Server::new();
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    h.click(cx, "api-new-request");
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
        assert_eq!(view.api.responses.len(), 1);
        assert_eq!(view.api.saved.history.len(), 1);
        assert!(!view.api.error, "{}", view.api.message);
    });
    h.click(cx, ("api-response-view", 3usize));
    h.click(cx, ("api-html-form", 0usize));
    h.update(cx, |view, _, _| {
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
        assert!(view.api.busy);
        view.api
            .editor
            .as_ref()
            .unwrap()
            .url
            .update(cx, |s, cx| s.replace_all(server.url("/echo"), window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(!view.api.busy);
        assert!(view.api.request().unwrap().url.ends_with("/echo"));
        assert_eq!(view.api.saved.history.len(), 1);
    });
}
#[gpui_kit::test]
fn renaming_in_the_request_editor_updates_dependent_paths(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    h.update(cx, |view, window, cx| {
        let first = devkit::api::Request {
            name: "Create".into(),
            url: "https://example.test/create".into(),
            ..devkit::api::Request::default()
        };
        let dependent = devkit::api::Request {
            name: "Get".into(),
            url: "https://example.test/${\"Create\".\"response\".\"body\".\"id\"}".into(),
            ..devkit::api::Request::default()
        };
        let id = first.id.clone();
        view.api.saved.requests = vec![first, dependent];
        view.api_open_request(&id, window, cx);
        view.api
            .editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.replace_all("Renamed", window, cx));
    });
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(view.api.saved.requests[1].url.contains("\"Renamed\""))
    });
}
#[gpui_kit::test]
fn failed_send_never_displays_an_earlier_successful_response(cx: &mut TestAppContext) {
    let server = api_server::Server::new();
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    h.click(cx, "api-new-request");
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
    h.update(cx, |view, _, _| assert_eq!(view.api.responses.len(), 1));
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
        assert!(view.api.steps[0].error.is_some());
        assert!(view.api.responses.is_empty());
        assert!(view.api.output.read(cx).value().is_empty());
    });
}
