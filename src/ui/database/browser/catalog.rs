use super::*;

#[cfg(test)]
mod tests;

impl DatabaseActions<'_> {
    pub(in crate::ui::database) fn start_database_browser(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(connection) = self
            .database
            .connections
            .iter_mut()
            .find(|connection| connection.profile.id == id)
        else {
            return;
        };
        connection.main.tab_order = None;
        connection.browse = ConnectionBrowser::default();
        connection.browse.catalog.expanded = true;
        if let Some(queries) = connection.take_connection_query_folder() {
            connection.browse.catalog.nodes.push(queries);
        }
        match Browser::new(
            connection.profile.config.clone(),
            connection.password.clone(),
        ) {
            Ok(session) => connection.browse.session = Some(session),
            Err(error) => {
                connection.browse.catalog.error = Some(format!("{error:#}"));
                cx.notify();
                return;
            }
        }
        self.load_database_catalog(id.to_string(), None, window, cx);
    }
    pub(in crate::ui::database) fn load_database_catalog(
        &mut self,
        id: String,
        object: Option<Object>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(connection) = self
            .database
            .connections
            .iter_mut()
            .find(|connection| connection.profile.id == id)
        else {
            return;
        };
        if !connection.main.connected {
            return;
        }
        let Some(session) = &connection.browse.session else {
            return;
        };
        let Some((request, node_id)) = connection
            .browse
            .catalog
            .begin_load(connection.profile.config.kind(), object.as_ref())
        else {
            return;
        };
        let response = match session.load(request.clone()) {
            Ok(response) => response,
            Err(error) => {
                connection.apply_catalog(
                    object.as_ref(),
                    node_id,
                    &request,
                    Err(error),
                    window,
                    cx,
                );
                cx.notify();
                return;
            }
        };
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let reply = response
                .await
                .context("数据库浏览线程意外退出")
                .and_then(|reply| reply);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(connection) = this.database.current_connection_mut(&id, generation) else {
                    return;
                };
                connection.apply_catalog(object.as_ref(), node_id, &request, reply, window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl DatabaseConnection {
    fn catalog_nodes(
        &self,
        object: Option<&Object>,
        request: &BrowseRequest,
        reply: anyhow::Result<BrowseReply>,
    ) -> Result<Vec<Node>, String> {
        match reply {
            Ok(BrowseReply::Namespaces(entries)) => {
                let nodes: Vec<_> = entries
                    .into_iter()
                    .map(|entry| {
                        let object = match object {
                            Some(Object::Database(database)) => Object::Schema {
                                database: database.clone(),
                                name: entry.name,
                            },
                            _ => Object::Database(entry.name),
                        };
                        let mut node = Node::new(object);
                        node.system = entry.system;
                        node.can_open = entry.can_open;
                        node
                    })
                    .collect();
                Ok(nodes)
            }
            Ok(BrowseReply::Names(names)) => Ok(match request {
                BrowseRequest::Schemas { database } => postgres::schema_nodes(database, names),
                BrowseRequest::Mongo(
                    devkit::database::catalog::mongo::Operation::ListFunctions(database),
                ) => names
                    .into_iter()
                    .map(|name| {
                        Node::new(Object::CatalogItem {
                            database: database.clone(),
                            section: Section::Functions,
                            procedure: false,
                            name,
                        })
                    })
                    .collect(),
                BrowseRequest::SqliteObjects(kind) => names
                    .into_iter()
                    .map(|name| {
                        Node::new(Object::CatalogItem {
                            database: "main".into(),
                            section: Section::from_sqlite(*kind),
                            procedure: false,
                            name,
                        })
                    })
                    .collect(),
                BrowseRequest::SqlObjects { database, kind } => names
                    .into_iter()
                    .map(|name| {
                        Node::new(Object::CatalogItem {
                            database: database.clone(),
                            procedure: false,
                            section: match kind {
                                SqlObjectKind::View => Section::Views,
                                SqlObjectKind::Function => Section::Functions,
                            },
                            name,
                        })
                    })
                    .collect(),
                _ => names
                    .into_iter()
                    .map(|name| Node::new(Object::Database(name)))
                    .collect(),
            }),
            Ok(BrowseReply::RedisDatabases(databases)) => Ok(databases
                .into_iter()
                .map(|(name, key_count)| {
                    let mut node = Node::new(Object::Database(name));
                    node.redis_key_count = key_count;
                    node
                })
                .collect()),
            Ok(BrowseReply::MysqlViews(views)) => match request {
                BrowseRequest::Mysql(MysqlRequest::Views(database)) => Ok(views
                    .into_iter()
                    .map(|(name, updatable)| {
                        let mut node = Node::new(Object::CatalogItem {
                            database: database.clone(),
                            section: Section::Views,
                            procedure: false,
                            name,
                        });
                        node.details
                            .push(if updatable == "YES" { "是" } else { "否" }.into());
                        node
                    })
                    .collect()),
                _ => Err("目录请求已改变".into()),
            },
            Ok(BrowseReply::MysqlRoutines(routines)) => match request {
                BrowseRequest::Mysql(MysqlRequest::Routines(database)) => Ok(routines
                    .into_iter()
                    .map(|(name, procedure, modified, deterministic, comment)| {
                        let mut node = Node::new(Object::CatalogItem {
                            database: database.clone(),
                            section: Section::Functions,
                            procedure,
                            name,
                        });
                        node.details = vec![
                            modified,
                            if procedure { "存储过程" } else { "函数" }.into(),
                            if deterministic == "YES" { "是" } else { "否" }.into(),
                            comment,
                        ];
                        node
                    })
                    .collect()),
                _ => Err("目录请求已改变".into()),
            },
            Ok(BrowseReply::Tables(tables)) => {
                let mut children: Vec<_> = tables
                    .into_iter()
                    .map(|entry| {
                        let object = match request {
                            BrowseRequest::PgObjects {
                                kind: PgObjectKind::Function,
                                ..
                            } => Object::PgFunction {
                                schema: entry
                                    .table
                                    .schema
                                    .unwrap_or_else(|| entry.table.database.clone()),
                                database: entry.table.database,
                                signature: entry.table.name,
                            },
                            BrowseRequest::PgObjects { kind, .. } => Object::PgRelation {
                                table: entry.table,
                                section: if *kind == PgObjectKind::MaterializedView {
                                    Section::MaterializedViews
                                } else {
                                    Section::Views
                                },
                            },
                            _ => Object::Table(entry.table),
                        };
                        let mut node = Node::new(object);
                        node.details = entry.details;
                        node
                    })
                    .collect();
                let kind = self.profile.config.kind();
                if let Some(Object::Schema { database, name }) = object {
                    children = self.pg_schema_nodes(database, name, children);
                }
                if let BrowseRequest::Tables {
                    database,
                    schema: None,
                } = request
                {
                    if matches!(
                        kind,
                        DriverKind::Mysql | DriverKind::Sqlite | DriverKind::Dameng
                    ) && matches!(object, Some(Object::Database(_)))
                    {
                        children = self.sql_sections(database, children);
                    } else if kind == DriverKind::Mongodb {
                        children = self.mongo_sections(database, children);
                    } else if kind == DriverKind::Redis {
                        children = self.redis_sections(database, children);
                    }
                }
                Ok(children)
            }
            Ok(_) => Err("数据库目录返回了不匹配的结果".into()),
            Err(error) => Err(format!("{error:#}")),
        }
    }

    fn apply_catalog(
        &mut self,
        object: Option<&Object>,
        node_id: Option<u64>,
        request: &BrowseRequest,
        reply: anyhow::Result<BrowseReply>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(object) = object
            && self.browse.catalog.find(object).map(|node| node.id) != node_id
        {
            return;
        }
        let mut nodes = self.catalog_nodes(object, request, reply);
        if let Some(object) = object {
            if self.browse.catalog.finish_branch(object, nodes)
                && let BrowseRequest::Namespaces {
                    database: Some(database),
                } = request
            {
                self.sync_schema_pickers(database, window, cx);
            }
            return;
        }
        if let Ok(nodes) = &mut nodes
            && let Some(queries) = self.take_connection_query_folder()
        {
            nodes.insert(0, queries);
        }
        if self
            .browse
            .catalog
            .finish_root(self.profile.config.kind(), nodes)
        {
            self.refresh_database_pickers(window, cx);
        }
    }

    fn take_connection_query_folder(&mut self) -> Option<Node> {
        if matches!(
            self.profile.config.kind(),
            DriverKind::Dameng | DriverKind::SqlServer | DriverKind::Oracle
        ) {
            return None;
        }
        let nodes = &mut self.browse.catalog.nodes;
        Some(
            if let Some(index) = nodes
                .iter()
                .position(|node| node.object == Object::connection_queries())
            {
                nodes.remove(index)
            } else {
                self.connection_queries()
            },
        )
    }
}
