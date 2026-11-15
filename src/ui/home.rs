use super::*;

impl Workbench {
    pub(super) fn home(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let query = self.home_search.read(cx).value().trim().to_lowercase();
        let mut content = div()
            .w_full()
            .max_w(px(840.))
            .mx_auto()
            .px_8()
            .pt(px(64.))
            .pb_6()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.accent)
                    .child("你的本地开发工作台"),
            )
            .child(
                div()
                    .mt_2()
                    .text_size(px(32.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("从这里开始。"),
            )
            .child(
                div()
                    .mt_2()
                    .text_color(p.muted)
                    .child("处理数据、连接数据库，或调试 API。"),
            )
            .child(
                div()
                    .id("home-search")
                    .test_support()
                    .track_focus(&self.home_search.read(cx).focus_handle(cx))
                    .mt_6()
                    .child(
                        Input::new(&self.home_search)
                            .h(px(48.))
                            .prefix(Icon::new(assets::IconName::Search).text_color(p.muted))
                            .suffix(Self::badge("Ctrl K", p)),
                    ),
            );
        if !query.is_empty() {
            let matches = TOOLS
                .iter()
                .copied()
                .filter(|tool| tool.matches(&query))
                .collect::<Vec<_>>();
            let mut results = div()
                .id("home-search-results")
                .test_support()
                .mt_2()
                .p_2()
                .rounded_lg()
                .bg(p.background)
                .border_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .gap_1();
            if matches.is_empty() {
                results = results.child(
                    div()
                        .id("home-search-empty")
                        .test_support()
                        .p_3()
                        .text_color(p.muted)
                        .child("没有匹配的工具，试试其他关键词。"),
                );
            }
            for tool in matches {
                results = results.child(
                    Button::new(("home-result", tool as usize))
                        .accessibility_label(tool.name())
                        .ghost()
                        .w_full()
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .justify_start()
                                .gap_2()
                                .child(Icon::new(tool_icon(tool)).size(px(16.)))
                                .child(div().min_w_0().text_ellipsis().child(tool.name())),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_tool(tool, window, cx);
                        })),
                );
            }
            content = content.child(results);
        }
        content = content
            .child(
                div()
                    .mt_6()
                    .mb_3()
                    .font_weight(FontWeight::MEDIUM)
                    .child("选择工作区"),
            )
            .child(
                div().flex().gap_3().children(
                    [
                        (
                            Module::Tools,
                            assets::IconName::Blocks,
                            "格式化、转换与编码",
                        ),
                        (
                            Module::Database,
                            assets::IconName::Database,
                            "管理连接与执行 SQL",
                        ),
                        (Module::Http, assets::IconName::Send, "构建请求与调试接口"),
                    ]
                    .into_iter()
                    .map(|(module, icon, description)| {
                        div()
                            .id(("home-module", module as usize))
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .p_5()
                            .rounded_lg()
                            .border_1()
                            .border_color(p.border)
                            .bg(p.background)
                            .cursor_pointer()
                            .hover(|style| style.bg(p.soft).border_color(p.accent))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .size(px(34.))
                                    .rounded_md()
                                    .bg(p.tint)
                                    .text_color(p.accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Icon::new(icon).size(px(18.))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(module.name()),
                                    )
                                    .child(
                                        Icon::new(assets::IconName::ArrowUpRight)
                                            .size(px(14.))
                                            .text_color(p.muted),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.muted)
                                    .child(description),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_module(module, window, cx);
                            }))
                    }),
                ),
            )
            .child(
                div()
                    .mt_5()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child("快捷打开"),
                    )
                    .children(
                        [Tool::Json, Tool::Diff, Tool::Base64, Tool::Markdown]
                            .into_iter()
                            .map(|tool| {
                                Button::new(("home-tool", tool as usize))
                                    .label(tool.name())
                                    .icon(Icon::new(tool_icon(tool)))
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_tool(tool, window, cx);
                                    }))
                            }),
                    ),
            );
        div()
            .id("home-workspace")
            .test_support()
            .size_full()
            .overflow_y_scroll()
            .bg(p.panel)
            .flex()
            .flex_col()
            .child(content)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_3()
                    .px_6()
                    .py_4()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Icon::new(assets::IconName::ShieldCheck).size(px(14.)))
                            .child("工具数据在本地处理"),
                    )
                    .child("按 Ctrl K，快速打开工具"),
            )
            .into_any_element()
    }
}
