use super::Page;
use crate::ui::Tool;
use crate::ui::tests::Harness;
use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};
#[allow(dead_code)]
#[path = "../../tests/support/api_server.rs"]
mod api_server;

fn choose_menu(
    h: &Harness,
    cx: &mut TestAppContext,
    trigger: impl Into<gpui_kit::ElementId>,
    label: &str,
) {
    if h.update(cx, |view, _, _| view.api_modal_open()) {
        h.click(cx, "api-modal-close");
    }
    h.click(cx, trigger);
    cx.update_window(h.window.into(), |_, window, cx| {
        let target = window.within("popup-menu").find_by_label(label);
        assert!(target.visible());
        let id = target.path().last().unwrap().clone();
        window.within("popup-menu").click(id, cx);
    })
    .unwrap();
    h.settle(cx);
}
fn page(h: &Harness, cx: &mut TestAppContext, index: usize) {
    if h.update(cx, |view, _, _| view.api_modal_open()) {
        h.click(cx, "api-modal-close");
    }
    if index < 2 {
        h.click(cx, ("api-page", index));
    } else {
        h.click(cx, ("api-page", 0usize));
        choose_menu(
            h,
            cx,
            "api-repository-more",
            [
                "环境管理",
                "导入集合",
                "导出集合",
                "工作区设置",
                "Cookie 管理",
            ][index - 2],
        );
    }
}
fn new_request(h: &Harness, cx: &mut TestAppContext) {
    new_draft(h, cx);
    h.click(cx, "api-save-request");
}
fn new_draft(h: &Harness, cx: &mut TestAppContext) {
    if h.update(cx, |view, _, _| view.api.saved.containers.is_empty()) {
        h.click(cx, "api-empty-new-project");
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
fn new_request_drafts_send_and_switch_without_entering_the_repository_until_saved(
    cx: &mut TestAppContext,
) {
    let server = api_server::Server::new();
    let h = Harness::new(cx, Tool::Json, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 2usize));
    new_draft(&h, cx);
    let first = h.update(cx, |view, window, cx| {
        let editor = view.api.editor.as_ref().unwrap();
        editor
            .name
            .update(cx, |s, cx| s.replace_all("未保存一", window, cx));
        view.api.saved.active_request.clone().unwrap()
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().url.update(cx, |s, cx| {
            s.replace_all(server.url("/echo?pending=1"), window, cx)
        });
    });
    h.settle(cx);
    h.click(cx, "api-send");
    h.update(cx, |view, _, cx| {
        assert!(
            !view.api.error,
            "{}: {:?}",
            view.api.message,
            view.api
                .steps
                .iter()
                .filter_map(|s| s.error.as_ref())
                .collect::<Vec<_>>()
        );
        assert!(
            view.api.responses.contains_key(&first),
            "{}",
            view.api.message
        );
        assert_eq!(view.api.responses[&first].status, 200);
        assert!(view.api.saved.requests.is_empty());
        view.persist(cx);
        let saved = view.store.load().unwrap();
        assert!(saved.api.requests.is_empty());
        assert!(saved.api.open_tabs.is_empty());
        assert!(saved.api.active_request.is_none());
        assert_eq!(saved.api.history.len(), 1);
    });
    new_draft(&h, cx);
    let second = h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.replace_all("未保存二", window, cx));
        view.api.saved.active_request.clone().unwrap()
    });
    h.settle(cx);
    h.click(cx, ("api-tab", 0usize));
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.request().unwrap().name, "未保存一");
        assert_eq!(view.api.request().unwrap().query[0].value, "1");
        assert_eq!(view.api.drafts.len(), 2);
    });
    cx.update_window(h.window.into(), |_, window, _| {
        let save = window.find("api-save-request").bounds();
        let send = window.find("api-send").bounds();
        assert!(save.bottom() <= send.top());
        assert!(
            window
                .try_find(gpui_kit::SharedString::from(format!(
                    "api-resource-{first}"
                )))
                .is_none()
        );
    })
    .unwrap();
    h.click(cx, "api-save-request");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 1);
        assert_eq!(view.api.saved.requests[0].id, first);
        assert!(view.api.drafts.contains_key(&second));
        let saved = view.store.load().unwrap();
        assert_eq!(saved.api.requests.len(), 1);
        assert_eq!(saved.api.requests[0].name, "未保存一");
        assert!(!saved.api.open_tabs.contains(&second));
    });
    h.click(cx, ("api-tab-close", 1usize));
    h.click(cx, "api-action-cancel");
    h.update(cx, |view, _, _| {
        assert!(view.api.drafts.contains_key(&second))
    });
    h.click(cx, ("api-tab-close", 1usize));
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        assert!(view.api.drafts.is_empty());
        assert_eq!(
            view.api.saved.active_request.as_deref(),
            Some(first.as_str())
        );
    });
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 1, "发送草稿只应产生一次网络请求");
    assert!(
        requests[0].starts_with(b"GET /echo?pending=1 HTTP/1.1\r\n"),
        "草稿请求应使用最新编辑的 URL 和查询参数"
    );
}

