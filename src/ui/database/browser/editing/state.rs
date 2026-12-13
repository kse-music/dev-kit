use super::TableDraft;
use anyhow::{Context as _, Result, ensure};
use devkit::database::{
    ConnectionConfig, DriverKind, ResultSet,
    catalog::{
        TableRef,
        edit::{CommitOutcome, EditMetadata},
        transaction::TableTransaction,
    },
};
use futures::channel::oneshot;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub struct TableEdits {
    data: Option<(ResultSet, u64, bool)>,
    draft: Option<TableDraft>,
    phase: EditPhase,
}

#[derive(Default)]
enum EditPhase {
    #[default]
    Idle,
    Starting(TableTransaction),
    Transaction(TableTransaction),
    Writing(WriteTarget),
    Uncertain,
}

#[derive(Clone, Copy)]
pub(super) enum WriteTarget {
    Batch,
    Record(Option<usize>),
    Transaction,
}

impl TableEdits {
    pub fn data(&self) -> Option<&(ResultSet, u64, bool)> {
        self.data.as_ref()
    }

    pub fn draft(&self) -> Option<&TableDraft> {
        self.draft.as_ref()
    }

    pub fn draft_mut(&mut self) -> Option<&mut TableDraft> {
        match self.phase {
            EditPhase::Idle | EditPhase::Transaction(_) => self.draft.as_mut(),
            _ => None,
        }
    }

    pub fn load_page(
        &mut self,
        kind: DriverKind,
        data: ResultSet,
        page: u64,
        has_more: bool,
        metadata: EditMetadata,
        preserve_pending: bool,
    ) -> Result<()> {
        let mut draft = TableDraft::new(kind, &data, metadata);
        if preserve_pending && let Some(previous) = &self.draft {
            draft.restore_pending(previous)?;
        }
        self.draft = Some(draft);
        self.data = Some((data, page, has_more));
        Ok(())
    }

    pub fn clear_page(&mut self) {
        self.draft = None;
        self.data = None;
    }

    pub fn submitting(&self) -> bool {
        matches!(self.phase, EditPhase::Starting(_) | EditPhase::Writing(_))
    }

    pub fn uncertain(&self) -> bool {
        matches!(self.phase, EditPhase::Uncertain)
    }

    pub fn pending(&self) -> bool {
        self.uncertain() || self.draft.as_ref().is_some_and(TableDraft::pending)
    }

    pub fn transaction(&self) -> Option<&TableTransaction> {
        match &self.phase {
            EditPhase::Transaction(transaction) => Some(transaction),
            _ => None,
        }
    }

    pub(super) fn submittable_draft(&self) -> Option<&TableDraft> {
        self.draft
            .as_ref()
            .filter(|_| matches!(self.phase, EditPhase::Idle))
    }

    pub fn can_start_transaction(&self) -> bool {
        self.submittable_draft().is_some_and(|draft| {
            draft.kind.is_sql() && draft.metadata.read_only_reason.is_none() && !draft.pending()
        })
    }

    pub fn start_transaction(
        &mut self,
        config: ConnectionConfig,
        password: String,
        table: TableRef,
    ) -> Result<oneshot::Receiver<Result<()>>> {
        ensure!(self.can_start_transaction(), "数据页当前无法开始事务");
        let (transaction, ready) = TableTransaction::start(config, password, table)?;
        self.phase = EditPhase::Starting(transaction);
        Ok(ready)
    }

    pub fn transaction_started(&mut self, success: bool) {
        self.phase = match std::mem::take(&mut self.phase) {
            EditPhase::Starting(transaction) if success => EditPhase::Transaction(transaction),
            EditPhase::Starting(_) => EditPhase::Idle,
            current => current,
        };
    }

    pub fn finish_transaction(&mut self, commit: bool) -> Result<oneshot::Receiver<CommitOutcome>> {
        let transaction = self.transaction().context("表事务未开始")?;
        let batch = commit.then(|| {
            self.draft
                .as_ref()
                .map(|draft| (draft.columns(), draft.changes()))
                .unwrap_or_default()
        });
        let response = transaction.finish(batch);
        self.phase = if response.is_ok() {
            EditPhase::Writing(WriteTarget::Transaction)
        } else {
            EditPhase::Idle
        };
        response
    }

    pub(super) fn submit<T>(
        &mut self,
        target: WriteTarget,
        send: impl FnOnce(&TableDraft) -> Result<T>,
    ) -> Result<T> {
        let draft = self.submittable_draft().context("数据页当前不可编辑")?;
        let response = send(draft)?;
        self.phase = EditPhase::Writing(target);
        Ok(response)
    }

    pub fn finish_write(&mut self, outcome: &CommitOutcome) -> bool {
        let EditPhase::Writing(target) = self.phase else {
            return false;
        };
        self.phase = match outcome {
            CommitOutcome::Rejected { .. } => EditPhase::Idle,
            CommitOutcome::Unknown { .. } | CommitOutcome::Partial { .. } => EditPhase::Uncertain,
            CommitOutcome::Committed { .. } => {
                match target {
                    WriteTarget::Batch => self.clear_page(),
                    WriteTarget::Record(Some(row)) => self.remove_committed_row(row),
                    WriteTarget::Record(None) => {}
                    WriteTarget::Transaction => self.draft = None,
                }
                EditPhase::Idle
            }
        };
        true
    }

    fn remove_committed_row(&mut self, row: usize) {
        if let Some(original) = self
            .draft
            .as_mut()
            .and_then(|draft| draft.rows.remove(row).original)
            && let Some((data, _, _)) = &mut self.data
        {
            data.rows.retain(|row| row != &original);
            data.row_count = data.rows.len() as u64;
        }
    }

    #[cfg(test)]
    pub fn simulate_unknown_write(&mut self) {
        self.phase = EditPhase::Writing(WriteTarget::Batch);
        assert!(self.finish_write(&CommitOutcome::Unknown {
            message: "unknown".into()
        }));
    }

    pub fn revert(&mut self) {
        if self.submitting() {
            return;
        }
        if let (Some(draft), Some((data, _, _))) = (&mut self.draft, &self.data) {
            *draft = TableDraft::new(draft.kind, data, draft.metadata.clone());
        }
        if self.uncertain() {
            self.phase = EditPhase::Idle;
        }
    }
}
