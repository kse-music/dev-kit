use super::super::{Draft, ToolMemory, Workspace, api_requests, protected::protect};
use super::JWT_DRAFT_BINDING;
use crate::{
    api::SavedApi,
    catalog::Tool,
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
    fn jwt_draft(fields: Option<Fields>) -> Self {
        Self {
            table: table!(protected_tool_drafts, "tool", "ciphertext"),
            key: vec!["jwt".into()],
            fields,
        }
    }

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

#[derive(Default)]
pub(super) struct WorkspaceChanges {
    operations: Vec<Operation>,
    retained_outputs: Vec<crate::api::Request>,
}

impl WorkspaceChanges {
    pub(super) fn between(
        previous: Option<&Workspace>,
        next: &Workspace,
        path: &Path,
    ) -> Result<Self> {
        let mut changes = Self::default();
        let mut before = Rows::default();
        let mut after = Rows::default();
        if let Some(old) = previous {
            state(&mut before, old)?;
        }
        state(&mut after, next)?;
        if previous.is_none_or(|w| w.tool_memory != next.tool_memory) {
            if let Some(old) = previous {
                tool_memory(&mut before, &old.tool_memory)?;
            }
            tool_memory(&mut after, &next.tool_memory)?;
            changes.jwt_draft(previous, next, path)?;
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
            changes.api(previous.map(|w| &w.api), &next.api, &mut before, &mut after)?;
        }
        for (table, rows) in after.0 {
            let mut old = before.0.remove(&table).unwrap_or_default();
            for (key, fields) in rows {
                if old.remove(&key).as_ref() != Some(&fields) {
                    changes.operations.push(Operation {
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
        self.operations
            .extend(rows.into_keys().map(|key| Operation {
                table,
                key,
                fields: None,
            }));
    }

    fn jwt_draft(&mut self, old: Option<&Workspace>, next: &Workspace, path: &Path) -> Result<()> {
        fn draft_to_save(workspace: &Workspace) -> Option<&Draft> {
            workspace
                .tool_draft(Tool::Jwt)
                .filter(|draft| draft.tool == Tool::Jwt && !draft.input.is_empty())
        }

        let draft = draft_to_save(next);
        if old.and_then(draft_to_save) == draft {
            return Ok(());
        }
        let fields = if let Some(draft) = draft {
            let bytes = protect(path, serde_json::to_vec(draft)?, JWT_DRAFT_BINDING, true)
                .context("无法加密 JWT 草稿")?;
            Some(vec![Value::Blob(bytes)])
        } else {
            None
        };
        self.operations.push(Operation::jwt_draft(fields));
        Ok(())
    }

    fn api(
        &mut self,
        old: Option<&SavedApi>,
        next: &SavedApi,
        before: &mut Rows,
        after: &mut Rows,
    ) -> Result<()> {
        if let Some(old) = old {
            api_state(before, old)?;
        }
        api_state(after, next)?;
        let old_layout = old.is_some_and(|old| {
            old.containers == next.containers
                && old.requests.len() == next.requests.len()
                && old
                    .requests
                    .iter()
                    .zip(&next.requests)
                    .all(|(old, next)| old.id == next.id && old.parent == next.parent)
        });
        if !old_layout {
            next.validate()?;
        }
        let names = next.environment_names();
        let old_names = old.map(SavedApi::environment_names).unwrap_or_default();
        if old.is_some_and(|old| {
            old.requests == next.requests
                && old.request_outputs == next.request_outputs
                && old.deferred_outputs == next.deferred_outputs
        }) && old_names == names
        {
            return Ok(());
        }
        let mut previous: BTreeMap<_, _> = old
            .into_iter()
            .flat_map(|old| {
                old.requests.iter().enumerate().map(|(pos, r)| {
                    let result = old.request_outputs.get(&r.id);
                    (
                        r.id.as_str(),
                        (pos, r, result, old.deferred_outputs.contains(&r.id)),
                    )
                })
            })
            .collect();
        let current_ids: std::collections::BTreeSet<_> =
            next.requests.iter().map(|r| r.id.as_str()).collect();
        ensure!(
            next.request_outputs
                .keys()
                .chain(&next.deferred_outputs)
                .all(|id| current_ids.contains(id.as_str())),
            "请求输出缺少对应请求"
        );
        let table = table!(api_request_snapshots, "request_id", "ciphertext");
        for (position, request) in next.requests.iter().enumerate() {
            let output = next.request_outputs.get(&request.id);
            let old = previous.remove(request.id.as_str());
            let same_request = old.is_some_and(|(_, old, _, _)| old == request);
            let same_public = same_request && old_names == names;
            let same_position = old.is_some_and(|(pos, _, _, _)| pos == position);
            let deferred = next.deferred_outputs.contains(&request.id);
            ensure!(!deferred || output.is_none(), "API 请求输出重复");
            let same_output = old.is_some_and(|(_, _, previous, was_deferred)| {
                if deferred {
                    was_deferred || previous.is_some()
                } else {
                    !was_deferred && previous == output
                }
            });
            if same_public && same_position && same_output {
                continue;
            }
            let public = crate::api::disk_request(request, &names);
            let old_public = old.map(|(_, r, _, _)| {
                if same_public {
                    public.clone()
                } else {
                    crate::api::disk_request(r, &old_names)
                }
            });
            if !same_position || old_public.as_ref() != Some(&public) {
                if let Some(((pos, _, _, _), old_public)) = old.zip(old_public.as_ref()) {
                    api_request(before, pos, old_public)?;
                }
                api_request(after, position, &public)?;
            }
            let needed = request != &public
                || output.is_some()
                || deferred
                || !request.path_params.is_empty();
            let existed =
                old.zip(old_public.as_ref())
                    .is_some_and(|((_, r, result, deferred), public)| {
                        r != public || result.is_some() || deferred || !r.path_params.is_empty()
                    });
            if needed && !(existed && same_request && same_output) {
                if deferred {
                    ensure!(same_output, "缺少待保留的 API 请求输出");
                    self.retained_outputs.push(request.clone());
                } else {
                    self.operations
                        .push(snapshot_operation(request, output.map(AsRef::as_ref))?);
                }
            } else if !needed && existed {
                self.operations.push(Operation {
                    table,
                    key: vec![request.id.clone()],
                    fields: None,
                });
            }
        }
        for (id, (position, request, _, _)) in previous {
            api_request(
                before,
                position,
                &crate::api::disk_request(request, &old_names),
            )?;
            self.operations.push(Operation {
                table,
                key: vec![id.to_owned()],
                fields: None,
            });
        }
        Ok(())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.operations.is_empty() && self.retained_outputs.is_empty()
    }

    pub(super) fn apply(&self, db: &Connection) -> Result<()> {
        for request in &self.retained_outputs {
            let (_, output) = super::read::request_snapshot(db, &request.id)?
                .context("缺少待保留的 API 请求快照")?;
            let output = output.context("缺少待保留的 API 请求输出")?;
            snapshot_operation(request, Some(&output))?.execute(db)?;
        }
        for op in &self.operations {
            op.execute(db)
                .with_context(|| format!("写入工作区表 {} 失败", op.table.name))?;
        }
        Ok(())
    }
}

fn snapshot_operation(
    request: &crate::api::Request,
    output: Option<&crate::api::RequestOutput>,
) -> Result<Operation> {
    Ok(Operation {
        table: table!(api_request_snapshots, "request_id", "ciphertext"),
        key: vec![request.id.clone()],
        fields: Some(vec![Value::Blob(api_requests::encode_snapshot(
            request, output,
        )?)]),
    })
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
    let module = if w.module == super::super::Module::Settings {
        super::super::Module::Home
    } else {
        w.module
    };
    rows.add(
        table!(workspace_state, "id", "module dark follow_system_theme palette language sidebar_width font_scale window_width window_height shortcuts database_sidebar_width api_sidebar_width es_index_details_width chat2db_width chat2db_model_id"),
        vec!["1".into()],
        params![
            tag(&module)?, w.dark, w.follow_system_theme,
            g.palette.as_ref().map(tag).transpose()?, tag(&g.language)?,
            g.sidebar_width, g.font_scale,
            w.window_size.map(|s| s.width), w.window_size.map(|s| s.height),
            json(&w.shortcuts)?, w.database_sidebar_width, w.api_sidebar_width, w.es_index_details_width,
            w.chat2db_width, w.chat2db_model_id,
        ],
    )
}

fn tool_memory(rows: &mut Rows, memory: &BTreeMap<Tool, ToolMemory>) -> Result<()> {
    for (tool, memory) in memory {
        let draft = memory
            .last_draft
            .as_ref()
            .filter(|d| d.tool == *tool && !tool.sensitive());
        rows.add(
            table!(tool_memory, "tool", "last_draft editor_sizes diff_sizes"),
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

fn api_state(rows: &mut Rows, api: &SavedApi) -> Result<()> {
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
    for (pos, e) in api.environments.iter().enumerate() {
        let mut variables = e.variables.clone();
        for field in &mut variables {
            field.scrub();
        }
        rows.add(
            table!(api_environments, "id", "position name variables"),
            vec![e.id.clone()],
            params![i64::try_from(pos)?, e.name, json(&variables)?],
        )?;
    }
    for (pos, id) in api.open_tabs.iter().enumerate() {
        rows.add(
            table!(api_open_tabs, "request_id", "position"),
            vec![id.clone()],
            params![i64::try_from(pos)?],
        )?;
    }
    Ok(())
}

fn api_request(rows: &mut Rows, position: usize, request: &crate::api::Request) -> Result<()> {
    rows.add(
        table!(
            api_requests,
            "id",
            "position name parent method url query headers body assertions cookies"
        ),
        vec![request.id.clone()],
        params![
            i64::try_from(position)?,
            request.name,
            request.parent,
            request.method,
            request.url,
            json(&request.query)?,
            json(&request.headers)?,
            json(&request.body)?,
            json(&request.assertions)?,
            request.cookies
        ],
    )
}
