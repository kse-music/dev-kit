use super::Page;
use crate::ui::Tool;
use crate::ui::test_support::Harness;
use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};
#[allow(dead_code)]
#[path = "../../../tests/support/api_server.rs"]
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
    use devkit::workspace::Module;

    if h.update(cx, |view, _, _| view.workspace.module == Module::Settings) {
        h.click(cx, ("module", Module::Http as usize));
    }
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
fn name_resource(h: &Harness, cx: &mut TestAppContext, name: &str) {
    h.update(cx, |view, window, cx| {
        view.api
            .resource
            .as_ref()
            .unwrap()
            .name
            .update(cx, |s, cx| s.set_value(name, window, cx));
    });
}
fn new_request(h: &Harness, cx: &mut TestAppContext) {
    new_draft(h, cx);
    h.click(cx, "api-save-request");
}
fn new_draft(h: &Harness, cx: &mut TestAppContext) {
    if h.update(cx, |view, _, _| view.api.saved.containers.is_empty()) {
        h.click(cx, "api-empty-new-project");
        h.update(cx, |view, _, cx| {
            assert!(
                view.api
                    .resource
                    .as_ref()
                    .unwrap()
                    .name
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
    choose_menu(&h, cx, "api-request-more", "切换草稿：未保存一");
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
    choose_menu(&h, cx, "api-request-more", "切换草稿：未保存二");
    choose_menu(&h, cx, "api-request-more", "关闭草稿");
    h.click(cx, "api-action-cancel");
    h.update(cx, |view, _, _| {
        assert!(view.api.drafts.contains_key(&second))
    });
    choose_menu(&h, cx, "api-request-more", "关闭草稿");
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
    choose_menu(&h, cx, "api-request-more", "关闭草稿");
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
        assert_eq!(window.find("api-save-request").disabled(), Some(true));
        assert!(window.try_find("api-request-tabs").is_none());
        let workspace = window.find(("module-workspace", 2usize)).bounds();
        for id in [
            "api-send",
            "api-save-request",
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
    choose_menu(&h, cx, "api-request-more", "复制");
    h.update(cx, |view, _, _| {
        assert!(view.api_modal_open());
        assert_eq!(view.api.saved.requests.len(), 1);
    });
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("api-resource-description").visible());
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
                "${\"测试项目\".\"Create\".\"response\".\"body\"}",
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
    name_resource(&h, cx, "历史项目");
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
fn environment_creation_requires_save_and_closing_discards_the_draft(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    page(&h, cx, 2);
    h.click(cx, "api-env-new");
    h.update(cx, |view, _, cx| {
        assert!(view.api.saved.environments.is_empty());
        view.persist(cx);
        assert!(view.store.load().unwrap().api.environments.is_empty());
    });
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-env-none").is_none());
        assert!(window.try_find("api-env-copy").is_none());
        assert_eq!(window.find("api-env-delete").disabled(), Some(true));
    })
    .unwrap();
    h.click(cx, "api-modal-close");
    page(&h, cx, 2);
    h.update(cx, |view, _, _| assert!(view.api.environment.is_none()));
    h.click(cx, "api-env-new");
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
        assert_eq!(saved.api.environments[0].variables[0].name, "baseUrl");
        assert_eq!(
            saved.api.environments[0].variables[0].value,
            "http://example.test"
        );
    });
    h.click(cx, "api-modal-close");
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("api-env-none").visible());
        assert!(window.find(("api-env-activate", 0usize)).visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn environment_edits_save_atomically_and_deleting_the_last_hides_the_empty_tab(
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
            view.api.runtime().environment_values()["baseUrl"],
            "http://before.test"
        );
        assert_eq!(
            view.store.load().unwrap().api.environments[0].name,
            "原环境"
        );
        view.store =
            devkit::workspace::Store::at(h.directory.path().join("blocked/workspace.json"));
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
        view.store = devkit::workspace::Store::at(h.directory.path().join("workspace.json"));
    });
    h.click(cx, "api-env-save");
    h.update(cx, |view, window, cx| {
        assert!(!view.api.error, "{}", view.api.message);
        assert_eq!(view.api.saved.environments[0].name, "修改后");
        assert_eq!(
            view.api.runtime().environment_values()["baseUrl"],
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
    h.click(cx, "api-env-delete");
    h.update(cx, |view, _, _| {
        assert!(view.api.saved.environments.is_empty());
        assert!(view.api.saved.active_environment.is_none());
        assert!(view.store.load().unwrap().api.environments.is_empty());
    });
    h.click(cx, "api-modal-close");
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("api-env-none").is_none());
        assert!(window.try_find(("api-env-activate", 0usize)).is_none());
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
    h.click(cx, "api-env-save");
    h.update(cx, |view, _, cx| {
        view.persist(cx);
        let saved = std::fs::read_to_string(view.store.path()).unwrap();
        assert!(!saved.contains("SESSION_SECRET_123"));
        assert_eq!(
            view.api.saved.environments[0].variables[0].value,
            "SESSION_SECRET_123"
        );
        assert_eq!(view.store.load().unwrap().api.environments.len(), 1);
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
    std::fs::write(
        &file,
        include_str!("../../../tests/fixtures/api/talend.json"),
    )
    .unwrap();
    page(&h, cx, 3);
    h.click(cx, "api-import-file");
    h.choose_path(cx, &file);
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.import.as_ref().unwrap().api.requests.len(), 1)
    });
    h.click(cx, "api-import-apply");
    page(&h, cx, 4);
    h.click(cx, "api-export-all");
    let exported = h.directory.path().join("exported.json");
    h.save_to(cx, &exported);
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
    h.save_to(cx, &download);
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
    page(&h, cx, 0);
    h.click(cx, ("api-request-section", 2usize));
    h.click(cx, "api-binary-file");
    h.choose_path(cx, &file);
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.request().unwrap().body.path.as_ref(), Some(&file));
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
        assert_eq!(window.find("api-send").disabled(), Some(true));
        assert_ne!(
            window.within("api-send-more").find("popup").disabled(),
            Some(true)
        );
        assert_eq!(
            window.find("api-request-name").bounds().right(),
            window.find("api-request-url").bounds().right()
        );
    })
    .unwrap();
    choose_menu(&h, cx, "api-send-more", "取消请求");
    h.update(cx, |view, _, _| {
        assert!(!view.api.busy);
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

fn assert_dialog_controls(
    h: &Harness,
    cx: &mut TestAppContext,
    controls: &[&'static str],
    max_height: f32,
) {
    cx.update_window(h.window.into(), |_, window, _| {
        let dialog = window.find("api-modal").bounds();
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
fn api_layout_keeps_forms_compact_and_fields_usable_at_supported_window_sizes(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", 2usize));
    new_draft(&h, cx);
    h.click(cx, ("api-request-section", 0usize));
    h.click(cx, "api-add-query");
    let project = h.update(cx, |view, _, _| view.api.project_parent().unwrap());
    h.update(cx, |view, window, cx| {
        view.api
            .saved
            .requests
            .extend((0..10).map(|i| devkit::api::Request {
                name: format!("参考请求 {i}"),
                parent: Some(project.clone()),
                ..devkit::api::Request::default()
            }));
        let id = view.api.saved.active_request.clone().unwrap();
        view.api.responses.insert(
            id,
            devkit::api::Response {
                status: 200,
                body: br#"{"id":42}"#.to_vec(),
                ..devkit::api::Response::default()
            },
        );
        view.api_refresh_output(window, cx);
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
            h.click(cx, ("api-request-section", 6usize));
            cx.update_window(h.window.into(), |_, window, _| {
                let editor = window.find("api-expression-editor").bounds();
                let catalog = window.find("api-expression-scroll").bounds();
                assert!(editor.right() <= catalog.left());
                assert!(editor.size.width >= px(240.) && catalog.size.width >= px(300.));
            })
            .unwrap();
            for section in [2usize, 6, 1, 3, 4, 5, 0] {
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
                    vec![
                        "api-env-new",
                        "api-env-save",
                        "api-env-delete",
                        "api-add-environment",
                    ],
                    400.,
                ),
                (
                    3,
                    vec!["api-import-file", "api-import-preview", "api-import-apply"],
                    480.,
                ),
                (4, vec!["api-export-all", "api-export-selected"], 400.),
                (6, vec!["api-cookie-add", "api-cookie-clear"], 400.),
            ] {
                page(&h, cx, index);
                if index == 2 {
                    h.update(cx, |view, _, _| {
                        assert_eq!(view.api.environment.as_ref().unwrap().id, "layout-env")
                    });
                    cx.update_window(h.window.into(), |_, window, _| {
                        let list = window.find("api-environment-list").bounds();
                        let detail = window.find("api-environment-detail").bounds();
                        let footer = window.find("api-environment-footer").bounds();
                        let rows = window.find("api-rows-environment").bounds();
                        let delete = window.find("api-env-delete").bounds();
                        let save = window.find("api-env-save").bounds();
                        assert!(list.right() <= detail.left());
                        assert!(detail.size.width >= px(500.));
                        assert!(window.try_find("api-env-copy").is_none());
                        assert!(footer.top() >= rows.bottom());
                        assert_eq!(footer.bottom(), detail.bottom());
                        assert_eq!(delete.top(), save.top());
                        assert!(delete.left() < save.left());
                        assert!(delete.top() >= footer.top() && save.bottom() <= footer.bottom());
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
fn api_settings_shortcut_saves_defaults_without_reopening_the_active_request(
    cx: &mut TestAppContext,
) {
    use devkit::workspace::Module;

    let h = Harness::new(cx, Tool::Json, "");
    h.click(cx, ("module", Module::Http as usize));
    new_draft(&h, cx);
    let (id, editor) = h.update(cx, |view, _, _| {
        let editor = view.api.editor.as_ref().unwrap();
        (editor.id.clone(), editor.url.clone())
    });

    page(&h, cx, 5);
    h.update(cx, |view, window, _| {
        assert_eq!(view.workspace.module, Module::Settings);
        assert!(window.find("api-settings-form").visible());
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
    h.click(cx, "api-setting-redirects");
    h.click(cx, ("api-setting-view", 2usize));
    h.update(cx, |view, window, _| {
        let settings = view.store.load().unwrap().api.settings;
        assert_eq!(settings.timeout_ms, 1500);
        assert_eq!(settings.methods, ["POST", "REPORT"]);
        assert!(settings.follow_redirects);
        assert_eq!(settings.response_view, "hex");
        assert_eq!(view.api.response_view, "hex");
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
        assert!(view.api.drafts.contains_key(&id));
        assert!(window.find("api-request-url").visible());
        let method = &request_editor.method;
        assert_eq!(method.read(cx).selected_value(), Some(&"GET".into()));
        method.update(cx, |state, cx| {
            state.set_selected_value(&"REPORT".into(), window, cx);
        });
        assert_eq!(method.read(cx).selected_value(), Some(&"REPORT".into()));
    });
}
