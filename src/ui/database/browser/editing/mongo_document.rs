use super::*;

impl DatabaseState {
    pub(super) fn mongo_document_draft(&self, token: u64) -> Option<&TableDraft> {
        let (_, page) = self.active_data_page(token)?;
        let draft = page.edits.draft()?;
        (draft.kind == DriverKind::Mongodb
            && draft.metadata.read_only_reason.is_none()
            && !page.mongo_view
            && !page.object.name.starts_with("system.")
            && !page.edit_locked()
            && page.editor.is_none())
        .then_some(draft)
    }
}
