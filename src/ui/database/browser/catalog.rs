use super::*;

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
        connection.browse = ConnectionBrowser {
            expanded: true,
            nodes: (!matches!(
                connection.profile.config.kind(),
                DriverKind::Dameng | DriverKind::SqlServer | DriverKind::Oracle
            ))
            .then(|| connection.connection_queries())
            .into_iter()
            .collect(),
            ..Default::default()
        };
        match Browser::new(
            connection.profile.config.clone(),
            connection.password.clone(),
        ) {
            Ok(session) => connection.browse.session = Some(session),
            Err(error) => {
                connection.browse.error = Some(format!("{error:#}"));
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
        let (request, node_id) = match &object {
            None => {
                if connection.browse.loading {
                    return;
                }
                connection.browse.loading = true;
                connection.browse.error = None;
                let request = match connection.profile.config.kind() {
                    DriverKind::Redis => BrowseRequest::RedisDatabases { only: None },
                    DriverKind::Mysql
                    | DriverKind::Postgres
                    | DriverKind::SqlServer
                    | DriverKind::Oracle => BrowseRequest::Namespaces { database: None },
                    _ => BrowseRequest::Databases,
                };
                (request, None)
            }
            Some(object) => {
                let Some(request) = object.request(connection.profile.config.kind()) else {
                    return;
                };
                let Some(node) = Node::find_mut(&mut connection.browse.nodes, object) else {
                    return;
                };
                if node.loading || !node.can_open {
                    return;
                }
                node.loading = true;
                node.error = None;
                (request, Some(node.id))
            }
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
        &mut self,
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
            && Node::find(&self.browse.nodes, object).map(|node| node.id) != node_id
        {
            return;
        }
        let nodes = self.catalog_nodes(object, request, reply);
        if let Some(object) = object {
            if let Some(node) = Node::find_mut(&mut self.browse.nodes, object) {
                node.loading = false;
                match nodes {
                    Ok(mut children) => {
                        // This reply does not contain the contents of lazily loaded children.
                        for child in children
                            .iter_mut()
                            .filter(|child| !child.loaded && child.object.is_navigation_item())
                        {
                            if let Some(previous) = node
                                .children
                                .iter_mut()
                                .find(|old| old.object == child.object)
                            {
                                previous.system = child.system;
                                std::mem::swap(child, previous);
                            }
                        }
                        node.children = children;
                        node.loaded = true;
                        node.error = None;
                        self.browse.retain_catalog_selection();
                        if let BrowseRequest::Namespaces {
                            database: Some(database),
                        } = request
                        {
                            self.sync_schema_pickers(database, window, cx);
                        }
                    }
                    Err(error) => node.error = Some(error),
                }
            }
        } else {
            self.browse.loading = false;
            match nodes {
                Ok(mut nodes) => {
                    let mut previous = std::mem::take(&mut self.browse.nodes);
                    let queries = (!matches!(
                        self.profile.config.kind(),
                        DriverKind::Dameng | DriverKind::SqlServer | DriverKind::Oracle
                    ))
                    .then(|| {
                        previous
                            .iter()
                            .position(|node| node.object == Object::connection_queries())
                            .map(|index| previous.remove(index))
                            .unwrap_or_else(|| self.connection_queries())
                    });
                    if self.profile.config.kind() != DriverKind::Elasticsearch {
                        let mut previous: BTreeMap<_, _> = previous
                            .into_iter()
                            .filter(|node| matches!(node.object, Object::Database(_)))
                            .map(|node| (node.object.name().to_owned(), node))
                            .collect();
                        for node in &mut nodes {
                            if let Some(mut old) = previous.remove(node.object.name())
                                && node.can_open == old.can_open
                            {
                                old.redis_key_count = node.redis_key_count;
                                old.system = node.system;
                                *node = old;
                            }
                        }
                    }
                    if let Some(queries) = queries {
                        nodes.insert(0, queries);
                    }
                    self.browse.nodes = nodes;
                    self.browse.retain_catalog_selection();
                    self.refresh_database_pickers(window, cx);
                    self.browse.error = None;
                }
                Err(error) => self.browse.error = Some(error),
            }
        }
    }
}
