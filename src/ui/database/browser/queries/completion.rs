mod catalog;
mod context;
mod mongo;
pub(super) use context::is_simple_read_query;
#[cfg(test)]
mod tests;

use self::{catalog::Catalog, context::SqlContext};
use super::super::{DatabaseConnection, Node, Object, SqlDraft, Workbench, tr};
use crate::ui::CloseOverlay;
use devkit::database::{DriverKind, catalog::quote_identifier};
use futures::future::{Either, select};
use gpui_kit::component::input::{
    CompletionProvider, Enter, Escape, IndentInline, Rope, RopeExt, ShowCompletions,
    highlight_contains,
};
use gpui_kit::{
    App, Context, Div, Entity, EntityId, InteractiveElement, KeyBinding, Stateful, Task,
    WeakEntity, Window, component::input::EditorState,
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, Range, TextEdit,
};
use std::{collections::HashSet, rc::Rc, time::Duration};

gpui_kit::actions!(sql_query, [AcceptCompletion]);

pub(in crate::ui) fn bindings() -> [KeyBinding; 2] {
    let context = Some("SqlQueryEditor > Input");
    [
        KeyBinding::new("ctrl-space", ShowCompletions, context),
        KeyBinding::new("tab", AcceptCompletion, context),
    ]
}

pub(super) fn with_keys(editor: Stateful<Div>, state: &Entity<EditorState>) -> Stateful<Div> {
    let state = state.clone();
    let close_state = state.clone();
    editor
        .key_context("SqlQueryEditor")
        .on_action(move |_: &AcceptCompletion, window, cx| {
            if state.read(cx).completion_menu_state().open {
                window.dispatch_action(
                    Box::new(Enter {
                        secondary: false,
                        shift: false,
                    }),
                    cx,
                );
            } else {
                window.dispatch_action(Box::new(IndentInline), cx);
            }
        })
        .on_action(move |_: &CloseOverlay, window, cx| {
            if close_state.read(cx).completion_menu_state().open {
                window.dispatch_action(Box::new(Escape), cx);
            } else {
                cx.propagate();
            }
        })
}

pub(super) fn supports(kind: DriverKind) -> bool {
    matches!(
        kind,
        DriverKind::Mysql
            | DriverKind::Postgres
            | DriverKind::Dameng
            | DriverKind::Oracle
            | DriverKind::SqlServer
            | DriverKind::Sqlite
            | DriverKind::Mongodb
    )
}

pub(super) fn install(
    editor: &Entity<EditorState>,
    workbench: WeakEntity<Workbench>,
    connection: String,
    query: usize,
    kind: DriverKind,
    cx: &mut Context<Workbench>,
) {
    let provider = Rc::new(QueryCompletion {
        kind,
        workbench,
        connection,
        query,
        editor: editor.entity_id(),
        catalog: Rc::default(),
    });
    editor.update(cx, |state, _| {
        let lsp = state.lsp_mut();
        lsp.completion_provider = Some(provider);
        lsp.set_completion_highlighter(Rc::new(|query, item| {
            highlight_contains(query.rsplit('.').next().unwrap_or_default(), item)
        }));
    });
}

#[derive(Clone)]
struct QueryCompletion {
    kind: DriverKind,
    workbench: WeakEntity<Workbench>,
    connection: String,
    query: usize,
    editor: EntityId,
    catalog: Rc<Catalog>,
}

#[derive(PartialEq, Eq)]
struct Scope {
    generation: u64,
    show_system_objects: Option<bool>,
    database: String,
    schema: Option<String>,
}

impl Scope {
    fn get(connection: &DatabaseConnection, draft: &SqlDraft) -> Self {
        let kind = connection.profile.config.kind();
        Self {
            generation: connection.generation,
            show_system_objects: connection.profile.config.system_objects_visibility(),
            database: if kind == DriverKind::Sqlite {
                "main".into()
            } else {
                draft.database.clone()
            },
            schema: if kind == DriverKind::Postgres {
                Some(draft.schema.clone().unwrap_or_else(|| "public".into()))
            } else if kind == DriverKind::Oracle {
                draft.schema.clone()
            } else {
                None
            },
        }
    }
}

impl QueryCompletion {
    fn target<'a>(&self, view: &'a Workbench) -> Option<(&'a DatabaseConnection, &'a SqlDraft)> {
        let connection =
            &view.database.connections[view.database.connection_index(&self.connection)?];
        let pane = connection.query_tabs.get(&self.query)?;
        (connection.main.connected
            && !pane.switching_database
            && pane.editor.entity_id() == self.editor)
            .then_some(connection)
            .zip(connection.queries.current.get(&self.query))
    }
}

