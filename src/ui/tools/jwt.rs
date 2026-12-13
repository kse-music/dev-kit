use super::*;
use gpui_kit::component::{Size as ComponentSize, ThemeColor, scroll::ScrollableElement};

pub(super) const PARTS: [&str; 2] = ["header", "payload"];

pub(super) fn result_cards(tab: &Tab, p: Palette, cx: &mut Context<Workbench>) -> impl IntoElement {
    let mut body = div().size_full().bg(p.background);
    if let Some(editors) = &tab.jwt_editors
        && !tab.details.is_null()
    {
        let summary = token_summary(&tab.details["summary"], p, &cx.global::<Theme>().colors);
        let cards = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .children(editors.iter().enumerate().map(|(index, editor)| {
                let key = PARTS[index];
                let (title, marker, copy_label) = if index == 0 {
                    ("Header", "H", "复制 Header JSON")
                } else {
                    ("Payload", "P", "复制 Payload JSON")
                };
                let state = editor.read(cx);
                let rows = state.display_map().wrap_row_count();
                let limited = tab.details[key]
                    .as_str()
                    .is_some_and(|json| json.len() > state.text().len());
                let line_height = ui_px(20.);
                let height =
                    line_height * rows.clamp(2, 18) as f32 + ComponentSize::Medium.input_py() * 2.;
                let tab_id = tab.draft.id.clone();
                div()
                    .id(("jwt-card", index))
                    .test_support()
                    .flex_none()
                    .min_w_0()
                    .rounded_lg()
                    .overflow_hidden()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.panel)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .bg(p.soft)
                            .border_b_1()
                            .border_color(p.border)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size_6()
                                    .rounded_md()
                                    .bg(p.tint)
                                    .text_color(p.accent)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(marker),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                Button::new(("jwt-copy-json", index))
                                    .small()
                                    .outline()
                                    .label(tr("复制 JSON"))
                                    .accessibility_label(tr(copy_label))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let Some(tab) = this
                                            .tools
                                            .tabs
                                            .iter()
                                            .find(|tab| tab.draft.id == tab_id)
                                        else {
                                            return;
                                        };
                                        if let Some(json) = tab.details[key].as_str() {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                json.to_owned(),
                                            ));
                                        }
                                    })),
                            ),
                    )
                    .child(
                        Editor::new(editor)
                            .appearance(false)
                            .bordered(false)
                            .readonly(true)
                            .aria_label(title)
                            .with_size(ComponentSize::Medium)
                            .line_height(line_height)
                            .h(height),
                    )
                    .when(limited, |card| {
                        card.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(p.muted)
                                .px_3()
                                .pb_2()
                                .child(tr("仅显示部分内容，可复制完整 JSON")),
                        )
                    })
            }));
        body = body.child(cards.child(summary));
    } else if !tab.has_input() {
        body = body.child(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.muted)
                .child(tr("输入 JWT 后查看 Header 和 Payload")),
        );
    }
    div().id("jwt-result").test_support().size_full().child(
        body.overflow_y_scrollbar()
            .id(("jwt-result-scroll", tab.input.entity_id())),
    )
}

fn token_summary(summary: &Value, p: Palette, colors: &ThemeColor) -> impl IntoElement {
    let algorithm = summary["algorithm"]
        .as_str()
        .filter(|name| !name.is_empty())
        .unwrap_or(tr("未声明"));
    let token_type = summary["type"]
        .as_str()
        .filter(|name| !name.is_empty())
        .unwrap_or(tr("未声明"));
    let signature = format!("{} {}", summary["signatureBytes"], tr("字节"));
    let claims = summary["claims"].as_array().map_or(&[][..], Vec::as_slice);
    let structure = tr("3 段结构有效");
    div()
        .id("jwt-summary")
        .test_support()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(p.border)
        .bg(p.panel)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .justify_between()
                .gap_2()
                .pb_1()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(150.))
                        .child(
                            div()
                                .text_size(ui_px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("令牌摘要")),
                        )
                        .child(
                            div()
                                .mt_1()
                                .text_size(ui_px(11.))
                                .text_color(p.muted)
                                .child(tr("时间按当前设备时区显示，签名只统计内容长度。")),
                        ),
                )
                .child(
                    div()
                        .id("jwt-summary-structure")
                        .aria_label(structure)
                        .test_support()
                        .flex_none()
                        .rounded_md()
                        .border_1()
                        .border_color(p.border)
                        .px_2()
                        .py_1()
                        .text_size(ui_px(10.))
                        .text_color(p.muted)
                        .child(structure),
                ),
        )
        .children(
            [
                (
                    "jwt-summary-algorithm",
                    tr("签名算法"),
                    algorithm.to_owned(),
                ),
                ("jwt-summary-type", tr("令牌类型"), token_type.to_owned()),
                ("jwt-summary-signature", tr("签名内容"), signature),
            ]
            .into_iter()
            .map(|(id, title, value)| {
                summary_field(p)
                    .child(div().text_size(ui_px(11.)).text_color(p.muted).child(title))
                    .child(
                        div()
                            .id(id)
                            .aria_label(value.clone())
                            .test_support()
                            .truncate()
                            .child(value),
                    )
            }),
        )
        .children(
            claims
                .iter()
                .filter_map(|claim| claim_field(claim, p, colors)),
        )
}

fn claim_field(claim: &Value, p: Palette, colors: &ThemeColor) -> Option<impl IntoElement> {
    let key = claim["claim"].as_str()?;
    let (index, title) = match key {
        "iat" => (0usize, tr("签发时间")),
        "nbf" => (1, tr("最早生效时间")),
        "exp" => (2, tr("过期时间")),
        _ => return None,
    };
    let value = claim["value"].as_f64()?;
    let (status, color) = match claim["status"].as_str()? {
        "已过期" => (tr("已过期"), colors.danger),
        "尚未生效" => (tr("尚未生效"), colors.warning),
        "尚未过期" => (tr("尚未过期"), colors.success),
        "已经生效" => (tr("已经生效"), colors.success),
        _ => (tr("时间声明"), p.muted),
    };
    let datetime = claim["datetime"]
        .as_str()
        .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
        .map_or_else(
            || tr("超出日期范围").to_owned(),
            |time| time.format("%Y/%m/%d %H:%M:%S").to_string(),
        );
    let unix = format!("Unix {value}");
    Some(
        summary_field(p)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(p.muted)
                            .child(format!("{title} · {key}")),
                    )
                    .child(
                        div()
                            .id(("jwt-summary-status", index))
                            .aria_label(status)
                            .test_support()
                            .rounded_full()
                            .bg(color.opacity(0.12))
                            .text_color(color)
                            .px_2()
                            .py_0p5()
                            .text_size(ui_px(10.))
                            .child(status),
                    ),
            )
            .child(
                div()
                    .id(("jwt-summary-time", index))
                    .aria_label(datetime.clone())
                    .test_support()
                    .child(datetime),
            )
            .child(
                div()
                    .id(("jwt-summary-unix", index))
                    .aria_label(unix.clone())
                    .test_support()
                    .text_size(ui_px(10.))
                    .text_color(p.muted)
                    .child(unix),
            ),
    )
}

fn summary_field(p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .bg(p.soft)
}