#[gpui_kit::test]
fn draft_save_errors_keep_the_request_and_close_confirmation_can_save_it(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_draft(&h, cx);
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.replace_all("", window, cx));
    });
    h.settle(cx);
    h.click(cx, "api-save-request");
    h.update(cx, |view, window, cx| {
        assert!(view.api.error);
        assert_eq!(view.api.drafts.len(), 1);
        assert!(view.api.saved.requests.is_empty());
        view.api
            .editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.replace_all("手动保存", window, cx));
        view.store =
            devkit::workspace::Store::at(h.directory.path().join("blocked/workspace.json"));
    });
    std::fs::write(h.directory.path().join("blocked"), b"file blocks directory").unwrap();
    h.settle(cx);
    h.click(cx, "api-save-request");
    h.update(cx, |view, _, _| {
        assert!(view.api.error);
        assert_eq!(view.api.drafts.len(), 1);
        assert!(view.api.saved.requests.is_empty());
        view.store = devkit::workspace::Store::at(h.directory.path().join("workspace.json"));
    });
    h.click(cx, ("api-tab-close", 0usize));
    h.click(cx, "api-close-save");
    h.update(cx, |view, _, _| {
        assert!(view.api.drafts.is_empty());
        assert!(view.api.saved.open_tabs.is_empty());
        assert_eq!(view.store.load().unwrap().api.requests[0].name, "手动保存");
    });
    new_draft(&h, cx);
    h.update(cx, |view, window, cx| {
        assert!(!view.guard_api_close(window, cx))
    });
    h.settle(cx);
    h.click(cx, "api-action-cancel");
    h.update(cx, |view, _, _| assert_eq!(view.api.drafts.len(), 1));
}

#[gpui_kit::test]
fn api_compact_repository_menus_enforce_project_and_folder_hierarchy(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 2usize));
    h.update(cx, |view, window, cx| {
        view.api_new_request(window, cx);
        assert!(view.api.saved.requests.is_empty());
        assert!(view.api.resource.as_ref().unwrap().parents == vec![None]);
    });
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
        assert!(window.try_find("api-save-request").is_none());
        let workspace = window.find(("module-workspace", 2usize)).bounds();
        for id in [
            "api-send",
            "api-request-more",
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
    for index in 0..7 {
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
        for (i, (url, status)) in [
            ("http://example.test/items?x=1", Some(200)),
            ("http://example.test/missing", Some(404)),
            ("https://other.test/timeout", None),
        ]
        .into_iter()
        .enumerate()
        {
            view.api.saved.history.push(devkit::api::History {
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
            });
        }
        view.api.saved.active_request.clone().unwrap()
    });
    h.settle(cx);
    page(&h, cx, 1);
    h.update(cx, |view, _, cx| {
        assert!(view.api.history_open);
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
            .search
            .update(cx, |s, cx| s.set_value("missing", window, cx))
    });
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find(("api-history-row", 0usize)).is_none());
        assert!(window.find(("api-history-row", 1usize)).visible());
        assert!(window.try_find(("api-history-row", 2usize)).is_none());
    })
    .unwrap();
    h.click(cx, ("api-history-open", 1usize));
    h.update(cx, |view, _, _| {
        assert!(view.api.history_open);
        assert_eq!(view.api.selected_history.as_deref(), Some("history-1"));
        assert_eq!(
            view.api.request().unwrap().url,
            "http://example.test/missing"
        );
        view.api.saved.validate().unwrap();
    });
    h.click(cx, ("api-history-open", 1usize));
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 1);
        assert_eq!(view.api.drafts.len(), 1);
    });
    page(&h, cx, 0);
    h.update(cx, |view, _, _| assert!(!view.api.history_open));
}

