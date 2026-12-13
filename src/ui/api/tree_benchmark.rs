use crate::ui::test_support::Harness;
use devkit::{
    api::{Container, ContainerKind, Request},
    workspace::{Module, Workspace},
};
use gpui_kit::{
    AppContext, InputEvent, MouseButton, MouseUpEvent, ScrollDelta, ScrollEvent, TestAppContext,
    point, px, size,
    test::{TestEventExt, TestWindowExt},
};
use std::time::{Duration, Instant};

fn fixture(count: usize) -> Workspace {
    let mut workspace = Workspace::default();
    workspace.api.containers = vec![
        Container {
            id: "bench-project".into(),
            name: "Project".into(),
            ..Container::default()
        },
        Container {
            id: "bench-service".into(),
            name: "Service".into(),
            kind: ContainerKind::Service,
            parent: Some("bench-project".into()),
            ..Container::default()
        },
    ];
    workspace.api.requests = (0..count)
        .map(|index| Request {
            id: format!("bench-request-{index:05}"),
            name: format!("Request {index:05}"),
            url: format!("https://example.test/requests/{index:05}"),
            parent: Some("bench-service".into()),
            ..Request::default()
        })
        .collect();
    workspace
}

fn frame(h: &Harness, cx: &mut TestAppContext) {
    cx.update_window(h.window.into(), |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn search(h: &Harness, cx: &mut TestAppContext, query: &str) {
    h.update(cx, |view, window, cx| {
        view.api
            .browser
            .search
            .update(cx, |input, cx| input.replace_all(query, window, cx));
    });
    frame(h, cx);
}

fn wheel(h: &Harness, cx: &mut TestAppContext, delta: f32) {
    scroll_at(h, cx, "api-resource-tree", delta);
}

fn scroll_at(h: &Harness, cx: &mut TestAppContext, id: impl Into<gpui_kit::ElementId>, delta: f32) {
    cx.update_window(h.window.into(), |_, window, cx| {
        let position = window.find(id).bounds().center();
        window.dispatch_event(
            ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
                modifiers: window.modifiers(),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap();
}

fn visible(h: &Harness, cx: &mut TestAppContext, index: usize) -> bool {
    h.update(cx, |_, window, _| {
        window
            .try_find(format!("api-resource-bench-request-{index:05}"))
            .is_some_and(|row| row.visible())
    })
}

fn median(samples: &mut [Duration; 5]) -> f64 {
    samples.sort_unstable();
    samples[2].as_secs_f64() * 1_000.
}

#[gpui_kit::test]
fn batch_plan_preserves_selection_and_order_across_scrolls(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, fixture(1_000));
    h.click(cx, ("module", Module::Http as usize));
    h.update(cx, |view, window, cx| {
        view.api_actions().resource_action(
            super::ResourceAction::Run,
            "bench-project".into(),
            window,
            cx,
        );
    });
    h.settle(cx);
    let first = ("api-batch-choice", 0usize);
    let last = ("api-batch-choice", 999usize);
    h.update(cx, |_, window, _| {
        assert!(window.find(first).visible());
        assert!(window.try_find(last).is_none());
    });
    h.click(cx, first);
    scroll_at(&h, cx, first, -50_000.);
    h.click(cx, last);
    h.click(cx, ("api-batch-up", 999usize));
    scroll_at(&h, cx, last, 50_000.);
    h.update(cx, |view, window, _| {
        assert!(window.find(first).visible());
        assert!(window.try_find(last).is_none());
        let requests = &view.api.batch_plan.as_ref().unwrap().requests;
        assert!(!requests[0].1);
        assert_eq!(requests[998].0.id, "bench-request-00999");
        assert!(!requests[998].1);
        assert!(requests[999].1);
    });
}

#[gpui_kit::test]
fn api_large_request_tree_reveals_and_updates_an_offscreen_request(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, fixture(1_000));
    let id = "bench-request-00999";
    h.click(cx, ("module", Module::Http as usize));
    h.update(cx, |_, window, _| {
        assert!(window.try_find(format!("api-resource-{id}")).is_none());
    });
    h.click(cx, "api-collapse-all");
    h.update(cx, |view, window, cx| {
        view.api_actions().reveal_request(id, window, cx)
    });
    h.settle(cx);
    assert!(visible(&h, cx, 999));
    h.click(cx, format!("api-resource-more-{id}"));
    h.update(cx, |view, _, _| {
        assert_eq!(view.api.saved.active_request.as_deref(), Some(id));
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        let menu = window.within("popup-menu");
        let items = menu.find_all_by_role(gpui_kit::Role::MenuItem);
        assert_eq!(
            items
                .iter()
                .map(|item| item.label().unwrap())
                .collect::<Vec<_>>(),
            ["复制", "移动", "重命名", "删除"]
        );
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        view.api
            .editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |input, cx| {
                input.replace_all("Renamed fixture", window, cx);
            });
    });
    h.click(cx, "api-save-request");
    search(&h, cx, "RENAMED FIXTURE");
    assert!(visible(&h, cx, 999));
    assert!(!visible(&h, cx, 0));
}

#[gpui_kit::test]
#[ignore = "synthetic API batch confirmation render benchmark"]
fn api_batch_confirmation_latency(cx: &mut TestAppContext) {
    for count in [100, 1_000, 5_000] {
        let h = Harness::with_workspace(cx, fixture(count));
        cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
        h.click(cx, ("module", Module::Http as usize));
        let mut plan = [Duration::ZERO; 5];
        let mut render = [Duration::ZERO; 5];
        let mut toggle = [Duration::ZERO; 5];
        for trial in 0usize..=5 {
            let build = h.update(cx, |view, window, cx| {
                let started = Instant::now();
                view.api_actions().resource_action(
                    super::ResourceAction::Run,
                    "bench-project".into(),
                    window,
                    cx,
                );
                started.elapsed()
            });
            let started = Instant::now();
            frame(&h, cx);
            let first = started.elapsed();
            h.update(cx, |view, window, cx| {
                assert!(window.find(("api-batch-choice", 0usize)).visible());
                assert!(window.try_find(("api-batch-choice", count - 1)).is_none());
                let requests = &mut view.api.batch_plan.as_mut().unwrap().requests;
                assert_eq!(requests.len(), count);
                requests[0].1 = false;
                cx.notify();
            });
            let started = Instant::now();
            frame(&h, cx);
            let redraw = started.elapsed();
            h.update(cx, |view, _, cx| {
                assert!(!view.api.batch_plan.as_ref().unwrap().requests[0].1);
                view.api_actions().close_overlay();
                cx.notify();
            });
            frame(&h, cx);
            if trial > 0 {
                plan[trial - 1] = build;
                render[trial - 1] = first;
                toggle[trial - 1] = redraw;
            }
        }
        println!(
            "batch requests={count} plan_ms={:.3} render_ms={:.3} toggle_ms={:.3}",
            median(&mut plan),
            median(&mut render),
            median(&mut toggle)
        );
        h.update(cx, |_, window, _| window.remove_window());
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
#[ignore = "synthetic API request tree render benchmark"]
fn api_large_request_tree_latency(cx: &mut TestAppContext) {
    for count in [1_000, 5_000] {
        let h = Harness::with_workspace(cx, fixture(count));
        cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
        h.click(cx, ("module", Module::Http as usize));
        let (mut dense, mut narrow, mut expand, mut scroll) = (
            [Duration::ZERO; 5],
            [Duration::ZERO; 5],
            [Duration::ZERO; 5],
            [Duration::ZERO; 5],
        );
        let mut offscreen_registered = false;
        for iteration in 0usize..=5 {
            search(&h, cx, "/requests/99999");
            assert!(!visible(&h, cx, 0));
            let started = Instant::now();
            search(&h, cx, "/REQUESTS/");
            let dense_sample = started.elapsed();
            assert!(visible(&h, cx, 0));
            if iteration == 0 {
                offscreen_registered = h.update(cx, |_, window, _| {
                    window
                        .try_find(format!("api-resource-bench-request-{:05}", count - 1))
                        .is_some()
                });
            }

            let started = Instant::now();
            search(&h, cx, "/requests/00001");
            let narrow_sample = started.elapsed();
            assert!(visible(&h, cx, 1));
            assert!(!visible(&h, cx, 0));

            search(&h, cx, "");
            h.click(cx, "api-resource-bench-service");
            assert!(!visible(&h, cx, 0));
            let position = cx
                .update_window(h.window.into(), |_, window, cx| {
                    let position = window.find("api-resource-bench-service").bounds().center();
                    window.pointer_move(position, None, cx);
                    window.pointer_down(position, MouseButton::Left, cx);
                    position
                })
                .unwrap();
            let started = Instant::now();
            cx.update_window(h.window.into(), |_, window, cx| {
                window.dispatch_event(
                    MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        modifiers: window.modifiers(),
                        click_count: 1,
                    }
                    .to_platform_input(),
                    cx,
                );
                window.render_frame(cx);
            })
            .unwrap();
            let expand_sample = started.elapsed();
            assert!(visible(&h, cx, 0));

            let started = Instant::now();
            wheel(&h, cx, -360.);
            let scroll_sample = started.elapsed();
            assert!(!visible(&h, cx, 0));
            assert!(visible(&h, cx, 10));
            wheel(&h, cx, 720.);
            assert!(visible(&h, cx, 0));

            if let Some(index) = iteration.checked_sub(1) {
                dense[index] = dense_sample;
                narrow[index] = narrow_sample;
                expand[index] = expand_sample;
                scroll[index] = scroll_sample;
            }
        }
        println!(
            "api_tree_ms count={count} dense_search={:.2} narrow_search={:.2} expand={:.2} wheel={:.2} offscreen_registered={offscreen_registered}",
            median(&mut dense),
            median(&mut narrow),
            median(&mut expand),
            median(&mut scroll),
        );
        h.update(cx, |_, window, _| window.remove_window());
        cx.run_until_parked();
    }
}
