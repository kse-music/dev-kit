use super::{QueryCompletion, Scope, SqlContext, Suggestion, context, tr};
use devkit::database::{
    DriverKind,
    catalog::{
        BrowseReply, BrowseRequest, PgObjectKind, SqlObjectKind, SqliteObjectKind, TableRef,
    },
};
use futures::{
    FutureExt,
    future::{LocalBoxFuture, Shared, join_all},
};
use gpui_kit::AsyncApp;
use lsp_types::CompletionItemKind as Item;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

type Names = Shared<LocalBoxFuture<'static, Rc<Vec<String>>>>;
const FRESHNESS: Duration = Duration::from_secs(30);

struct CachedNames {
    generation: u64,
    request: BrowseRequest,
    hide_system: bool,
    started: Instant,
    names: Names,
}

#[derive(Default)]
pub(super) struct Catalog {
    requests: RefCell<Vec<CachedNames>>,
}

impl Catalog {
    pub(super) fn names(
        &self,
        provider: &QueryCompletion,
        scope: &Scope,
        request: BrowseRequest,
        hide_system: bool,
        cx: &AsyncApp,
    ) -> Names {
        let mut requests = self.requests.borrow_mut();
        let now = Instant::now();
        requests.retain(|entry| {
            entry.generation == scope.generation && now.duration_since(entry.started) < FRESHNESS
        });
        if let Some(entry) = requests
            .iter()
            .find(|entry| entry.request == request && entry.hide_system == hide_system)
        {
            return entry.names.clone();
        }
        let response = provider
            .workbench
            .read_with(cx, |view, _| {
                let (connection, draft) = provider.target(view)?;
                if &Scope::get(connection, draft) != scope {
                    return None;
                }
                Some(connection.browse.session.as_ref()?.load(request.clone()))
            })
            .ok()
            .flatten();
        let Some(response) = response else {
            return futures::future::ready(Rc::default()).boxed_local().shared();
        };
        let pg_functions = provider.kind == DriverKind::Postgres
            && matches!(
                request,
                BrowseRequest::PgObjects {
                    kind: PgObjectKind::Function,
                    ..
                }
            );
        let names = async move {
            let names = match response {
                Ok(reply) => reply
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(|reply| reply),
                Err(error) => Err(error),
            };
            Rc::new(match names {
                Ok(BrowseReply::Names(names)) => names,
                Ok(BrowseReply::Namespaces(schemas)) => schemas
                    .into_iter()
                    .filter(|s| !hide_system || !s.system)
                    .map(|s| s.name)
                    .collect(),
                Ok(BrowseReply::Tables(tables)) => tables
                    .into_iter()
                    .filter_map(|entry| {
                        if pg_functions {
                            context::pg_function_name(&entry.table.name)
                        } else {
                            Some(entry.table.name)
                        }
                    })
                    .collect(),
                Ok(_) => {
                    log::debug!("查询补全收到非预期的目录响应");
                    vec![]
                }
                Err(error) => {
                    log::debug!("无法加载查询补全目录：{error:#}");
                    vec![]
                }
            })
        }
        .boxed_local()
        .shared();
        if requests.len() == 64 {
            requests.remove(0);
        }
        requests.push(CachedNames {
            generation: scope.generation,
            request,
            hide_system,
            started: now,
            names: names.clone(),
        });
        names
    }

    pub(super) async fn suggestions(
        &self,
        provider: &QueryCompletion,
        scope: &Scope,
        mut databases: Vec<String>,
        context: &SqlContext,
        cx: &AsyncApp,
    ) -> Vec<Suggestion> {
        let driver = provider.kind;
        if scope.show_system_objects.is_none()
            && !scope.database.is_empty()
            && !databases.contains(&scope.database)
        {
            databases.push(scope.database.clone());
        }
        let schemas = if matches!(
            driver,
            DriverKind::Postgres | DriverKind::SqlServer | DriverKind::Oracle
        ) && !scope.database.is_empty()
        {
            self.names(
                provider,
                scope,
                if scope.show_system_objects.is_some() {
                    BrowseRequest::Namespaces {
                        database: Some(scope.database.clone()),
                    }
                } else {
                    BrowseRequest::Schemas {
                        database: scope.database.clone(),
                    }
                },
                scope.show_system_objects == Some(false) && context.qualifiers.is_empty(),
                cx,
            )
            .await
        } else {
            Rc::default()
        };
        let mut items = Vec::new();
        let mut namespace = if matches!(driver, DriverKind::SqlServer | DriverKind::Oracle) {
            scope.schema.as_deref().unwrap_or("")
        } else {
            scope.schema.as_deref().unwrap_or(&scope.database)
        };
        if context.qualifiers.is_empty() {
            items.extend(
                databases
                    .into_iter()
                    .map(|name| Suggestion::new(name, Item::MODULE, tr("数据库"))),
            );
            items.extend(
                schemas
                    .iter()
                    .map(|name| Suggestion::new(name, Item::MODULE, tr("模式"))),
            );
        } else if let [name] = context.qualifiers.as_slice()
            && context.alias.is_none()
            && (name == namespace
                || (matches!(driver, DriverKind::Mysql | DriverKind::Dameng)
                    && databases.contains(name))
                || schemas.contains(name))
        {
            namespace = name;
        } else {
            let path = context.alias.as_ref().unwrap_or(&context.qualifiers);
            let Some(table) = relation(driver, scope, path) else {
                return items;
            };
            let owner = format!(
                "{}.{}",
                table.schema.as_deref().unwrap_or(&table.database),
                table.name
            );
            let names = self
                .names(
                    provider,
                    scope,
                    BrowseRequest::ColumnNames { table },
                    false,
                    cx,
                )
                .await;
            return names
                .iter()
                .map(|name| Suggestion::new(name, Item::FIELD, &owner))
                .collect();
        }
        if namespace.is_empty() {
            return items;
        }
        let (database, schema) = if matches!(
            driver,
            DriverKind::Postgres | DriverKind::SqlServer | DriverKind::Oracle
        ) {
            (&scope.database[..], Some(namespace))
        } else {
            (namespace, None)
        };
        if database.is_empty() {
            return items;
        }
        let requests = objects(driver, database, schema);
        let batches = requests.into_iter().map(|(kind, label, request)| {
            let names = self.names(provider, scope, request, false, cx);
            async move {
                let names = names.await;
                let detail = format!("{} · {namespace}", tr(label));
                names
                    .iter()
                    .map(|name| Suggestion::new(name, kind, &detail))
                    .collect::<Vec<_>>()
            }
        });
        items.extend(join_all(batches).await.into_iter().flatten());
        items
    }
}