#[gpui_kit::test]
fn resource_modals_preserve_the_editor_block_background_actions_and_confirm_deletion(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, Tool::Json, "");
    cx.update(|cx| {
        for context in ["DevKit", "DevKit > Input"] {
            cx.bind_keys([gpui_kit::KeyBinding::new(
                "escape",
                crate::ui::CloseOverlay,
                Some(context),
            )]);
        }
    });
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 2usize));
    new_request(&h, cx);
    let request = h.update(cx, |view, _, _| {
        view.api.saved.active_request.clone().unwrap()
    });
    choose_menu(&h, cx, "api-repository-more", "新建项目");
    h.update(cx, |view, window, cx| {
        assert_eq!(
            view.api.saved.active_request.as_deref(),
            Some(request.as_str())
        );
        view.api
            .resource
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.set_value("", window, cx));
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
    choose_menu(&h, cx, "api-request-more", "复制");
    h.update(cx, |view, _, _| {
        assert!(view.api_modal_open());
        assert_eq!(view.api.saved.requests.len(), 1);
    });
    h.click(cx, "api-resource-save");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 2);
        assert_eq!(
            view.api.saved.active_request.as_deref(),
            Some(request.as_str())
        );
    });
    choose_menu(&h, cx, "api-request-more", "导出");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.export_ids, vec![request.clone()])
    });
    cx.update_window(h.window.into(), |_, window, _| {
        let dialog = window.find("api-modal").bounds();
        let export = window.find("api-export-selected").bounds();
        assert!(export.left() >= dialog.left() && export.right() <= dialog.right());
        assert!(window.find("api-send").visible());
    })
    .unwrap();
    choose_menu(&h, cx, "api-request-more", "删除");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 2)
    });
    h.click(cx, "api-action-cancel");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 2)
    });
    choose_menu(&h, cx, "api-request-more", "删除");
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        assert!(!view.api_modal_open());
        assert_eq!(view.api.saved.requests.len(), 1);
        assert!(!view.api.saved.requests.iter().any(|r| r.id == request));
        view.api.saved.validate().unwrap();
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
    choose_menu(&h, cx, "api-request-more", "复制 cURL");
    h.update(cx, |view, _, cx| {
        assert!(view.api_modal_open());
        assert!(view.api.action_output.read(cx).value().contains("curl"));
        assert!(!view.api.error);
    });
    choose_menu(
        &h,
        cx,
        gpui_kit::SharedString::from(format!("api-resource-more-{project}")),
        "执行全部请求",
    );
    h.update(cx, |view, window, cx| {
        view.run_api(window, cx);
        assert!(!view.api.busy);
        assert!(view.api.saved.history.is_empty());
    });
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.history.len(), 1);
        assert_eq!(view.api.saved.history[0].status, Some(200));
    });
    page(&h, cx, 1);
    choose_menu(&h, cx, ("api-history-more", 0usize), "删除记录");
    h.click(cx, "api-action-cancel");
    h.update(cx, |view, _, _| assert_eq!(view.api.saved.history.len(), 1));
    choose_menu(&h, cx, "api-history-more", "清空历史");
    h.click(cx, "api-action-confirm");
    h.update(cx, |view, _, _| {
        assert!(view.api.saved.history.is_empty());
        assert_eq!(view.api.saved.requests.len(), 1);
    });
}

