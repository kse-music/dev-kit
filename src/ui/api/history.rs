use super::*;

pub(super) struct HistoryDetail {
    pub(super) section: &'static str,
    pub(super) name: Entity<InputState>,
    pub(super) method: Entity<InputState>,
    pub(super) address: Entity<InputState>,
    pub(super) raw_headers: Entity<EditorState>,
    pub(super) show_raw_headers: bool,
    pub(super) body: Entity<EditorState>,
    pub(super) response: ResponseDisplay,
}

impl Workbench {
    pub(super) fn api_show_history_detail(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.api.saved.history.iter().find(|entry| entry.id == id) else {
            return;
        };
        let request = &entry.request;
        let response = entry.output.response.as_ref();
        let mut view = self.api.saved.settings.response_view.as_str();
        if view == "pretty" && response.is_some_and(response_has_binary_body) {
            view = "hex";
        }
        let mut response_display = ResponseDisplay::new(view, window, cx);
        let result =
            response_display.refresh(response, false, self.preview_directory.path(), window, cx);
        let raw_headers = request
            .raw_headers
            .clone()
            .unwrap_or_else(|| raw_header_text(&request.headers));
        let body = if request.body.kind == BodyKind::Binary {
            request
                .body
                .binary
                .as_deref()
                .map(api::preview::hex)
                .unwrap_or_default()
        } else {
            request.body.text.clone()
        };
        let detail = HistoryDetail {
            section: "Params",
            name: cx.new(|cx| InputState::new(window, cx).default_value(request.name.clone())),
            method: cx.new(|cx| InputState::new(window, cx).default_value(request.method.clone())),
            address: cx
                .new(|cx| InputState::new(window, cx).default_value(request_address(request))),
            raw_headers: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("text")
                    .line_number(false)
                    .default_value(raw_headers)
            }),
            show_raw_headers: request.raw_headers.is_some(),
            body: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(body_language(request.body.kind))
                    .default_value(body)
            }),
            response: response_display,
        };
        self.api.history_detail = Some(detail);
        self.api.selected_history = Some(id.into());
        self.api.message.clear();
        self.api.error = false;
        self.api.result(result);
        self.api.focus(window, cx);
        cx.notify();
    }
}
