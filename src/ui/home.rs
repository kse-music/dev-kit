use super::*;
use gpui_kit::component::button::ButtonCustomVariant;

impl Workbench {
    pub(super) fn home(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        div()
            .id("home-workspace")
            .test_support()
            .size_full()
            .overflow_y_scroll()
            .bg(p.background)
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .max_w(px(1120.))
                    .mx_auto()
                    .px_8()
                    .pt_8()
                    .pb_6()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(self.home_overview(p, cx))
                    .child(self.home_workspaces(p, cx))
                    .child(Self::home_shortcuts(p, cx)),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .px_6()
                    .py_3()
                    .text_size(ui_px(11.))
                    .text_color(p.muted)
                    .child(Icon::new(assets::IconName::ShieldCheck).size(px(14.)))
                    .child(tr("工具数据在本地处理")),
            )
            .into_any_element()
    }

    fn home_overview(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let query = self.home_search.read(cx).value().trim().to_lowercase();
        div()
            .id("home-overview")
            .test_support()
            .flex()
            .items_start()
            .gap_8()
            .p_6()
            .rounded_xl()
            .border_1()
            .border_color(p.border)
            .bg(linear_gradient(
                110.,
                linear_color_stop(p.tint, 0.),
                linear_color_stop(p.panel, 1.),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(ui_px(32.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("开发工作台")),
                    )
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(tr("查找工具、管理数据库连接、调试 API。")),
                    )
                    .child(
                        div()
                            .id("home-search")
                            .test_support()
                            .track_focus(&self.home_search.read(cx).focus_handle(cx))
                            .mt_3()
                            .child(
                                Input::new(&self.home_search)
                                    .h(px(42.))
                                    .bg(p.panel)
                                    .prefix(Icon::new(assets::IconName::Search).text_color(p.muted))
                                    .suffix(Self::badge(self.shortcut_label(Shortcut::Search), p)),
                            ),
                    )
                    .when(!query.is_empty(), |column| {
                        column.child(Self::home_search_results(&query, p, cx))
                    }),
            )
            .child(Self::home_example(self.workspace.dark))
            .into_any_element()
    }

    fn home_search_results(query: &str, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut matches = TOOLS
            .iter()
            .copied()
            .filter(move |tool| tool_matches(*tool, query))
            .peekable();
        div()
            .id("home-search-results")
            .test_support()
            .p_1()
            .rounded_lg()
            .bg(p.panel)
            .border_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .gap_1()
            .when(matches.peek().is_none(), |results| {
                results.child(
                    div()
                        .id("home-search-empty")
                        .test_support()
                        .p_2()
                        .text_color(p.muted)
                        .child(tr("没有匹配的工具，试试其他关键词。")),
                )
            })
            .children(matches.map(|tool| {
                Button::new(("home-result", tool as usize))
                    .accessibility_label(tr(tool.name()))
                    .ghost()
                    .w_full()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Icon::new(tool_icon(tool)).size(px(16.)))
                            .child(div().min_w_0().text_ellipsis().child(tr(tool.name()))),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_tool(tool, window, cx);
                    }))
            }))
            .into_any_element()
    }

    fn home_example(dark: bool) -> AnyElement {
        let line = |number: &'static str, code: Div| {
            div()
                .flex()
                .gap_3()
                .child(div().text_color(rgb(0xa0b1c9)).child(number))
                .child(code)
        };
        div()
            .id("home-example")
            .test_support()
            .w(px(248.))
            .mt_1()
            .flex_none()
            .rounded_lg()
            .border_1()
            .border_color(rgb(0x3c4c65))
            .bg(rgb(if dark { 0x182230 } else { 0x21324c }))
            .text_color(rgb(0xe2ecfb))
            .font_family("Consolas")
            .text_size(ui_px(11.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(rgb(0x3c4c65))
                    .child(
                        Icon::new(assets::IconName::Braces)
                            .size(px(13.))
                            .text_color(rgb(0xa9c9ff)),
                    )
                    .child("example.json"),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .line_height(px(15.))
                    .child(line("1", div().child("{")))
                    .children(
                        [
                            ("2", "tools", "JSON"),
                            ("3", "database", "SQL"),
                            ("4", "api", "HTTP"),
                        ]
                        .into_iter()
                        .map(|(number, key, value)| {
                            line(
                                number,
                                div()
                                    .pl_3()
                                    .flex()
                                    .child(
                                        div().text_color(rgb(0xa9c9ff)).child(format!("\"{key}\"")),
                                    )
                                    .child(": ")
                                    .child(
                                        div()
                                            .text_color(rgb(0xa8e0cd))
                                            .child(format!("\"{value}\"")),
                                    )
                                    .when(key != "api", |row| row.child(",")),
                            )
                        }),
                    )
                    .child(line("5", div().child("}"))),
            )
            .into_any_element()
    }

    fn home_workspaces(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let dark = self.workspace.dark;
        let entries = [
            (
                Module::Tools,
                assets::IconName::Blocks,
                "格式化、转换与编辑",
                "JSON · Base64 · 文本比较",
                p.tint,
                p.accent,
            ),
            (
                Module::Database,
                assets::IconName::Database,
                "管理连接与执行查询",
                "MySQL · PostgreSQL · SQLite 等",
                rgb(if dark { 0x274039 } else { 0xe6f3ed }).into(),
                rgb(if dark { 0x93d8c0 } else { 0x216f5c }).into(),
            ),
            (
                Module::Http,
                assets::IconName::Send,
                "构建请求与调试接口",
                "请求库 · 环境 · 历史",
                rgb(if dark { 0x392f50 } else { 0xf0ecfa }).into(),
                rgb(if dark { 0xc6b4f0 } else { 0x6547a0 }).into(),
            ),
        ];
        let card_style = ButtonCustomVariant::new(cx)
            .color(p.panel)
            .foreground(p.text)
            .hover(p.soft)
            .active(p.tint);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(ui_px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("工作区")),
            )
            .child(div().flex().gap_3().children(entries.into_iter().map(
                |(module, icon, description, note, tint, accent)| {
                    Button::new(("home-module", module as usize))
                        .accessibility_label(tr(module.name()))
                        .custom(card_style)
                        .flex_1()
                        .min_w_0()
                        .h(px(148.))
                        .p_4()
                        .rounded(px(9.))
                        .border_1()
                        .border_color(p.border)
                        .cursor_pointer()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .size(px(33.))
                                                .rounded_md()
                                                .bg(tint)
                                                .text_color(accent)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(Icon::new(icon).size(px(18.))),
                                        )
                                        .child(
                                            Icon::new(assets::IconName::ArrowUpRight)
                                                .size(px(14.))
                                                .text_color(p.muted),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_size(ui_px(15.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(tr(module.name())),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(12.))
                                                .text_color(p.muted)
                                                .child(tr(description)),
                                        ),
                                )
                                .child(
                                    div()
                                        .pt_2()
                                        .border_t_1()
                                        .border_color(p.border)
                                        .text_size(ui_px(11.))
                                        .text_color(p.muted)
                                        .text_ellipsis()
                                        .child(tr(note)),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_module(module, window, cx);
                        }))
                },
            )))
    }

    fn home_shortcuts(p: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(ui_px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("常用工具")),
                    )
                    .child(
                        Button::new("home-all-tools")
                            .label(tr("全部工具"))
                            .child(Icon::new(assets::IconName::ArrowRight).size(px(14.)))
                            .ghost()
                            .small()
                            .text_color(p.accent)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_module(Module::Tools, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .p_1()
                    .rounded_lg()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.panel)
                    .children(
                        [Tool::Json, Tool::Diff, Tool::Base64, Tool::Markdown]
                            .into_iter()
                            .map(|tool| {
                                Button::new(("home-tool", tool as usize))
                                    .accessibility_label(tr(tool.name()))
                                    .ghost()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(36.))
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                Icon::new(tool_icon(tool))
                                                    .size(px(15.))
                                                    .text_color(p.accent),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_ellipsis()
                                                    .child(tr(tool.name())),
                                            ),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_tool(tool, window, cx);
                                    }))
                            }),
                    ),
            )
    }
}