#[gpui_kit::test]
fn moving_a_request_keeps_the_open_editors_reference_in_sync(cx: &mut TestAppContext) {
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
    h.update(cx, |view, window, cx| {
        view.api
            .resource
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.set_value("Folder", window, cx));
    });
    h.click(cx, "api-resource-save");
    let folder = h.update(cx, |view, _, _| view.api.request_parent().unwrap());
    new_draft(&h, cx);
    h.update(cx, |view, window, cx| {
        view.api.editor.as_ref().unwrap().url.update(cx, |s, cx| {
            s.replace_all(
                "${\"新建项目\".\"Create\".\"response\".\"body\"}",
                window,
                cx,
            )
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
        assert!(saved.contains("Folder"));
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
        view.api.saved.history.push(devkit::api::History {
            id: "legacy-history".into(),
            timestamp: "2026-11-15T10:00:00Z".into(),
            request: devkit::api::Request::default(),
            status: None,
            duration_ms: 0,
            outcome: "未发送".into(),
        });
    });
    page(&h, cx, 1);
    h.click(cx, ("api-history-open", 0usize));
    h.update(cx, |view, _, _| {
        assert!(view.api.saved.requests.is_empty());
        assert!(view.api.resource.is_some());
    });
    h.click(cx, "api-resource-save");
    page(&h, cx, 1);
    h.click(cx, ("api-history-open", 0usize));
    h.update(cx, |view, _, _| {
        view.api.saved.validate().unwrap();
        assert!(view.api.request().unwrap().parent.is_some());
        assert!(view.api.saved.requests.is_empty());
    });
    h.click(cx, "api-save-request");
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.requests.len(), 1)
    });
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
    page(&h, cx, 3);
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
    new_request(&h, cx);
    let file = h.directory.path().join("api.json");
    std::fs::write(&file, include_str!("../../tests/fixtures/api/talend.json")).unwrap();
    page(&h, cx, 3);
    h.click(cx, "api-import-file");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![file.clone()]));
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.import.as_ref().unwrap().api.requests.len(), 1)
    });
    h.click(cx, "api-import-apply");
    page(&h, cx, 4);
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
    let project = h.update(cx, |view, _, _| view.api.project_parent().unwrap());
    choose_menu(
        &h,
        cx,
        gpui_kit::SharedString::from(format!("api-resource-more-{project}")),
        "新建服务",
    );
    h.update(cx, |view, window, cx| {
        view.api
            .resource
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.set_value("Service", window, cx))
    });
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
            .saved
            .move_resource(&request, Some(service.clone()))
            .unwrap();
        view.api_resource_form(
            Some(service.clone()),
            devkit::api::ContainerKind::Service,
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
    let request = h.update(cx, |view, _, _| view.api.saved.requests[0].id.clone());
    h.click(
        cx,
        gpui_kit::SharedString::from(format!("api-resource-{request}")),
    );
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
    choose_menu(&h, cx, "api-response-more", "下载");
    h.click(cx, "api-action-confirm");
    let download = h.directory.path().join("response.bin");
    cx.simulate_new_path_selection(|_| Some(download.clone()));
    h.settle(cx);
    assert_eq!(std::fs::read(download).unwrap(), bytes);
    choose_menu(&h, cx, "api-response-more", "转请求体");
    h.click(cx, "api-action-confirm");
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
        assert_eq!(view.api.responses.len(), 1);
        assert_eq!(view.api.saved.history.len(), 1);
        assert!(!view.api.error, "{}", view.api.message);
    });
    h.click(cx, ("api-response-view", 3usize));
    h.click(cx, ("api-html-form", 0usize));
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