fn relation(kind: DriverKind, scope: &Scope, path: &[String]) -> Option<TableRef> {
    let database = scope.database.as_str();
    let schema = scope.schema.as_deref();
    let (database, schema, name) = match path {
        [name]
            if schema.is_some() || !matches!(kind, DriverKind::SqlServer | DriverKind::Oracle) =>
        {
            (database, schema, name)
        }
        [namespace, name]
            if matches!(
                kind,
                DriverKind::Postgres | DriverKind::Oracle | DriverKind::SqlServer
            ) =>
        {
            (database, Some(namespace.as_str()), name)
        }
        [namespace, name]
            if matches!(kind, DriverKind::Mysql | DriverKind::Dameng) || namespace == "main" =>
        {
            (namespace.as_str(), None, name)
        }
        [db, schema, name]
            if matches!(kind, DriverKind::Postgres | DriverKind::SqlServer) && db == database =>
        {
            (database, Some(schema.as_str()), name)
        }
        _ => return None,
    };
    (!database.is_empty()).then(|| TableRef {
        database: database.into(),
        schema: schema.map(str::to_owned),
        name: name.clone(),
    })
}

fn objects(
    kind: DriverKind,
    database: &str,
    schema: Option<&str>,
) -> Vec<(Item, &'static str, BrowseRequest)> {
    let mut requests = vec![(
        Item::STRUCT,
        "表",
        BrowseRequest::Tables {
            database: database.into(),
            schema: schema.map(str::to_owned),
        },
    )];
    match kind {
        DriverKind::Mysql => requests.extend([
            (
                Item::INTERFACE,
                "视图",
                BrowseRequest::SqlObjects {
                    database: database.into(),
                    kind: SqlObjectKind::View,
                },
            ),
            (
                Item::FUNCTION,
                "函数",
                BrowseRequest::SqlObjects {
                    database: database.into(),
                    kind: SqlObjectKind::Function,
                },
            ),
        ]),
        DriverKind::SqlServer => {
            if let Some(schema) = schema {
                requests.push((
                    Item::FUNCTION,
                    "函数",
                    BrowseRequest::PgObjects {
                        database: database.into(),
                        schema: schema.into(),
                        kind: PgObjectKind::Function,
                    },
                ));
                requests.push((
                    Item::INTERFACE,
                    "视图",
                    BrowseRequest::PgObjects {
                        database: database.into(),
                        schema: schema.into(),
                        kind: PgObjectKind::View,
                    },
                ));
            }
        }
        DriverKind::Postgres | DriverKind::Dameng | DriverKind::Oracle => {
            let schema = schema.unwrap_or(database);
            requests.extend(
                [
                    (Item::INTERFACE, "视图", PgObjectKind::View),
                    (Item::INTERFACE, "物化视图", PgObjectKind::MaterializedView),
                    (Item::FUNCTION, "函数", PgObjectKind::Function),
                ]
                .into_iter()
                .map(|(item, label, kind)| {
                    (
                        item,
                        label,
                        BrowseRequest::PgObjects {
                            database: database.into(),
                            schema: schema.into(),
                            kind,
                        },
                    )
                }),
            );
        }
        DriverKind::Sqlite => requests.push((
            Item::INTERFACE,
            "视图",
            BrowseRequest::SqliteObjects(SqliteObjectKind::View),
        )),
        _ => {}
    }
    requests
}
