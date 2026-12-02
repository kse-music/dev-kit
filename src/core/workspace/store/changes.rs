use super::super::api_requests::SnapshotKey;
use super::super::{Draft, Workspace, api_requests};
use crate::{
    api::{History, Request, SavedApi},
    database::{DriverKind, SavedDatabase},
    models::ModelCatalog,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{
    Connection, ToSql, params, params_from_iter,
    types::{ToSqlOutput, Value},
};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

type Key = Vec<String>;
type Fields = Vec<Value>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Table {
    name: &'static str,
    keys: &'static str,
    columns: &'static str,
}

macro_rules! table {
    ($name:ident, $keys:literal, $columns:literal) => {
        Table {
            name: stringify!($name),
            keys: $keys,
            columns: $columns,
        }
    };
}

#[derive(Default)]
struct Rows(BTreeMap<Table, BTreeMap<Key, Fields>>);

impl Rows {
    fn add(&mut self, table: Table, key: Key, fields: &[&dyn ToSql]) -> Result<()> {
        let fields = fields
            .iter()
            .map(|field| {
                Ok(match field.to_sql()? {
                    ToSqlOutput::Borrowed(value) => value.into(),
                    ToSqlOutput::Owned(value) => value,
                    _ => anyhow::bail!("工作区字段类型无效"),
                })
            })
            .collect::<Result<_>>()?;
        ensure!(
            self.0
                .entry(table)
                .or_default()
                .insert(key, fields)
                .is_none(),
            "工作区对象标识重复（{}）",
            table.name
        );
        Ok(())
    }
}

struct Operation {
    table: Table,
    key: Key,
    fields: Option<Fields>,
}

impl Operation {
    fn execute(&self, db: &Connection) -> Result<()> {
        let Table {
            name,
            keys,
            columns,
        } = self.table;
        let keys: Vec<_> = keys.split_whitespace().collect();
        let keys_sql = keys.join(", ");
        if let Some(fields) = &self.fields {
            let columns: Vec<_> = columns.split_whitespace().collect();
            let assignments = columns
                .iter()
                .map(|c| format!("{c}=excluded.{c}"))
                .collect::<Vec<_>>()
                .join(", ");
            let placeholders = vec!["?"; keys.len() + columns.len()].join(", ");
            let sql = format!(
                "INSERT INTO {name} ({keys_sql}, {}) VALUES ({placeholders}) ON CONFLICT ({keys_sql}) DO UPDATE SET {assignments}",
                columns.join(", ")
            );
            let values = self
                .key
                .iter()
                .map(|k| k as &dyn ToSql)
                .chain(fields.iter().map(|v| v as &dyn ToSql));
            db.prepare_cached(&sql)?.execute(params_from_iter(values))?;
        } else {
            let condition = keys
                .iter()
                .map(|c| format!("{c}=?"))
                .collect::<Vec<_>>()
                .join(" AND ");
            db.prepare_cached(&format!("DELETE FROM {name} WHERE {condition}"))?
                .execute(params_from_iter(&self.key))?;
        }
        Ok(())
    }
}

pub(super) struct WorkspaceChanges(Vec<Operation>);

impl WorkspaceChanges {
    pub(super) fn between(
        previous: Option<&Workspace>,
        next: &Workspace,
        path: &Path,
    ) -> Result<Self> {
        let mut changes = Self(Vec::new());
        let mut before = Rows::default();
        let mut after = Rows::default();
        if let Some(old) = previous {
            state(&mut before, old)?;
        }
        state(&mut after, next)?;
        if previous.is_none_or(|w| w.tabs != next.tabs) {
            changes.tabs(previous, next, &mut after)?;
        }
        if previous.is_none_or(|w| w.tool_memory != next.tool_memory) {
            if let Some(old) = previous {
                tool_memory(&mut before, old)?;
            }
            tool_memory(&mut after, next)?;
        }
        if previous.is_none_or(|w| w.database != next.database) {
            if let Some(old) = previous {
                database(&mut before, &old.database)?;
            }
            database(&mut after, &next.database)?;
        }
        if previous.is_none_or(|w| w.models != next.models) {
            if let Some(old) = previous {
                models(&mut before, &old.models)?;
            }
            models(&mut after, &next.models)?;
        }
        if previous.is_none_or(|w| w.api != next.api) {
            next.api.validate()?;
            ensure!(
                next.api.request_outputs.keys().all(|id| next
                    .api
                    .requests
                    .iter()
                    .any(|r| &r.id == id)),
                "请求输出缺少对应请求"
            );
            let clean = next.api.disk_snapshot();
            let old_clean = previous.map(|w| w.api.disk_snapshot());
            if let Some((old, old_clean)) = previous.zip(old_clean.as_ref()) {
                api(&mut before, old_clean, &old.api.history)?;
            }
            api(&mut after, &clean, &next.api.history)?;
            changes.snapshots(
                previous.map(|w| &w.api),
                old_clean.as_ref(),
                &next.api,
                &clean,
                path,
            )?;
            changes.history_snapshots(previous.map(|w| &w.api), &next.api, path)?;
        }
        for (table, rows) in after.0 {
            let mut old = before.0.remove(&table).unwrap_or_default();
            for (key, fields) in rows {
                if old.remove(&key).as_ref() != Some(&fields) {
                    changes.0.push(Operation {
                        table,
                        key,
                        fields: Some(fields),
                    });
                }
            }
            changes.remove(table, old);
        }
        for (table, rows) in before.0 {
            changes.remove(table, rows);
        }
        Ok(changes)
    }

    fn remove(&mut self, table: Table, rows: BTreeMap<Key, Fields>) {
        self.0.extend(rows.into_keys().map(|key| Operation {
            table,
            key,
            fields: None,
        }));
    }

    fn tabs(&mut self, old: Option<&Workspace>, next: &Workspace, rows: &mut Rows) -> Result<()> {
        let table = table!(
            tool_tabs,
            "id",
            "position tool input secondary options comparison_cleared"
        );
        let mut prior = old.map(tab_index).transpose()?.unwrap_or_default();
        for (id, (pos, draft)) in tab_index(next)? {
            if prior.remove(id) == Some((pos, draft)) {
                continue;
            }
            rows.add(
                table,
                vec![id.to_owned()],
                params![
                    i64::try_from(pos)?,
                    tag(&draft.tool)?,
                    draft.input,
                    draft.secondary,
                    json(&draft.options)?,
                    draft.comparison_cleared
                ],
            )?;
        }
        for id in prior.into_keys() {
            self.0.push(Operation {
                table,
                key: vec![id.to_owned()],
                fields: None,
            });
        }
        Ok(())
    }

    fn snapshots(
        &mut self,
        old: Option<&SavedApi>,
        old_clean: Option<&SavedApi>,
        next: &SavedApi,
        clean: &SavedApi,
        path: &Path,
    ) -> Result<()> {
        let table = table!(api_request_snapshots, "request_id", "ciphertext");
        // Keep request-scoped path values in the encrypted snapshot.
        let mut previous = BTreeMap::new();
        if let Some((saved, redacted)) = old.zip(old_clean) {
            for (r, public) in saved.requests.iter().zip(&redacted.requests) {
                let output = saved.request_outputs.get(&r.id);
                if r != public || output.is_some() || !r.path_params.is_empty() {
                    previous.insert(r.id.as_str(), (r, output));
                }
            }
        }
        for (r, public) in next.requests.iter().zip(&clean.requests) {
            let output = next.request_outputs.get(&r.id);
            if r == public && output.is_none() && r.path_params.is_empty() {
                continue;
            }
            if previous.remove(r.id.as_str()) == Some((r, output)) {
                continue;
            }
            let bytes = api_requests::seal(
                path,
                SnapshotKey::Request(&r.id),
                r,
                output.map(|o| o.as_ref()),
            )?;
            self.0.push(Operation {
                table,
                key: vec![r.id.clone()],
                fields: Some(vec![Value::Blob(bytes)]),
            });
        }
        for id in previous.into_keys() {
            self.0.push(Operation {
                table,
                key: vec![id.to_owned()],
                fields: None,
            });
        }
        Ok(())
    }

    fn history_snapshots(
        &mut self,
        old: Option<&SavedApi>,
        next: &SavedApi,
        path: &Path,
    ) -> Result<()> {
        let table = table!(api_history_snapshots, "history_id", "ciphertext");
        let mut previous: BTreeMap<_, _> = old
            .into_iter()
            .flat_map(|api| &api.history)
            .map(|h| (h.id.as_str(), h))
            .collect();
        for entry in &next.history {
            if previous
                .remove(entry.id.as_str())
                .is_some_and(|old| old.output == entry.output && old.request == entry.request)
            {
                continue;
            }
            let bytes = api_requests::seal(
                path,
                SnapshotKey::History(&entry.id),
                &entry.request,
                Some(&entry.output),
            )?;
            self.0.push(Operation {
                table,
                key: vec![entry.id.clone()],
                fields: Some(vec![Value::Blob(bytes)]),
            });
        }
        for id in previous.into_keys() {
            self.0.push(Operation {
                table,
                key: vec![id.into()],
                fields: None,
            });
        }
        Ok(())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn apply(&self, db: &Connection) -> Result<()> {
        for op in &self.0 {
            op.execute(db)
                .with_context(|| format!("写入工作区表 {} 失败", op.table.name))?;
        }
        Ok(())
    }
}

fn json(value: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}
fn tag(value: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_value(value)?
        .as_str()
        .context("工作区标识格式无效")?
        .to_owned())
}
fn blob(value: Option<&str>) -> Result<Option<Vec<u8>>> {
    value
        .map(|v| STANDARD.decode(v))
        .transpose()
        .context("凭据密文编码无效")
}

fn state(rows: &mut Rows, w: &Workspace) -> Result<()> {
    let g = w.general;
    let active = w
        .tabs
        .iter()
        .filter(|t| !t.tool.sensitive())
        .find(|t| Some(&t.id) == w.active_tab.as_ref())
        .or_else(|| w.tabs.iter().find(|t| !t.tool.sensitive()))
        .map(|t| &t.id);
    let module = if w.module == super::super::Module::Settings {
        super::super::Module::Home
    } else {
        w.module
    };
    rows.add(
        table!(workspace_state, "id", "module active_tab dark follow_system_theme palette language sidebar_width font_scale window_width window_height shortcuts database_sidebar_width api_sidebar_width es_index_details_width chat2db_width chat2db_model_id"),
        vec!["1".into()],
        params![
            tag(&module)?, active, w.dark, w.follow_system_theme,
            g.palette.as_ref().map(tag).transpose()?, tag(&g.language)?,
            g.sidebar_width, g.font_scale,
            w.window_size.map(|s| s.width), w.window_size.map(|s| s.height),
            json(&w.shortcuts)?, w.database_sidebar_width, w.api_sidebar_width, w.es_index_details_width,
            w.chat2db_width, w.chat2db_model_id,
        ],
    )
}

fn tab_index(w: &Workspace) -> Result<BTreeMap<&str, (usize, &Draft)>> {
    let mut tabs = BTreeMap::new();
    for (pos, tab) in w.tabs.iter().filter(|t| !t.tool.sensitive()).enumerate() {
        ensure!(
            tabs.insert(tab.id.as_str(), (pos, tab)).is_none(),
            "工具草稿标识重复"
        );
    }
    Ok(tabs)
}

fn tool_memory(rows: &mut Rows, w: &Workspace) -> Result<()> {
    for (tool, memory) in &w.tool_memory {
        let draft = memory
            .last_closed
            .as_ref()
            .filter(|d| d.tool == *tool && !tool.sensitive());
        rows.add(
            table!(tool_memory, "tool", "last_closed editor_sizes diff_sizes"),
            vec![tag(tool)?],
            params![
                draft.map(json).transpose()?,
                memory.editor_sizes.as_ref().map(json).transpose()?,
                memory.diff_sizes.as_ref().map(json).transpose()?
            ],
        )?;
    }
    Ok(())
}

fn database(rows: &mut Rows, db: &SavedDatabase) -> Result<()> {
    rows.add(
        table!(db_state, "id", "sidebar_auto_hide active_connection"),
        vec!["1".into()],
        params![db.sidebar_auto_hide, db.active_connection],
    )?;
    for (pos, g) in db.groups.iter().enumerate() {
        rows.add(
            table!(db_groups, "id", "position name collapsed"),
            vec![g.id.clone()],
            params![i64::try_from(pos)?, g.name, g.collapsed],
        )?;
    }
    ensure!(
        db.protected_passwords
            .keys()
            .all(|id| db.connections.iter().any(|c| &c.id == id)),
        "连接凭据缺少对应连接"
    );
    for (pos, c) in db.connections.iter().enumerate() {
        ensure!(
            c.config.kind() == DriverKind::Elasticsearch || c.command.is_empty(),
            "连接中的请求草稿与驱动类型不符"
        );
        rows.add(
            table!(
                db_connections,
                "id",
                "position name group_id config command password"
            ),
            vec![c.id.clone()],
            params![
                i64::try_from(pos)?,
                c.name,
                c.group,
                json(&c.config)?,
                c.command,
                blob(db.protected_passwords.get(&c.id).map(|p| p.0.as_str()))?
            ],
        )?;
    }
    for (id, drafts) in &db.queries {
        for (pos, d) in drafts.iter().enumerate() {
            let query_id = d.id;
            rows.add(
                table!(
                    db_queries,
                    "connection_id query_id",
                    "position name modified_at database_name schema_name command"
                ),
                vec![id.clone(), i64::try_from(query_id)?.to_string()],
                params![
                    i64::try_from(pos)?,
                    d.name,
                    d.modified_at.map(|t| t.to_rfc3339()),
                    d.database,
                    d.schema,
                    d.command
                ],
            )?;
        }
    }
    for (id, widths) in &db.object_column_widths {
        rows.add(
            table!(db_object_widths, "connection_id", "widths"),
            vec![id.clone()],
            params![json(widths)?],
        )?;
    }
    for (id, tables) in &db.table_widths {
        for (pos, t) in tables.iter().enumerate() {
            let r = &t.table;
            rows.add(
                table!(
                    db_table_widths,
                    "connection_id database_name schema_present schema_name table_name",
                    "position widths"
                ),
                vec![
                    id.clone(),
                    r.database.clone(),
                    u8::from(r.schema.is_some()).to_string(),
                    r.schema.clone().unwrap_or_default(),
                    r.name.clone(),
                ],
                params![i64::try_from(pos)?, json(&t.widths)?],
            )?;
        }
    }
    Ok(())
}

fn models(rows: &mut Rows, m: &ModelCatalog) -> Result<()> {
    rows.add(
        table!(local_model_auth, "id", "codex claude"),
        vec!["1".into()],
        params![m.local.codex, m.local.claude],
    )?;
    for (pos, model) in m.remote.iter().enumerate() {
        rows.add(
            table!(
                remote_models,
                "id",
                "position name registered_at config protected_key"
            ),
            vec![model.id.clone()],
            params![
                i64::try_from(pos)?,
                model.name,
                model.registered_at.to_rfc3339(),
                json(&model.config)?,
                blob(model.protected_key.as_deref())?
            ],
        )?;
    }
    Ok(())
}

fn api(rows: &mut Rows, api: &SavedApi, history: &[History]) -> Result<()> {
    rows.add(
        table!(
            api_state,
            "id",
            "active_request active_environment settings request_pane_height response_headers_width"
        ),
        vec!["1".into()],
        params![
            api.active_request,
            api.active_environment,
            json(&api.settings)?,
            api.request_pane_height,
            api.response_headers_width
        ],
    )?;
    for (pos, c) in api.containers.iter().enumerate() {
        rows.add(
            table!(
                api_containers,
                "id",
                "position name kind parent description"
            ),
            vec![c.id.clone()],
            params![
                i64::try_from(pos)?,
                c.name,
                tag(&c.kind)?,
                c.parent,
                c.description
            ],
        )?;
    }
    for (pos, r) in api.requests.iter().enumerate() {
        rows.add(
            table!(
                api_requests,
                "id",
                "position name parent method url query headers body assertions cookies"
            ),
            vec![r.id.clone()],
            params![
                i64::try_from(pos)?,
                r.name,
                r.parent,
                r.method,
                r.url,
                json(&r.query)?,
                json(&r.headers)?,
                json(&r.body)?,
                json(&r.assertions)?,
                r.cookies
            ],
        )?;
    }
    for (pos, e) in api.environments.iter().enumerate() {
        rows.add(
            table!(api_environments, "id", "position name variables"),
            vec![e.id.clone()],
            params![i64::try_from(pos)?, e.name, json(&e.variables)?],
        )?;
    }
    for (pos, id) in api.open_tabs.iter().enumerate() {
        rows.add(
            table!(api_open_tabs, "request_id", "position"),
            vec![id.clone()],
            params![i64::try_from(pos)?],
        )?;
    }
    for (pos, h) in history.iter().enumerate() {
        let summary = Request {
            id: h.request.id.clone(),
            ..Request::default()
        };
        rows.add(
            table!(
                api_history,
                "id",
                "position timestamp request status duration_ms outcome"
            ),
            vec![h.id.clone()],
            params![
                i64::try_from(pos)?,
                h.timestamp,
                json(&summary)?,
                h.status,
                i64::try_from(h.duration_ms)?,
                h.outcome
            ],
        )?;
    }
    Ok(())
}