impl CompletionProvider for QueryCompletion {
    fn is_completion_trigger(&self, _: usize, input: &str, _: &mut App) -> bool {
        if self.kind == DriverKind::Mongodb {
            mongo::trigger(input)
        } else {
            input == "." || (!input.is_empty() && input.chars().all(context::word_char))
        }
    }

    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        if self.kind == DriverKind::Mongodb {
            return mongo::complete(self, text, offset, cx);
        }
        let kind = self.kind;
        let sql = text.to_string();
        let Some(context) = SqlContext::at(&sql, offset, kind) else {
            return Task::ready(Ok(CompletionResponse::Array(vec![])));
        };
        let range = Range::new(
            text.offset_to_position(context.edit.start),
            text.offset_to_position(context.edit.end),
        );
        let provider = self.clone();
        cx.spawn(async move |cx| {
            let candidates = static_candidates(kind, &context);
            let metadata = provider
                .workbench
                .read_with(cx, |view, _| {
                    let (connection, draft) = provider.target(view)?;
                    let scope = Scope::get(connection, draft);
                    let namespaces = connection
                        .browse
                        .nodes
                        .iter()
                        .filter(|node| {
                            node.can_open
                                && (!context.qualifiers.is_empty() || connection.visible_node(node))
                        })
                        .filter_map(|node: &Node| match &node.object {
                            Object::Database(name) => Some(name.clone()),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    Some((scope, namespaces))
                })
                .ok()
                .flatten();
            let entries = if let Some((scope, namespaces)) = metadata {
                let load = provider
                    .catalog
                    .suggestions(&provider, &scope, namespaces, &context, cx);
                let prefix = context.prefix.to_lowercase();
                let has_static_match = candidates
                    .iter()
                    .any(|item| item.name.to_lowercase().contains(&prefix));
                let objects = if has_static_match {
                    // Keep keywords available when a remote catalog is slow. A later
                    // request can reuse the receivers already queued in the cache.
                    let timeout = cx.background_executor().timer(Duration::from_millis(150));
                    match select(Box::pin(load), Box::pin(timeout)).await {
                        Either::Left((items, _)) => items,
                        Either::Right(_) => Vec::new(),
                    }
                } else {
                    load.await
                };
                let current = provider
                    .workbench
                    .read_with(cx, |view, _| {
                        provider
                            .target(view)
                            .map(|(connection, draft)| Scope::get(connection, draft))
                    })
                    .ok()
                    .flatten();
                if current.as_ref() != Some(&scope) {
                    return Ok(CompletionResponse::Array(vec![]));
                }
                candidates.into_iter().chain(objects).collect()
            } else {
                candidates
            };
            Ok(CompletionResponse::Array(items(
                kind, context, range, entries,
            )))
        })
    }
}

#[derive(Clone)]
struct Suggestion {
    name: String,
    kind: CompletionItemKind,
    detail: String,
}

impl Suggestion {
    fn new(name: impl Into<String>, kind: CompletionItemKind, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind,
            detail: detail.into(),
        }
    }
}

fn items(
    driver: DriverKind,
    context: SqlContext,
    range: Range,
    entries: Vec<Suggestion>,
) -> Vec<CompletionItem> {
    let prefix = context.prefix.to_lowercase();
    let mut matches: Vec<_> = entries
        .into_iter()
        .filter_map(|entry| {
            let name = entry.name.to_lowercase();
            let position = name.find(&prefix)?;
            let priority = if context.relation {
                !matches!(
                    entry.kind,
                    CompletionItemKind::STRUCT | CompletionItemKind::INTERFACE
                )
            } else {
                entry.kind != CompletionItemKind::KEYWORD
            };
            Some(((position != 0, priority, position, name), entry))
        })
        .collect();
    matches.sort_by(|(a, _), (b, _)| a.cmp(b));
    let mut seen = HashSet::new();
    matches
        .into_iter()
        .filter_map(|(_, entry)| {
            if !seen.insert((entry.name.clone(), entry.detail.clone())) {
                return None;
            }
            let plain_sql = entry.kind == CompletionItemKind::KEYWORD
                || (entry.kind == CompletionItemKind::FUNCTION && entry.detail == tr("内置函数"));
            let name = &entry.name;
            let quote = !plain_sql
                && (context.quoted
                    || !context::bare_identifier(name)
                    || (driver == DriverKind::Postgres && name.chars().any(char::is_uppercase))
                    || (matches!(driver, DriverKind::Dameng | DriverKind::Oracle)
                        && name.chars().any(char::is_lowercase))
                    || KEYWORDS
                        .split_ascii_whitespace()
                        .any(|word| word.eq_ignore_ascii_case(name)));
            Some(CompletionItem {
                label: entry.name.clone(),
                kind: Some(entry.kind),
                detail: Some(entry.detail),
                text_edit: Some(
                    TextEdit::new(
                        range,
                        if quote {
                            quote_identifier(driver, name)
                        } else {
                            entry.name
                        },
                    )
                    .into(),
                ),
                ..Default::default()
            })
        })
        .take(80)
        .collect()
}

