use super::*;

impl DatabaseState {
    pub(super) fn mongo_document_draft(&self, token: u64) -> Option<&TableDraft> {
        let (_, page) = self.active_data_page(token)?;
        let draft = page.draft.as_ref()?;
        (draft.kind == DriverKind::Mongodb
            && draft.metadata.read_only_reason.is_none()
            && !page.mongo_view
            && !page.object.name.starts_with("system.")
            && !page.busy
            && !page.uncertain
            && page.editor.is_none())
        .then_some(draft)
    }
}
