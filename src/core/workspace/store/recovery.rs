use super::{HistoryChange, State, Store};
use crate::{database::SavedDatabase, workspace::Workspace};
use anyhow::{Result, bail};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

mod tree;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveConflict {
    Revision,
    Location,
}

impl fmt::Display for SaveConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Revision => "工作区已被其他实例修改，请重新载入后保存",
            Self::Location => "数据目录已由其他实例更改，请重新载入工作区",
        })
    }
}

impl std::error::Error for SaveConflict {}

pub struct Recovery {
    store: Store,
    base: Workspace,
    local: Workspace,
    disk: Workspace,
}

impl Store {
    /// Combine uncommitted saves against the same loaded revision. A newer
    /// edit wins only where the two attempts changed the same object.
    pub fn accumulate_recovery(
        &self,
        previous: &Workspace,
        latest: &Workspace,
    ) -> Result<Workspace> {
        let state = self.lock_state();
        let State::Ready { workspace, .. } = &*state else {
            bail!("工作区没有可用于恢复的已加载版本");
        };
        Ok(Merge::workspaces(workspace, latest, previous, true).0)
    }

    pub fn prepare_recovery(&self, mut local: Workspace) -> Result<Recovery> {
        let mut base = match &*self.lock_state() {
            State::Ready {
                workspace,
                opened_outputs,
                ..
            } => {
                let mut base = (**workspace).clone();
                for (id, output) in opened_outputs {
                    base.api.deferred_outputs.remove(id);
                    base.api.request_outputs.insert(id.clone(), output.clone());
                }
                base
            }
            _ => bail!("工作区没有可用于恢复的已加载版本"),
        };
        let path = match &self.location {
            Some(location) => location.path()?,
            None => self.path.clone(),
        };
        let store = Store {
            location: self.location.clone(),
            ..Store::at(path)
        };
        let disk = store.load()?;
        separate_new_queries(&base.database, &mut local.database, &disk.database);
        // Unopened responses follow disk. A response opened in this instance
        // provides a real baseline for detecting subsequent concurrent edits.
        for id in std::mem::take(&mut local.api.deferred_outputs) {
            if base.api.deferred_outputs.remove(&id)
                && let Some(output) = disk.api.request_outputs.get(&id)
            {
                base.api.request_outputs.insert(id.clone(), output.clone());
            }
            if let Some(output) = base.api.request_outputs.get(&id) {
                local.api.request_outputs.insert(id, output.clone());
            }
        }
        Ok(Recovery {
            store,
            base,
            local,
            disk,
        })
    }
}

// Only independent instances can allocate the same ID to different new queries.
// Repeated saves in this instance must still merge by ID, even after a rename.
fn separate_new_queries(base: &SavedDatabase, local: &mut SavedDatabase, disk: &SavedDatabase) {
    for (connection, queries) in &mut local.queries {
        let Some(remote) = disk.queries.get(connection) else {
            continue;
        };
        let mut added: BTreeMap<_, _> = remote.iter().map(|q| (q.id, q)).collect();
        let mut used: BTreeSet<_> = queries.iter().chain(remote).map(|q| q.id).collect();
        for original in base.queries.get(connection).into_iter().flatten() {
            added.remove(&original.id);
            used.insert(original.id);
        }
        let mut next = 0;
        for query in queries {
            let Some(other) = added.get(&query.id) else {
                continue;
            };
            if query.same_scope(other) && query.name == other.name {
                continue;
            }
            while used.contains(&next) {
                next += 1;
            }
            query.id = next;
            next += 1;
        }
    }
}

impl Recovery {
    pub fn has_conflicts(&self) -> bool {
        self.merge(false).1
    }

