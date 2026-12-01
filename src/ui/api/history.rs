use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HistorySection {
    Body,
    ResponseHeaders,
    SentHeaders,
    Params,
    RequestHeaders,
    RequestBody,
    Assertions,
}

impl HistorySection {
    pub(super) const TABS: [(Self, &'static str); 7] = [
        (Self::Body, "响应正文"),
        (Self::ResponseHeaders, "响应头"),
        (Self::SentHeaders, "发送头"),
        (Self::Params, "Params"),
        (Self::RequestHeaders, "Headers"),
        (Self::RequestBody, "Body"),
        (Self::Assertions, "断言"),
    ];

    fn text(self, entry: &api::History) -> Result<String> {
        let request = &entry.request;
        let output = entry.output.as_deref();
        let response = output.and_then(|o| o.response.as_ref());
        Ok(match self {
            Self::Params => format!(
                "{} {}\n\n{}",
                request.method,
                request.url,
                field_lines(&request.query)
            ),
            Self::RequestHeaders => request
                .raw_headers
                .clone()
                .unwrap_or_else(|| field_lines(&request.headers)),
            Self::RequestBody => match request.body.kind {
                BodyKind::None => tr("无正文").into(),
                BodyKind::Urlencoded | BodyKind::Multipart => field_lines(&request.body.fields),
                BodyKind::Binary => request
                    .body
                    .binary
                    .as_ref()
                    .map(|bytes| api::preview::hex(bytes))
                    .or_else(|| {
                        request
                            .body
                            .path
                            .as_ref()
                            .map(|path| path.display().to_string())
                    })
                    .unwrap_or_default(),
                _ => request.body.text.clone(),
            },
            Self::Assertions => serde_json::to_string_pretty(&serde_json::json!({
                "assertions": request.assertions,
                "results": output.map(|o| &o.verdicts),
            }))?,
            Self::Body | Self::ResponseHeaders | Self::SentHeaders => match response {
                None if output.is_none() => tr("旧版历史仅保存了执行摘要。").into(),
                None => output
                    .and_then(|o| o.error.clone())
                    .unwrap_or_else(|| tr("未收到响应").into()),
                Some(r) if self == Self::ResponseHeaders => r
                    .headers
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                Some(r) if self == Self::SentHeaders => raw_header_text(&r.sent_headers),
                Some(r) if response_has_binary_body(r) => api::preview::hex(&r.body),
                Some(r) => r.text(),
            },
        })
    }
}

fn field_lines(fields: &[ApiField]) -> String {
    fields
        .iter()
        .map(|field| {
            let prefix = if field.enabled { "" } else { "[ ] " };
            let mut line = format!("{prefix}{}: {}", field.name, field.value);
            if field.file {
                if let Some(path) = &field.path {
                    line.push_str(&path.display().to_string());
                }
                for value in [&field.filename, &field.content_type] {
                    if !value.is_empty() {
                        line.push_str(&format!(" ({value})"));
                    }
                }
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) struct HistoryDetail {
    pub(super) section: HistorySection,
    pub(super) content: Entity<EditorState>,
}

impl Workbench {
    pub(super) fn api_show_history_detail(
        &mut self,
        id: &str,
        section: HistorySection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.api.saved.history.iter().find(|entry| entry.id == id) else {
            return;
        };
        let text = match section.text(entry) {
            Ok(text) => text,
            Err(error) => {
                self.api.result(Err(error.context("读取执行详情失败")));
                cx.notify();
                return;
            }
        };
        let content = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("text")
                .line_number(false)
                .default_value(text)
        });
        content.read(cx).focus_handle(cx).focus(window, cx);
        self.api.history_detail = Some(HistoryDetail { section, content });
        self.api.selected_history = Some(id.into());
        self.api.message.clear();
        self.api.error = false;
        cx.notify();
    }
}
