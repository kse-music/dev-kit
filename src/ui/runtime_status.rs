use super::{Palette, WORKBENCH_FONT_FAMILY, display, tr, ui_px};
use chrono::{DateTime, Local};
use gpui_kit::{
    base::{TestSupportExt, Tooltip},
    component::Icon,
    prelude::FluentBuilder,
    *,
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
struct ApplicationStart {
    instant: Instant,
    local_time: DateTime<Local>,
}

impl Global for ApplicationStart {}

pub(crate) fn start_application_clock(cx: &mut App) {
    cx.set_global(ApplicationStart {
        instant: cx.background_executor().now(),
        local_time: Local::now(),
    });
}

pub(super) struct RuntimeStatus {
    start: ApplicationStart,
    hovered: bool,
    _refresh: Task<()>,
}

impl RuntimeStatus {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        if cx.try_global::<ApplicationStart>().is_none() {
            start_application_clock(cx);
        }
        let start = *cx.global::<ApplicationStart>();
        let clock = cx.background_executor().clone();
        let refresh = cx.spawn(async move |view, cx| {
            loop {
                let elapsed = clock.now().duration_since(start.instant);
                let fractional_second = Duration::from_nanos(u64::from(elapsed.subsec_nanos()));
                clock
                    .timer(Duration::from_secs(1) - fractional_second)
                    .await;
                if view.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self {
            start,
            hovered: false,
            _refresh: refresh,
        }
    }
}

impl Render for RuntimeStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(display::is_dark());
        let elapsed = cx
            .background_executor()
            .now()
            .duration_since(self.start.instant);
        let label = tr("已运行 {duration}").replace("{duration}", &duration_text(elapsed, false));
        div()
            .id("application-runtime")
            .aria_label(label.clone())
            .test_support()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h_5()
            .gap_1()
            .px_1p5()
            .rounded_sm()
            .border_1()
            .border_color(Hsla::transparent_black())
            .text_color(p.muted)
            .when(self.hovered, |badge| {
                badge.border_color(p.accent).bg(p.tint).text_color(p.accent)
            })
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .child(Icon::new(assets::IconName::Clock).size(ui_px(12.)))
            .child(label)
            .when(self.hovered, |badge| {
                let start_time = self
                    .start
                    .local_time
                    .format(display::bilingual(
                        "%Y年%-m月%-d日 %H:%M:%S",
                        "%Y-%m-%d %H:%M:%S",
                    ))
                    .to_string();
                badge.child(
                    Tooltip::new("application-runtime-details")
                        .absolute()
                        .right_0()
                        .bottom_full()
                        .mb_1()
                        .bg(p.panel)
                        .border_1()
                        .border_color(p.border)
                        .rounded_md()
                        .shadow_md()
                        .px_3()
                        .py_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .whitespace_nowrap()
                        .font_family(WORKBENCH_FONT_FAMILY)
                        .text_size(ui_px(12.))
                        .text_color(p.text)
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("本次运行")),
                        )
                        .child(detail_row(
                            "application-runtime-elapsed",
                            tr("运行时长"),
                            duration_text(elapsed, true),
                            p,
                        ))
                        .child(detail_row(
                            "application-runtime-start",
                            tr("启动时间"),
                            start_time,
                            p,
                        )),
                )
            })
    }
}

fn detail_row(
    id: &'static str,
    label: &'static str,
    value: String,
    p: Palette,
) -> impl IntoElement {
    div()
        .flex()
        .justify_between()
        .gap_6()
        .child(div().text_color(p.muted).child(label))
        .child(
            div()
                .id(id)
                .aria_label(value.clone())
                .test_support()
                .child(value),
        )
}

fn duration_text(elapsed: Duration, detailed: bool) -> String {
    let seconds = elapsed.as_secs();
    let mut parts = Vec::with_capacity(4);
    for (value, unit) in [
        (seconds / 86_400, display::bilingual("天", "d")),
        (seconds / 3_600 % 24, display::bilingual("小时", "h")),
        (seconds / 60 % 60, display::bilingual("分", "min")),
    ] {
        if value > 0 {
            parts.push(format!("{value} {unit}"));
        }
    }
    if detailed || parts.is_empty() {
        let unit = display::bilingual("秒", "s");
        parts.push(format!("{} {unit}", seconds % 60));
    }
    parts.join(" ")
}