    pub fn commit(
        self,
        keep_local: bool,
        history: &[HistoryChange<'_>],
    ) -> Result<(Store, Workspace)> {
        let (merged, _) = self.merge(keep_local);
        self.store.save_with_history(&merged, history)?;
        Ok((self.store, merged))
    }

    fn merge(&self, keep_local: bool) -> (Workspace, bool) {
        Merge::workspaces(&self.base, &self.local, &self.disk, keep_local)
    }
}

struct Merge {
    keep_local: bool,
    conflicts: bool,
}

impl Merge {
    fn workspaces(
        base: &Workspace,
        local: &Workspace,
        disk: &Workspace,
        keep_local: bool,
    ) -> (Workspace, bool) {
        let mut out = disk.clone();
        let mut merge = Merge {
            keep_local,
            conflicts: false,
        };
        macro_rules! fields {
            ($($first:ident $(.$rest:ident)*),+ $(,)?) => {$(
                out.$first$(.$rest)* = merge.choose(
                    &base.$first$(.$rest)*, &local.$first$(.$rest)*, &disk.$first$(.$rest)*,
                ).clone();
            )+};
        }
        fields!(
            dark,
            follow_system_theme,
            general,
            database_sidebar_width,
            api_sidebar_width,
            es_index_details_width,
            chat2db_width,
            chat2db_model_id,
            shortcuts,
            window_size,
            database.sidebar_auto_hide,
            database.active_connection,
            api.active_environment,
            api.active_request,
            api.settings,
            api.request_pane_height,
            api.response_headers_width,
            models.local,
        );
        macro_rules! lists {
            ($($first:ident $(.$rest:ident)* => $key:expr),+ $(,)?) => {$(
                out.$first$(.$rest)* = merge.list(
                    &base.$first$(.$rest)*, &local.$first$(.$rest)*, &disk.$first$(.$rest)*, $key,
                );
            )+};
        }
        lists!(
            api.environments => |item| item.id.clone(),
            api.open_tabs => String::clone,
            models.remote => |item| item.id.clone(),
        );
        merge.resources(base, local, disk, &mut out);
        macro_rules! maps {
            ($($first:ident $(.$rest:ident)*),+ $(,)?) => {$(
                out.$first$(.$rest)* = merge.map(
                    &base.$first$(.$rest)*, &local.$first$(.$rest)*, &disk.$first$(.$rest)*,
                );
            )+};
        }
        maps!(
            tool_memory,
            database.object_column_widths,
            database.table_widths
        );
        out.database
            .table_widths
            .retain(|id, _| out.database.connections.iter().any(|c| c.id == *id));
        out.database
            .object_column_widths
            .retain(|id, _| out.database.connections.iter().any(|c| c.id == *id));
        out.database.active_connection = out
            .database
            .active_connection
            .filter(|id| out.database.connections.iter().any(|c| c.id == *id));
        out.api
            .open_tabs
            .retain(|id| out.api.requests.iter().any(|r| r.id == *id));
        out.api.active_request = out
            .api
            .active_request
            .filter(|id| out.api.open_tabs.contains(id));
        out.api.active_environment = out
            .api
            .active_environment
            .filter(|id| out.api.environments.iter().any(|env| env.id == *id));
        (out, merge.conflicts)
    }

    fn choose<'a, T: PartialEq>(&mut self, base: &'a T, local: &'a T, disk: &'a T) -> &'a T {
        if local == base || local == disk {
            return disk;
        }
        if disk == base {
            return local;
        }
        self.conflicts = true;
        if self.keep_local { local } else { disk }
    }

    fn map<K: Ord + Clone, T: Clone + PartialEq>(
        &mut self,
        base: &BTreeMap<K, T>,
        local: &BTreeMap<K, T>,
        disk: &BTreeMap<K, T>,
    ) -> BTreeMap<K, T> {
        let mut out = disk.clone();
        for key in base.keys().chain(local.keys()) {
            match self.choose(&base.get(key), &local.get(key), &disk.get(key)) {
                Some(value) => {
                    out.insert(key.clone(), (*value).clone());
                }
                None => {
                    out.remove(key);
                }
            }
        }
        out
    }

    fn list<K: Ord + Clone, T: Clone + PartialEq>(
        &mut self,
        base: &[T],
        local: &[T],
        disk: &[T],
        key: impl Fn(&T) -> K,
    ) -> Vec<T> {
        let index = |list: &[T]| {
            list.iter()
                .map(|item| (key(item), item.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        let mut merged = self.map(&index(base), &index(local), &index(disk));
        disk.iter()
            .chain(local)
            .filter_map(|item| merged.remove(&key(item)))
            .collect()
    }
}
