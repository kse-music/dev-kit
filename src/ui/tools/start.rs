use super::*;
use gpui_kit::component::button::ButtonCustomVariant;

fn json_example(p: Palette, accent: Hsla, cx: &App) -> impl IntoElement {
    let step = ui_px(22.);
    let grid = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let line = accent.opacity(0.12);
            let fade = |angle| {
                linear_gradient(
                    angle,
                    linear_color_stop(line.opacity(0.), 0.),
                    linear_color_stop(line, 0.3),
                )
            };
            let mut x = bounds.left() + step;
            while x < bounds.right() {
                window.paint_quad(fill(
                    Bounds::new(point(x, bounds.top()), size(px(1.), bounds.size.height)),
                    fade(180.),
                ));
                x += step;
            }
            let mut y = bounds.top() + step;
            while y < bounds.bottom() {
                window.paint_quad(fill(
                    Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.))),
                    fade(90.),
                ));
                y += step;
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full();
    div()
        .relative()
        .flex_auto()
        .min_w_0()
        .flex()
        .items_center()
        .pl(ui_px(18.))
        .pr(ui_px(24.))
        .py(ui_px(16.))
        .child(grid)
        .child(
            div()
                .id("start-json-example")
                .test_support()
                .relative()
                .w_full()
                .px(ui_px(18.))
                .py(ui_px(12.))
                .rounded(ui_px(8.))
                .bg(p.panel)
                .border_1()
                .border_color(accent.mix_oklab(p.border, 0.22))
                .font_family(cx.global::<Theme>().mono_font_family.clone())
                .text_size(ui_px(17.))
                .font_weight(FontWeight::MEDIUM)
                .line_height(relative(1.5))
                .text_color(tool_icon_style(Tool::Base64).1)
                .child("{")
                .child(
                    div()
                        .pl(ui_px(20.))
                        .flex()
                        .child(div().text_color(accent).child("\"tool\""))
                        .child(div().text_color(p.text).child(":"))
                        .child(
                            div()
                                .ml(ui_px(8.))
                                .text_color(tool_icon_style(Tool::Json).1)
                                .child("\"DevKit\""),
                        ),
                )
                .child("}"),
        )
}

impl ToolView<'_> {
    pub(super) fn tool_start(&self, cx: &mut Context<Workbench>) -> AnyElement {
        container_query(cx.processor(|this, area: Size<Pixels>, _, cx| {
            this.tool_view().start_content(area.width, cx)
        }))
        .into_any_element()
    }

    fn start_content(&self, width: Pixels, cx: &Context<Workbench>) -> impl IntoElement + use<> {
        let dark = self.dark;
        let p = Palette::new(dark);
        let columns = if width < ui_px(560.) {
            1
        } else if width < ui_px(880.) {
            2
        } else {
            3
        };
        let compact = width < ui_px(610.);
        let (accent, wash) = if !dark && display::custom_palette(dark).is_none() {
            (rgb(0x1664f4).into(), rgb(0xeaf5fd).into())
        } else {
            (p.accent, p.accent.mix_oklab(p.panel, 0.13))
        };
        let button = ButtonCustomVariant::new(cx)
            .color(accent)
            .foreground(if dark { p.background } else { p.panel })
            .hover(accent.darken(0.10))
            .active(accent.darken(0.18));
        let hero = div()
            .id("start-json-panel")
            .test_support()
            .w_full()
            .min_h(ui_px(192.))
            .flex()
            .when(compact, |el| el.flex_col())
            .rounded(ui_px(12.))
            .overflow_hidden()
            .border_1()
            .border_color(accent.mix_oklab(p.panel, 0.31))
            .bg(wash)
            .child(
                div()
                    .w(relative(0.50))
                    .when(compact, |el| el.w_full())
                    .min_w_0()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_start()
                    .justify_center()
                    .pl(ui_px(24.))
                    .pr(ui_px(16.))
                    .py(ui_px(20.))
                    .child(tool_icon(Tool::Json).size(ui_px(32.)))
                    .child(
                        div()
                            .mt(ui_px(6.))
                            .text_size(ui_px(28.))
                            .line_height(relative(1.16))
                            .font_weight(FontWeight::BOLD)
                            .child(tr(Tool::Json.name())),
                    )
                    .child(
                        div()
                            .mt(ui_px(6.))
                            .text_size(ui_px(14.))
                            .line_height(relative(1.4))
                            .text_color(p.text.mix_oklab(p.muted, 0.55))
                            .child(tr("整理 JSON 缩进，查看数据结构。")),
                    )
                    .child(
                        Button::new(("quick-tool", Tool::Json as usize))
                            .custom(button)
                            .bg(accent)
                            .mt(ui_px(14.))
                            .h(ui_px(34.))
                            .px(ui_px(14.))
                            .rounded(ui_px(6.))
                            .accessibility_label(tr("打开 JSON 工具"))
                            .child(
                                div()
                                    .text_size(ui_px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr("打开 JSON 工具")),
                            )
                            .child(Icon::new(assets::IconName::ArrowRight).size(ui_px(15.)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_tool(Tool::Json, window, cx)
                            })),
                    ),
            )
            .child(json_example(p, accent, cx));
        let cards = [
            (Tool::Jwt, "查看令牌声明"),
            (Tool::Mermaid, "绘制与预览图表"),
            (Tool::Config, "转换常用配置格式"),
            (Tool::Base64, "编码或解码文本"),
            (Tool::Diff, "查看两段文本的差异"),
            (Tool::Markdown, "编写与预览文档"),
        ]
        .into_iter()
        .map(|(tool, description)| {
            let (icon, color) = tool_icon_style(tool);
            Button::new(("quick-tool", tool as usize))
                .outline()
                .border_color(p.border.mix_oklab(p.muted, 0.82))
                .accessibility_label(tr(tool.name()))
                .w_full()
                .min_w_0()
                .h(ui_px(68.))
                .px(ui_px(14.))
                .rounded(ui_px(8.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(ui_px(12.))
                        .child(
                            div()
                                .size(ui_px(36.))
                                .flex_none()
                                .rounded(ui_px(7.))
                                .bg(color.opacity(0.09))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::new(icon).size(ui_px(20.)).text_color(color)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(ui_px(3.))
                                .child(
                                    div()
                                        .text_ellipsis()
                                        .text_size(ui_px(14.))
                                        .line_height(relative(1.25))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(tr(tool.name())),
                                )
                                .child(
                                    div()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .line_height(relative(1.35))
                                        .text_color(p.text.mix_oklab(p.muted, 0.5))
                                        .child(tr(description)),
                                ),
                        )
                        .child(
                            Icon::new(assets::IconName::ChevronRight)
                                .size(ui_px(14.))
                                .text_color(p.muted),
                        ),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.open_tool(tool, window, cx)))
        });
        div()
            .id("tools-start")
            .test_support()
            .size_full()
            .overflow_y_scroll()
            .bg(p.panel)
            .child(
                div()
                    .w_full()
                    .max_w(ui_px(1000.))
                    .mx_auto()
                    .px(ui_px(24.))
                    .py(ui_px(32.))
                    .child(hero)
                    .child(
                        div()
                            .mt(ui_px(20.))
                            .mb(ui_px(12.))
                            .text_size(ui_px(18.))
                            .font_weight(FontWeight::BOLD)
                            .child(tr("更多工具")),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(columns)
                            .gap(ui_px(12.))
                            .children(cards),
                    ),
            )
    }
}
