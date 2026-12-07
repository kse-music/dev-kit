use super::{HistoryChange, State, Store};
use crate::workspace::Workspace;
use anyhow::{Result, bail};
use std::{collections::BTreeMap, fmt};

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
    pub fn prepare_recovery(&self, local: Workspace) -> Result<Recovery> {
        let base = match &*self.lock_state() {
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
        Ok(Recovery {
            store,
            base,
            local,
            disk,
        })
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
        let (base, local, disk) = (&self.base, &self.local, &self.disk);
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
            database.groups => |item| item.id.clone(),
            api.containers => |item| item.id.clone(),
            api.environments => |item| item.id.clone(),
            api.open_tabs => String::clone,
            models.remote => |item| item.id.clone(),
        );
        // Credentials and outputs follow their owning object when an edit conflicts.
        let requests = |w: &Workspace| {
            w.api
                .requests
                .iter()
                .map(|item| {
                    let output = if w.api.deferred_outputs.contains(&item.id) {
                        // An unopened output follows the disk version unless the local edit replaced it.
                        local.api.deferred_outputs.contains(&item.id).then(|| {
                            base.api
                                .request_outputs
                                .get(&item.id)
                                .or_else(|| disk.api.request_outputs.get(&item.id))
                                .cloned()
                        })
                    } else {
                        Some(w.api.request_outputs.get(&item.id).cloned())
                    };
                    (item.clone(), output)
                })
                .collect::<Vec<_>>()
        };
        out.api.requests.clear();
        out.api.request_outputs.clear();
        for (request, output) in
            merge.list(&requests(base), &requests(local), &requests(disk), |item| {
                item.0.id.clone()
            })
        {
            if let Some(output) = output.flatten() {
                out.api.request_outputs.insert(request.id.clone(), output);
            }
            out.api.requests.push(request);
        }
        let connections = |w: &Workspace| {
            w.database
                .connections
                .iter()
                .map(|item| {
                    (
                        item.clone(),
                        w.database.protected_passwords.get(&item.id).cloned(),
                    )
                })
                .collect::<Vec<_>>()
        };
        out.database.connections.clear();
        out.database.protected_passwords.clear();
        for (connection, password) in merge.list(
            &connections(base),
            &connections(local),
            &connections(disk),
            |item| item.0.id.clone(),
        ) {
            if let Some(password) = password {
                out.database
                    .protected_passwords
                    .insert(connection.id.clone(), password);
            }
            out.database.connections.push(connection);
        }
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
        out.database.queries.clear();
        for connection in &out.database.connections {
            let queries = merge.list(
                base.database
                    .queries
                    .get(&connection.id)
                    .map_or(&[], Vec::as_slice),
                local
                    .database
                    .queries
                    .get(&connection.id)
                    .map_or(&[], Vec::as_slice),
                disk.database
                    .queries
                    .get(&connection.id)
                    .map_or(&[], Vec::as_slice),
                |query| query.id,
            );
            if !queries.is_empty() {
                out.database.queries.insert(connection.id.clone(), queries);
            }
        }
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
}

struct Merge {
    keep_local: bool,
    conflicts: bool,
}

impl Merge {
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
