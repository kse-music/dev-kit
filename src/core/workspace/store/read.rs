use super::super::api_requests::SnapshotKey;
use super::super::{Draft, ToolMemory, WindowSize, Workspace, api_requests};
use super::{ES_INDEX_DETAILS_SCHEMA_VERSION, INDEPENDENT_SIDEBAR_SCHEMA_VERSION};
use crate::{
    api::{Container, Environment, History, Request},
    database::{
        ConnectionGroup, ConnectionProfile, DriverKind, ProtectedPassword, SqlDraft,
        TableColumnWidths, catalog::TableRef,
    },
    models::RemoteModel,
    preferences::{
        API_SIDEBAR_WIDTH, CHAT2DB_WIDTH, DATABASE_SIDEBAR_WIDTH, MIN_ES_INDEX_DETAILS_WIDTH,
    },
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, Row};
use serde::de::DeserializeOwned;
use std::{path::Path, sync::Arc};

fn each(db: &Connection, sql: &str, mut visit: impl FnMut(&Row<'_>) -> Result<()>) -> Result<()> {
    let mut statement = db.prepare(sql)?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        visit(row)?;
    }
    Ok(())
}
fn one(db: &Connection, table: &str, visit: impl FnOnce(&Row<'_>) -> Result<()>) -> Result<()> {
    let mut statement = db.prepare(&format!("SELECT * FROM {table} WHERE id=1"))?;
    let mut rows = statement.query([])?;
    visit(rows.next()?.context("缺少工作区状态行")?)
}
fn json<T: DeserializeOwned>(row: &Row<'_>, field: &str) -> Result<T> {
    let value: String = row.get(field)?;
    serde_json::from_str(&value).map_err(|_| anyhow::anyhow!("工作区字段 {field} 格式无效"))
}
fn optional_json<T: DeserializeOwned>(row: &Row<'_>, field: &str) -> Result<Option<T>> {
    let value: Option<String> = row.get(field)?;
    value
        .map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(|_| anyhow::anyhow!("工作区字段 {field} 格式无效"))
}
fn tag<T: DeserializeOwned>(value: String) -> Result<T> {
    serde_json::from_value(value.into()).map_err(|_| anyhow::anyhow!("工作区枚举值无效"))
}
fn timestamp(row: &Row<'_>, field: &str) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
    let s: Option<String> = row.get(field)?;
    Ok(s.map(|v| v.parse()).transpose()?)
}
fn blob(row: &Row<'_>, field: &str) -> Result<Option<String>> {
    Ok(row
        .get::<_, Option<Vec<u8>>>(field)?
        .map(|v| STANDARD.encode(v)))
}

pub(super) fn workspace(db: &Connection, path: &Path, version: i64) -> Result<Workspace> {
    let mut w = Workspace::default();
    one(db, "workspace_state", |r| {
        w.active_tab = r.get("active_tab")?;
        w.module = tag(r.get("module")?)?;
        w.dark = r.get("dark")?;
        w.follow_system_theme = r.get("follow_system_theme")?;
        w.general.palette = r
            .get::<_, Option<String>>("palette")?
            .map(tag)
            .transpose()?;
        w.general.language = tag(r.get("language")?)?;
        w.general.sidebar_width = r.get("sidebar_width")?;
        w.general.font_scale = r.get("font_scale")?;
        w.general.clamp_sizes();
        if version >= INDEPENDENT_SIDEBAR_SCHEMA_VERSION {
            w.database_sidebar_width = r.get::<_, u16>("database_sidebar_width")?.clamp(
                *DATABASE_SIDEBAR_WIDTH.start(),
                *DATABASE_SIDEBAR_WIDTH.end(),
            );
            w.api_sidebar_width = r
                .get::<_, u16>("api_sidebar_width")?
                .clamp(*API_SIDEBAR_WIDTH.start(), *API_SIDEBAR_WIDTH.end());
        } else {
            w.database_sidebar_width = w.general.sidebar_width;
            w.api_sidebar_width = w.general.sidebar_width;
        }
        if version >= ES_INDEX_DETAILS_SCHEMA_VERSION {
            w.es_index_details_width = r
                .get::<_, u16>("es_index_details_width")?
                .max(MIN_ES_INDEX_DETAILS_WIDTH);
        }
        if version > ES_INDEX_DETAILS_SCHEMA_VERSION {
            w.chat2db_width = r
                .get::<_, u16>("chat2db_width")?
                .clamp(*CHAT2DB_WIDTH.start(), *CHAT2DB_WIDTH.end());
            w.chat2db_model_id = r.get("chat2db_model_id")?;
        }
        w.shortcuts = json(r, "shortcuts")?;
        if let Some(width) = r.get("window_width")? {
            w.window_size = Some(WindowSize {
                width,
                height: r.get("window_height")?,
            });
        }
        Ok(())
    })?;
    each(db, "SELECT * FROM tool_tabs ORDER BY position", |r| {
        let draft = Draft {
            id: r.get("id")?,
            tool: tag(r.get("tool")?)?,
            input: r.get("input")?,
            secondary: r.get("secondary")?,
            options: json(r, "options")?,
            comparison_cleared: r.get("comparison_cleared")?,
        };
        ensure!(!draft.tool.sensitive(), "工作区中包含无效的工具草稿");
        w.tabs.push(draft);
        Ok(())
    })?;
    each(db, "SELECT * FROM tool_memory", |r| {
        let tool = tag(r.get("tool")?)?;
        let memory = ToolMemory {
            last_closed: optional_json(r, "last_closed")?,
            editor_sizes: optional_json(r, "editor_sizes")?,
            diff_sizes: optional_json(r, "diff_sizes")?,
        };
        ensure!(
            memory
                .last_closed
                .as_ref()
                .is_none_or(|d| d.tool == tool && !d.tool.sensitive()),
            "工作区工具记忆无效"
        );
        w.tool_memory.insert(tool, memory);
        Ok(())
    })?;
    one(db, "local_model_auth", |r| {
        w.models.local.codex = r.get("codex")?;
        w.models.local.claude = r.get("claude")?;
        Ok(())
    })?;
    each(db, "SELECT * FROM remote_models ORDER BY position", |r| {
        w.models.remote.push(RemoteModel {
            id: r.get("id")?,
            name: r.get("name")?,
            registered_at: r.get::<_, String>("registered_at")?.parse()?,
            config: json(r, "config")?,
            protected_key: blob(r, "protected_key")?,
        });
        Ok(())
    })?;
    database(db, &mut w.database)?;
    api(db, path, &mut w.api)?;
    Ok(w)
}

fn database(db: &Connection, saved: &mut crate::database::SavedDatabase) -> Result<()> {
    one(db, "db_state", |r| {
        saved.active_connection = r.get("active_connection")?;
        saved.sidebar_auto_hide = r.get("sidebar_auto_hide")?;
        Ok(())
    })?;
    each(db, "SELECT * FROM db_groups ORDER BY position", |r| {
        saved.groups.push(ConnectionGroup {
            id: r.get("id")?,
            name: r.get("name")?,
            collapsed: r.get("collapsed")?,
        });
        Ok(())
    })?;
    each(db, "SELECT * FROM db_connections ORDER BY position", |r| {
        let c = ConnectionProfile {
            id: r.get("id")?,
            name: r.get("name")?,
            group: r.get("group_id")?,
            config: json(r, "config")?,
            command: r.get("command")?,
        };
        ensure!(
            c.config.kind() == DriverKind::Elasticsearch || c.command.is_empty(),
            "连接中的请求草稿与驱动类型不符"
        );
        if let Some(p) = blob(r, "password")? {
            saved
                .protected_passwords
                .insert(c.id.clone(), ProtectedPassword(p));
        }
        saved.connections.push(c);
        Ok(())
    })?;
    each(
        db,
        "SELECT * FROM db_queries ORDER BY connection_id,position",
        |r| {
            saved
                .queries
                .entry(r.get("connection_id")?)
                .or_default()
                .push(SqlDraft {
                    id: usize::try_from(r.get::<_, i64>("query_id")?)?,
                    name: r.get("name")?,
                    modified_at: timestamp(r, "modified_at")?,
                    database: r.get("database_name")?,
                    schema: r.get("schema_name")?,
                    command: r.get("command")?,
                });
            Ok(())
        },
    )?;
    each(
        db,
        "SELECT connection_id,widths FROM db_object_widths",
        |r| {
            saved
                .object_column_widths
                .insert(r.get("connection_id")?, json(r, "widths")?);
            Ok(())
        },
    )?;
    each(
        db,
        "SELECT * FROM db_table_widths ORDER BY connection_id,position",
        |r| {
            let schema: String = r.get("schema_name")?;
            let table = TableRef {
                database: r.get("database_name")?,
                schema: r.get::<_, bool>("schema_present")?.then_some(schema),
                name: r.get("table_name")?,
            };
            saved
                .table_widths
                .entry(r.get("connection_id")?)
                .or_default()
                .push(TableColumnWidths {
                    table,
                    widths: json(r, "widths")?,
                });
            Ok(())
        },
    )
}

fn api(db: &Connection, path: &Path, saved: &mut crate::api::SavedApi) -> Result<()> {
    one(db, "api_state", |r| {
        saved.active_request = r.get("active_request")?;
        saved.active_environment = r.get("active_environment")?;
        saved.settings = json(r, "settings")?;
        saved.request_pane_height = r.get("request_pane_height")?;
        saved.response_headers_width = r.get("response_headers_width")?;
        Ok(())
    })?;
    each(db, "SELECT * FROM api_containers ORDER BY position", |r| {
        saved.containers.push(Container {
            id: r.get("id")?,
            parent: r.get("parent")?,
            kind: tag(r.get("kind")?)?,
            name: r.get("name")?,
            description: r.get("description")?,
        });
        Ok(())
    })?;
    each(
        db,
        "SELECT r.*, s.ciphertext FROM api_requests r LEFT JOIN api_request_snapshots s ON s.request_id=r.id ORDER BY r.position",
        |r| {
            let id: String = r.get("id")?;
            let request = if let Some(ciphertext) = r.get("ciphertext")? {
                let (request, output) =
                    api_requests::open(path, SnapshotKey::Request(&id), &id, ciphertext)
                        .context("恢复已保存的 API 请求快照失败")?;
                if let Some(output) = output {
                    saved.request_outputs.insert(id, Arc::new(output));
                }
                request
            } else {
                Request {
                    id,
                    name: r.get("name")?,
                    parent: r.get("parent")?,
                    method: r.get("method")?,
                    url: r.get("url")?,
                    query: json(r, "query")?,
                    headers: json(r, "headers")?,
                    raw_headers: None,
                    body: json(r, "body")?,
                    assertions: json(r, "assertions")?,
                    cookies: r.get("cookies")?,
                }
            };
            saved.requests.push(request);
            Ok(())
        },
    )?;
    each(
        db,
        "SELECT * FROM api_environments ORDER BY position",
        |r| {
            saved.environments.push(Environment {
                id: r.get("id")?,
                name: r.get("name")?,
                variables: json(r, "variables")?,
            });
            Ok(())
        },
    )?;
    each(
        db,
        "SELECT request_id FROM api_open_tabs ORDER BY position",
        |r| {
            saved.open_tabs.push(r.get(0)?);
            Ok(())
        },
    )?;
    each(
        db,
        "SELECT h.*, s.ciphertext FROM api_history h LEFT JOIN api_history_snapshots s ON s.history_id=h.id ORDER BY h.position",
        |r| {
            let id: String = r.get("id")?;
            let summary: Request = json(r, "request")?;
            let ciphertext = r
                .get::<_, Option<Vec<u8>>>("ciphertext")?
                .context("执行历史缺少快照")?;
            let (request, output) =
                api_requests::open(path, SnapshotKey::History(&id), &summary.id, ciphertext)
                    .context("恢复 API 执行历史失败")?;
            saved.history.push(History {
                id,
                timestamp: r.get("timestamp")?,
                request,
                output: Arc::new(output.context("执行历史快照缺少结果")?),
                status: r.get("status")?,
                duration_ms: u64::try_from(r.get::<_, i64>("duration_ms")?)?,
                outcome: r.get("outcome")?,
            });
            Ok(())
        },
    )?;
    saved.validate()
}