const KEYWORDS: &str = "ADD ALL ALTER AND AS ASC BEGIN BETWEEN BY CASE CHECK COLLATE COLUMN COMMIT
    CONSTRAINT CREATE CROSS CURRENT_DATE CURRENT_TIME CURRENT_TIMESTAMP DATABASE DEFAULT DELETE DESC
    DISTINCT DROP ELSE END EXCEPT EXISTS FALSE FETCH FOREIGN FROM FULL GRANT GROUP HAVING IN INDEX
    INNER INSERT INTERSECT INTO IS JOIN LEFT LIKE LIMIT NOT NULL OFFSET ON OR ORDER OUTER OVER
    PARTITION PRIMARY REFERENCES REVOKE RIGHT ROLLBACK ROWS SELECT SET TABLE THEN TRIGGER TRUE UNION
    UNIQUE UPDATE USING VALUES VIEW WHEN WHERE WINDOW WITH";

fn static_candidates(kind: DriverKind, context: &SqlContext) -> Vec<Suggestion> {
    if !context.qualifiers.is_empty() || context.quoted {
        return Vec::new();
    }
    let functions = "ABS AVG COALESCE COUNT DENSE_RANK FIRST_VALUE LAG LAST_VALUE LEAD LENGTH
        LOWER MAX MIN NULLIF RANK REPLACE ROUND ROW_NUMBER SUBSTR SUM TRIM UPPER";
    let (keywords, dialect) = match kind {
        DriverKind::SqlServer => (
            "TOP OFFSET FETCH APPLY OUTPUT DECLARE",
            "DB_NAME GETDATE ISNULL STRING_AGG SYSDATETIME",
        ),
        DriverKind::Oracle | DriverKind::Dameng => (
            "EXPLAIN MATERIALIZED ROWNUM SCHEMA TRUNCATE",
            "DECODE INSTR LISTAGG NVL SYSDATE SYS_CONTEXT TO_CHAR TO_DATE",
        ),
        DriverKind::Mysql => (
            "ANALYZE DESCRIBE EXPLAIN KEY OPTIMIZE RECURSIVE REPLACE SHOW TRUNCATE USE",
            "CONCAT CONCAT_WS CURDATE DATE_ADD DATE_FORMAT DATEDIFF GROUP_CONCAT IF IFNULL
                JSON_ARRAY JSON_EXTRACT JSON_OBJECT NOW REGEXP_REPLACE STR_TO_DATE SUBSTRING UUID",
        ),
        DriverKind::Postgres => (
            "ANALYZE DISTINCT EXPLAIN ILIKE LATERAL MATERIALIZED RECURSIVE RETURNING SCHEMA TRUNCATE VACUUM",
            "ARRAY_AGG CONCAT DATE_PART DATE_TRUNC EXTRACT GENERATE_SERIES JSON_AGG JSONB_AGG
                JSONB_BUILD_OBJECT NOW REGEXP_REPLACE STRING_AGG SUBSTRING TO_CHAR TO_DATE UNNEST",
        ),
        DriverKind::Sqlite => (
            "ANALYZE ATTACH DETACH EXPLAIN GLOB PRAGMA RECURSIVE RETURNING VACUUM",
            "CHANGES DATE DATETIME GROUP_CONCAT IFNULL INSTR JSON_ARRAY JSON_EXTRACT JSON_OBJECT
                JULIANDAY LAST_INSERT_ROWID PRINTF RANDOM STRFTIME TIME TOTAL TYPEOF UNIXEPOCH",
        ),
        _ => ("", ""),
    };
    KEYWORDS
        .split_ascii_whitespace()
        .chain(keywords.split_ascii_whitespace())
        .map(|name| Suggestion::new(name, CompletionItemKind::KEYWORD, tr("关键字")))
        .chain(
            functions
                .split_ascii_whitespace()
                .chain(dialect.split_ascii_whitespace())
                .map(|name| Suggestion::new(name, CompletionItemKind::FUNCTION, tr("内置函数"))),
        )
        .collect()
}
