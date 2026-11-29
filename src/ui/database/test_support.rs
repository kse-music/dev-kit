use crate::ui::test_support::Harness;
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};

pub(super) fn choose_transfer_format(h: &Harness, cx: &mut TestAppContext, format: &str) {
    h.click(cx, format.to_owned());
    h.click(cx, "transfer-next");
    h.click(cx, "transfer-browse");
}

pub(super) fn review_transfer_import(h: &Harness, cx: &mut TestAppContext, path: &std::path::Path) {
    h.choose_path(cx, path);
    h.click(cx, "transfer-next");
}

pub(super) fn finish_transfer(h: &Harness, cx: &mut TestAppContext) {
    h.click(cx, "transfer-start");
    h.click(cx, "transfer-close");
}

pub(super) fn save_transfer_export(h: &Harness, cx: &mut TestAppContext, path: &std::path::Path) {
    h.save_to(cx, path);
    h.click(cx, "transfer-next");
    finish_transfer(h, cx);
}

#[allow(dead_code)]
#[path = "../../../tests/support/nosql_crud_server.rs"]
pub(super) mod nosql_crud_server;
#[allow(dead_code)]
#[path = "../../../tests/support/nosql_server.rs"]
pub(super) mod nosql_server;

pub(super) fn choose_tree_menu(
    h: &Harness,
    cx: &mut TestAppContext,
    trigger: impl Into<gpui_kit::ElementId>,
    label: &str,
) {
    let trigger = trigger.into();
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(trigger, cx);
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        let target = window.within("popup-menu").find_by_label(label);
        assert!(target.visible());
        let id = target.path().last().unwrap().clone();
        window.within("popup-menu").click(id, cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn check_disabled_item(
    h: &Harness,
    cx: &mut TestAppContext,
    trigger: impl Into<gpui_kit::ElementId>,
    label: &str,
) {
    choose_tree_menu(h, cx, trigger, label);
    cx.update_window(h.window.into(), |_, window, cx| {
        assert!(
            window.within("popup-menu").find_by_label(label).visible(),
            "disabled command dismissed the menu: {label}"
        );
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn choose_connection_menu(
    h: &Harness,
    cx: &mut TestAppContext,
    index: usize,
    label: &str,
) {
    choose_tree_menu(h, cx, ("database-connection", index), label);
}

pub(super) fn save_named_query(h: &Harness, cx: &mut TestAppContext, name: &str) {
    h.click(cx, "query-save");
    cx.update_window(h.window.into(), |_, window, cx| {
        assert!(window.find("query-name").visible());
        window.input(name, cx);
        window.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn enter_catalog_definition(h: &Harness, cx: &mut TestAppContext, definition: &str) {
    cx.update_window(h.window.into(), |_, w, cx| {
        assert!(w.find("catalog-definition-editor").visible());
        assert!(w.try_find("catalog-save-name").is_none());
        w.click("catalog-definition-editor", cx);
        w.press("ctrl-a", cx);
        w.input(definition, cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn save_new_catalog_object(h: &Harness, cx: &mut TestAppContext, name: &str) {
    h.click(cx, "catalog-editor-save");
    cx.update_window(h.window.into(), |_, w, cx| {
        assert!(w.find("catalog-save-name").visible());
        w.input(name, cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn run_fixture_file(
    h: &Harness,
    cx: &mut TestAppContext,
    node: impl Into<gpui_kit::ElementId>,
    menu: &str,
    input: &str,
    expected: &str,
) {
    let path = h.directory.path().join("command-fixture.txt");
    std::fs::write(&path, input).unwrap();
    choose_tree_menu(h, cx, node, menu);
    let window = cx.update(|cx| {
        *cx.windows()
            .iter()
            .find(|w| w.window_id() != h.window.window_id())
            .unwrap()
    });
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click(id, cx)
        })
        .unwrap();
        cx.run_until_parked();
    };
    click(cx, "script-browse");
    h.choose_path(cx, &path);
    click(cx, "script-start");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        cx.run_until_parked();
        let message = cx
            .update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.find("script-log").label().unwrap().to_owned()
            })
            .unwrap();
        if message.contains(expected) {
            break;
        }
        assert!(std::time::Instant::now() < end, "{message}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    click(cx, "script-close");
}
