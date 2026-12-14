use super::PostgresDriver;
use crate::database::catalog::edit::EditMetadata;
use crate::database::catalog::{
    BrowseReply, BrowseRequest, CatalogEntry, CatalogNamespace, ChatSchema, PgCatalogChange,
    PgObjectKind, SqlObjectKind, TableRef, data_page,
    mysql_catalog::{Find, Operator},
    quote_identifier, select_page, sql_data_page,
};
use crate::database::{Cell, ConnectionType, DriverKind, QUERY_TIMEOUT, ResultSet};
use anyhow::{Context, Result, ensure};
use tokio_postgres::error::SqlState;

fn sql_state(error: &anyhow::Error) -> Option<&SqlState> {
    error.downcast_ref::<tokio_postgres::Error>()?.code()
}

fn kingbase_namespace_sql(schemas: bool, prefix: &str, privileges: &str, object: &str) -> String {
    if schemas {
        // Bootstrap OIDs and extension membership distinguish installed schemas from user namesakes.
        format!("SELECT n.nspname::text, CASE WHEN lower(n.nspname::text) <> 'public' AND (
                    n.oid < 16384 OR
                    (n.nspowner = 10 AND n.nspname::text ~ '^(sys|pg)_(toast_)?temp_[0-9]+$') OR
                    EXISTS (SELECT 1 FROM {prefix}_catalog.{prefix}_depend d JOIN {prefix}_catalog.{prefix}_extension e
                            ON d.refobjid=e.oid AND d.refclassid='{prefix}_catalog.{prefix}_extension'::regclass
                            WHERE d.classid='{prefix}_catalog.{prefix}_namespace'::regclass AND d.objid=n.oid AND d.deptype='e'
                            AND lower(e.extname::text) IN ('sysaudit','sysmac','syslogical','sys_hm','mdsys')))
                    THEN '1' ELSE '0' END FROM {prefix}_catalog.{prefix}_namespace n
                 WHERE {privileges}.has_schema_privilege({object}, 'USAGE'::text) ORDER BY n.nspname")
    } else {
        format!("SELECT datname::text, CASE WHEN oid < 16384 AND lower(datname::text) IN
                    ('template0','template1','security','test','kingbase','postgres') THEN '1' ELSE '0' END,
                    CASE WHEN datallowconn THEN '1' ELSE '0' END FROM {prefix}_catalog.{prefix}_database
                 WHERE datconnlimit <> -2 AND {privileges}.has_database_privilege({object}, 'CONNECT'::text) ORDER BY datname")
    }
}

impl PostgresDriver {
    fn namespaces(&mut self, schemas: bool) -> Result<BrowseReply> {
        if self.connection_type == ConnectionType::Kingbase {
            let name = if schemas {
                "n.nspname::text"
            } else {
                "datname::text"
            };
            let mut read = |prefix, privileges, object| {
                self.metadata(
                    &kingbase_namespace_sql(schemas, prefix, privileges, object),
                    &[],
                )
            };
            let native = match read("sys", "sys_catalog", "oid") {
                Err(error) if sql_state(&error) == Some(&SqlState::UNDEFINED_FUNCTION) => {
                    read("sys", "sys_catalog", name)
                }
                result => result,
            };
            let rows = native.or_else(|error| {
                let prefix = match sql_state(&error) {
                    // Native catalog views can coexist with pg_catalog privilege functions.
                    Some(&SqlState::UNDEFINED_FUNCTION) => "sys",
                    Some(&SqlState::UNDEFINED_TABLE | &SqlState::INVALID_SCHEMA_NAME) => "pg",
                    _ => return Err(error),
                };
                read(prefix, "pg_catalog", name)
                    .with_context(|| format!("金仓原生目录查询失败（{error:#}），兼容查询也失败"))
            })?;
            return Ok(BrowseReply::Namespaces(CatalogNamespace::from_rows(rows)?));
        }
        let sql = if schemas {
            "SELECT nspname::text, CASE WHEN left(nspname, 3)='pg_' OR nspname='information_schema'
                THEN '1' ELSE '0' END FROM pg_catalog.pg_namespace
             WHERE pg_catalog.has_schema_privilege(oid, 'USAGE') ORDER BY nspname"
        } else {
            // In older clusters initdb assigned bootstrap OIDs below FirstNormalObjectId (16384).
            "SELECT datname::text, CASE WHEN oid IN (1,4,5) OR
                (oid < 16384 AND datname IN ('postgres','template0','template1')) THEN '1' ELSE '0' END,
                CASE WHEN datallowconn THEN '1' ELSE '0' END
             FROM pg_catalog.pg_database WHERE datconnlimit <> -2 AND pg_catalog.has_database_privilege(oid,'CONNECT')
             ORDER BY datname"
        };
        Ok(BrowseReply::Namespaces(CatalogNamespace::from_rows(
            self.metadata(sql, &[])?,
        )?))
    }

    fn find_rows(
        &mut self,
        table: &TableRef,
        page: u64,
        find: &Find,
        view: bool,
    ) -> Result<BrowseReply> {
        let mut editing = self.edit_metadata(table)?;
        if view {
            editing.read_only_reason = Some("PostgreSQL 视图为只读".into());
        }
        let sql = find_statement(table, &editing, find)?;
        select_page(self, &sql, page, editing)
    }

    fn edit_view(
        &mut self,
        table: &crate::database::catalog::TableRef,
        view: &crate::database::catalog::view_editor::SqlView,
        explain: Option<bool>,
        replace: bool,
    ) -> Result<BrowseReply> {
        let schema = table.schema.as_deref().context("缺少 PostgreSQL 模式")?;
        let search_path = format!(
            "SET LOCAL search_path TO {}, pg_catalog",
            quote_identifier(DriverKind::Postgres, schema)
        );
        let sql = if let Some(explain) = explain {
            view.preview_sql(DriverKind::Postgres, explain)?
        } else {
            view.create_sql(DriverKind::Postgres, table, replace)?
        };
        let response = self
            .runtime
            .block_on(async {
                tokio::time::timeout(QUERY_TIMEOUT, async {
                    let tx = self
                        .client
                        .build_transaction()
                        .read_only(explain.is_some())
                        .start()
                        .await?;
                    tx.batch_execute(&search_path).await?;
                    let statement = tx.prepare(&sql).await?;
                    if explain.is_none() {
                        tx.execute(&statement, &[]).await?;
                        tx.commit().await?;
                        return Ok(BrowseReply::TableChanged);
                    }
                    // Parse/prepare first so preview cannot contain a second command.
                    let mut result = ResultSet {
                        columns: statement
                            .columns()
                            .iter()
                            .map(|col| col.name().to_owned())
                            .collect(),
                        ..Default::default()
                    };
                    for item in tx.simple_query(&sql).await? {
                        if let tokio_postgres::SimpleQueryMessage::Row(row) = item {
                            result.push(
                                (0..row.len())
                                    .map(|i| {
                                        row.get(i).map_or(Cell::Null, |value| {
                                            Cell::Text(value.to_owned())
                                        })
                                    })
                                    .collect(),
                            );
                        }
                    }
                    tx.rollback().await?;
                    Ok::<_, tokio_postgres::Error>(BrowseReply::ViewPreview(result))
                })
                .await
            })
            .context("视图操作超时，请刷新目录核对")?;
        response.map_err(|error| {
            if let Some(server) = error.as_db_error() {
                let message = format!("{}（SQLSTATE {}）", server.message(), server.code().code());
                anyhow::Error::new(error).context(message)
            } else {
                anyhow::Error::new(error)
            }
        })
    }

    fn catalog_ddl(&mut self, sql: &str) -> Result<()> {
        self.runtime
            .block_on(async {
                tokio::time::timeout(QUERY_TIMEOUT, self.client.batch_execute(sql)).await
            })
            .context("PostgreSQL 操作超时，执行结果未确认，请刷新目录核对")?
            .map_err(|error| {
                if let Some(db_error) = error.as_db_error() {
                    let message = format!(
                        "{}（SQLSTATE {}）",
                        db_error.message(),
                        db_error.code().code()
                    );
                    anyhow::Error::new(error).context(message)
                } else {
                    anyhow::Error::new(error)
                }
            })?;
        Ok(())
    }

    pub(super) fn metadata(
        &mut self,
        sql: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<ResultSet> {
        let rows = self
            .runtime
            .block_on(async {
                tokio::time::timeout(QUERY_TIMEOUT, self.client.query(sql, params)).await
            })
            .context("读取 PostgreSQL 目录超时")??;
        // Prepared statements retain the column names even for an empty result.
        let columns = if let Some(row) = rows.first() {
            row.columns()
                .iter()
                .map(|column| column.name().to_string())
                .collect()
        } else {
            let statement = self
                .runtime
                .block_on(async {
                    tokio::time::timeout(QUERY_TIMEOUT, self.client.prepare(sql)).await
                })
                .context("读取 PostgreSQL 列信息超时")??;
            statement
                .columns()
                .iter()
                .map(|column| column.name().to_string())
                .collect()
        };
        let values = rows
            .into_iter()
            .map(|row| {
                (0..row.len())
                    .map(|index| {
                        Ok(row
                            .try_get::<_, Option<String>>(index)?
                            .map(Cell::Text)
                            .unwrap_or(Cell::Null))
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(ResultSet {
            columns,
            row_count: values.len() as u64,
            rows: values,
            ..Default::default()
        })
    }
    pub(super) fn names(
        &mut self,
        sql: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<Vec<String>> {
        let data = self.metadata(sql, params)?;
        data.rows
            .into_iter()
            .map(|row| match row.into_iter().next() {
                Some(Cell::Text(value)) => Ok(value),
                _ => anyhow::bail!("数据库目录返回了无效名称"),
            })
            .collect()
    }
    pub(super) fn browse_request(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        match request {
            BrowseRequest::OracleRoutine { .. } | BrowseRequest::SchemaChat { .. } => anyhow::bail!("此操作仅支持 Oracle"),
            BrowseRequest::ElasticsearchIndex { .. } => anyhow::bail!("此操作仅适用于 Elasticsearch"),
            BrowseRequest::CreateSqlView { table, view, replace } => self.edit_view(table, view, None, *replace),
            BrowseRequest::PreviewSqlView { table, view, explain } => self.edit_view(table, view, Some(*explain), false),
            BrowseRequest::SqliteObjects(_) | BrowseRequest::SqliteFind { .. } | BrowseRequest::SqliteDefinition { .. } | BrowseRequest::SqliteDesignTables { .. } | BrowseRequest::SqliteDump { .. } | BrowseRequest::SqliteTransfer { .. } => anyhow::bail!("此操作仅支持 SQLite"),
            BrowseRequest::Mysql(_) => anyhow::bail!("此操作仅支持 MySQL"),
            BrowseRequest::PgDump {table,path,data}=>{self.dump_table(table,path,*data)?;Ok(BrowseReply::PgExported)}
            BrowseRequest::PgTransfer { table, transfer } => self.transfer_table(table, transfer),
            BrowseRequest::MysqlTransfer { .. } => anyhow::bail!("此操作仅支持 MySQL"),
            BrowseRequest::Design { table } => Ok(BrowseReply::Design(Box::new(self.table_design(table)?))),
            BrowseRequest::ColumnNames { table } => {
                let schema = table.schema.as_ref().context("请选择 PostgreSQL schema")?;
                Ok(BrowseReply::Names(self.names(
                    "SELECT a.attname::text FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid=a.attrelid
                     JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=$1 AND c.relname=$2
                     AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum", &[schema, &table.name])?))
            }
            BrowseRequest::Databases => Ok(BrowseReply::Names(self.names("SELECT datname FROM pg_catalog.pg_database WHERE datallowconn AND NOT datistemplate AND has_database_privilege(oid, 'CONNECT') ORDER BY datname", &[])?)),
            BrowseRequest::ChangeTable { table, change } => self.change_table(table, change),
            BrowseRequest::Mongo(_) | BrowseRequest::MongoFind { .. } | BrowseRequest::MongoSeek { .. } => anyhow::bail!("此操作仅支持 MongoDB"),
            BrowseRequest::RedisDatabases { .. } | BrowseRequest::RedisScan { .. } => anyhow::bail!("此操作仅支持 Redis"),
            BrowseRequest::Namespaces { database } => self.namespaces(database.is_some()),
            BrowseRequest::Schemas { .. } => Ok(BrowseReply::Names(self.names("SELECT nspname FROM pg_catalog.pg_namespace WHERE left(nspname, 3) <> 'pg_' AND nspname <> 'information_schema' AND has_schema_privilege(oid, 'USAGE') ORDER BY nspname", &[])?)),
            BrowseRequest::ChatSchema { .. } => {
                let rows = self.metadata(
                    "SELECT n.nspname::text, c.relname::text,
                            pg_catalog.obj_description(c.oid, 'pg_class'),
                            a.attname::text,
                            CASE WHEN a.attnum IS NOT NULL THEN pg_catalog.format_type(a.atttypid, a.atttypmod) END,
                            pg_catalog.col_description(c.oid, a.attnum)
                     FROM pg_catalog.pg_class c
                     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                     LEFT JOIN pg_catalog.pg_attribute a
                       ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
                      AND pg_catalog.has_column_privilege(c.oid, a.attnum, 'SELECT')
                     WHERE c.relkind IN ('r','p','f')
                       AND left(n.nspname, 3) <> 'pg_' AND n.nspname <> 'information_schema'
                       AND pg_catalog.has_schema_privilege(n.oid, 'USAGE')
                       AND (a.attnum IS NOT NULL OR pg_catalog.has_table_privilege(c.oid, 'SELECT'))
                     ORDER BY n.nspname, c.relname, a.attnum",
                    &[],
                )?;
                Ok(BrowseReply::ChatSchema(ChatSchema::from_rows(DriverKind::Postgres, rows)?))
            }
            BrowseRequest::PgObjects { database, schema, kind } => {
                if *kind == PgObjectKind::Function {
                    let routines = self.metadata(
                        "SELECT pg_catalog.format('%I.%I(%s)', n.nspname, p.proname,
                            pg_catalog.oidvectortypes(p.proargtypes)), '函数'::text,
                            p.procost::text, p.prorows::text, pg_catalog.pg_get_function_arguments(p.oid),
                            pg_catalog.pg_get_function_result(p.oid), l.lanname::text
                         FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
                         JOIN pg_catalog.pg_language l ON l.oid = p.prolang
                         WHERE n.nspname = $1 AND p.prokind IN ('f','w') AND has_function_privilege(p.oid, 'EXECUTE') ORDER BY 1",
                        &[schema],
                    )?;
                    return Ok(BrowseReply::Tables(routines.rows.into_iter().map(|row| {
                        CatalogEntry::new(database, Some(schema), row[0].text(),
                            row[1..].iter().map(Cell::text).collect())
                    }).collect()));
                }
                let kind = if *kind == PgObjectKind::View { "v" } else { "m" };
                let rows = self.metadata(
                    "SELECT c.relname::text, pg_catalog.pg_get_userbyid(c.relowner),
                        COALESCE(pg_catalog.obj_description(c.oid, 'pg_class'), '')
                     FROM pg_catalog.pg_class c
                     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                     WHERE n.nspname = $1 AND c.relkind::text = $2 AND has_table_privilege(c.oid, 'SELECT') ORDER BY 1",
                    &[schema, &kind],
                )?;
                Ok(BrowseReply::Tables(rows.rows.into_iter().map(|row| CatalogEntry::new(
                    database, Some(schema), row[0].text(), vec![row[1].text(), row[2].text()]
                )).collect()))
            }
            BrowseRequest::PgRelation { table, page } => {
                let editing = EditMetadata {
                    read_only_reason: Some("PostgreSQL 视图为只读".into()),
                    ..EditMetadata::default()
                };
                data_page(self, DriverKind::Postgres, table, *page, editing)
            }
            BrowseRequest::PgFind { table, page, find, view } => {
                self.find_rows(table, *page, find, *view)
            }
            BrowseRequest::PgFunction { signature, .. } => {
                let mut definitions = self.names(
                    "SELECT pg_catalog.pg_get_functiondef(p.oid) FROM pg_catalog.pg_proc p
                     WHERE p.oid = pg_catalog.to_regprocedure($1) AND p.prokind IN ('f','w')
                     AND has_function_privilege(p.oid, 'EXECUTE')",
                    &[signature],
                )?;
                Ok(BrowseReply::Definition(definitions.pop().context("找不到函数或没有查看权限")?))
            }
            BrowseRequest::PgViewDefinition { table, materialized } => {
                let schema = table.schema.as_deref().context("缺少模式名称")?;
                let kind = if *materialized { "m" } else { "v" };
                let sql = self.names(
                    "SELECT pg_catalog.pg_get_viewdef(c.oid, false)
                     FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
                     WHERE n.nspname=$1 AND c.relname=$2 AND c.relkind::text=$3",
                    &[&schema, &table.name, &kind],
                )?.pop().context("视图不存在或无法读取定义")?;
                let name = table.qualified_name(DriverKind::Postgres)?;
                let prefix = if *materialized { "CREATE MATERIALIZED VIEW" } else { "CREATE OR REPLACE VIEW" };
                Ok(BrowseReply::Definition(format!("{prefix} {name} AS\n{}", sql.trim())))
            }
            BrowseRequest::PgRoutineCall { signature, .. } => {
                let sql = self.names(
                    "SELECT 'SELECT ' || CASE WHEN p.prokind = 'w' THEN '' ELSE '* FROM ' END ||
                         pg_catalog.format('%I.%I(%s)', n.nspname, p.proname,
                             COALESCE((SELECT pg_catalog.string_agg('NULL::' || pg_catalog.format_type(t, NULL), ', ' ORDER BY position)
                                       FROM pg_catalog.unnest(p.proargtypes::oid[]) WITH ORDINALITY types(t, position)), ''))
                         || CASE WHEN p.prokind = 'w' THEN ' OVER ();' ELSE ';' END
                     FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace
                     WHERE p.oid=pg_catalog.to_regprocedure($1) AND p.prokind IN ('f','w')
                       AND has_function_privilege(p.oid, 'EXECUTE')",
                    &[signature],
                )?.pop().context("找不到函数或没有执行权限")?;
                Ok(BrowseReply::Definition(format!("-- 请填入参数值后运行。\n{sql}")))
            }
            BrowseRequest::DropView { table, materialized } => {
                let kind = if *materialized { "MATERIALIZED VIEW" } else { "VIEW" };
                let name = table.qualified_name(DriverKind::Postgres)?;
                self.catalog_ddl(&format!("DROP {kind} {name}"))?;
                Ok(BrowseReply::TableChanged)
            }
            BrowseRequest::PgDropFunction { signature, .. } => {
                let name = self.names(
                    "SELECT pg_catalog.format('%I.%I(%s)', n.nspname, p.proname,
                             pg_catalog.pg_get_function_identity_arguments(p.oid))
                     FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace
                     WHERE p.oid=pg_catalog.to_regprocedure($1) AND p.prokind IN ('f','w')
                       AND left(n.nspname, 3)<>'pg_' AND n.nspname<>'information_schema'",
                    &[signature],
                )?.pop().context("找不到可删除的函数")?;
                self.catalog_ddl(&format!("DROP FUNCTION {name}"))?;
                Ok(BrowseReply::TableChanged)
            }
            BrowseRequest::PgChange { database, change } => {
                let target = if database.is_some() { "SCHEMA" } else { "DATABASE" };
                let identifier = |name: &str| -> Result<String> {
                    ensure!(!name.trim().is_empty() && !name.contains('\0'), "请输入有效的 PostgreSQL 对象名称");
                    Ok(quote_identifier(DriverKind::Postgres, name))
                };
                let new_identifier = |name: &str| -> Result<String> {
                    ensure!(name.len() <= 63, "PostgreSQL 名称最多 63 个 UTF-8 字节");
                    identifier(name)
                };
                let sql = match change {
                    PgCatalogChange::Create { name } => format!("CREATE {target} {}", new_identifier(name)?),
                    PgCatalogChange::Rename { name, new_name } => format!("ALTER {target} {} RENAME TO {}", identifier(name)?, new_identifier(new_name)?),
                    PgCatalogChange::Drop { name } => format!("DROP {target} {}", identifier(name)?),
                };
                self.catalog_ddl(&sql)?;
                Ok(BrowseReply::TableChanged)
            }
            BrowseRequest::SqlObjects { kind, .. } => {
                let sql = match kind {
                    SqlObjectKind::View => "SELECT format('%I.%I', n.nspname, c.relname) FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('v','m') AND left(n.nspname, 3) <> 'pg_' AND n.nspname <> 'information_schema' AND has_schema_privilege(n.oid, 'USAGE') AND has_table_privilege(c.oid, 'SELECT') ORDER BY 1",
                    SqlObjectKind::Function => "SELECT format('%I.%I(%s)', n.nspname, p.proname, pg_catalog.pg_get_function_identity_arguments(p.oid)) FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace WHERE p.prokind IN ('f','w') AND left(n.nspname, 3) <> 'pg_' AND n.nspname <> 'information_schema' AND has_schema_privilege(n.oid, 'USAGE') AND has_function_privilege(p.oid, 'EXECUTE') ORDER BY 1",
                };
                Ok(BrowseReply::Names(self.names(sql, &[])?))
            }
            BrowseRequest::Tables { database, schema } => {
                let schema = schema.as_ref().context("请选择 PostgreSQL schema")?;
                let rows = self.metadata(
                    "SELECT c.relname::text, c.reltuples::bigint::text, pg_catalog.obj_description(c.oid, 'pg_class')
                     FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                     WHERE n.nspname = $1 AND c.relkind IN ('r','p') ORDER BY c.relname",
                    &[schema],
                )?;
                Ok(BrowseReply::Tables(CatalogEntry::from_rows(database, Some(schema), rows)?))
            }
            BrowseRequest::Data { table, page } => {
                let editing = self.edit_metadata(table)?;
                data_page(self, DriverKind::Postgres, table, *page, editing)
            }
            BrowseRequest::SqlSeek { table, page, find, boundary, backwards } => {
                if *find != Find::default() {
                    return self.find_rows(table, *page, find, false);
                }
                let editing = self.edit_metadata(table)?;
                sql_data_page(self, DriverKind::Postgres, table, *page, editing, Some((boundary, *backwards)))
            }
            BrowseRequest::Commit { table, columns, changes } => Ok(BrowseReply::Commit(self.commit_edits(table, columns, changes, false))),
            BrowseRequest::Structure { table } => {
                let schema = table.schema.as_ref().context("请选择 PostgreSQL schema")?;
                let columns = self.metadata("SELECT a.attname AS \"字段\", pg_catalog.format_type(a.atttypid, a.atttypmod) AS \"类型\", CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END AS \"允许NULL\", CASE WHEN EXISTS (SELECT 1 FROM pg_catalog.pg_index i CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY k(attnum, pos) WHERE i.indrelid = c.oid AND i.indisprimary AND k.pos <= i.indnkeyatts AND a.attnum = k.attnum) THEN 'PRI' ELSE '' END AS \"键\", pg_catalog.pg_get_expr(d.adbin, d.adrelid) AS \"默认值\", CASE a.attidentity WHEN 'a' THEN 'GENERATED ALWAYS' WHEN 'd' THEN 'GENERATED BY DEFAULT' ELSE '' END AS \"扩展\", pg_catalog.col_description(c.oid, a.attnum) AS \"注释\" FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid = a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum", &[schema, &table.name])?;
                ensure!(!columns.rows.is_empty(), "表不存在或无权读取其结构");
                let indexes = self.metadata("SELECT ix.relname AS \"索引\", CASE WHEN i.indisunique THEN '是' ELSE '否' END AS \"唯一\", CASE WHEN i.indisprimary THEN '是' ELSE '否' END AS \"主键\", pg_catalog.pg_get_indexdef(i.indexrelid) AS \"定义\" FROM pg_catalog.pg_index i JOIN pg_catalog.pg_class c ON c.oid = i.indrelid JOIN pg_catalog.pg_class ix ON ix.oid = i.indexrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relname = $2 ORDER BY ix.relname", &[schema, &table.name])?;
                Ok(BrowseReply::Structure { columns, indexes })
            }
        }
    }
}

fn find_statement(table: &TableRef, metadata: &EditMetadata, find: &Find) -> Result<String> {
    let kind = DriverKind::Postgres;
    let source = table.qualified_name(kind)?;
    let field = |name: &str| -> Result<String> {
        ensure!(
            metadata.columns.iter().any(|column| column.name == name),
            "筛选或排序列已不存在"
        );
        Ok(quote_identifier(kind, name))
    };
    // The browsing driver reads rows using PostgreSQL's text protocol. Encode
    // all filter values so their contents cannot become SQL statement syntax.
    let text = |value: &str| {
        format!(
            "pg_catalog.convert_from(pg_catalog.decode('{}','hex'),'UTF8')",
            hex::encode(value)
        )
    };
    let predicates = find.filters.iter().map(|(name, operator, value)| {
        let column = field(name)?;
        if matches!(value, Cell::Null) {
            return match operator {
                Operator::Equal => Ok(format!("{column} IS NULL")),
                Operator::NotEqual => Ok(format!("{column} IS NOT NULL")),
                _ => anyhow::bail!("NULL 仅支持等于或不等于"),
            };
        }
        let value = match value {
            Cell::Binary(bytes) => format!("\\x{}", hex::encode(bytes)),
            _ => value.text(),
        };
        let encoded = text(&value);
        let comparison = match operator {
            Operator::Contains => return Ok(format!("pg_catalog.strpos({column}::text,{encoded}) > 0")),
            Operator::NotContains => return Ok(format!("pg_catalog.strpos({column}::text,{encoded}) = 0")),
            Operator::Equal => "=",
            Operator::NotEqual => "<>",
            Operator::Less => "<",
            Operator::Greater => ">",
        };
        let key = text(name);
        Ok(format!("{column} {comparison} (pg_catalog.jsonb_populate_record(NULL::{source}, pg_catalog.jsonb_build_object({key},{encoded}))).{column}"))
    }).collect::<Result<Vec<_>>>()?;
    let mut order = Vec::new();
    for (name, desc) in &find.order {
        order.push(format!(
            "{} {}",
            field(name)?,
            if *desc { "DESC" } else { "ASC" }
        ));
    }
    order.extend(metadata.primary_key.iter().filter_map(|&index| {
        let name = &metadata.columns[index].name;
        (!find.order.iter().any(|(column, _)| column == name)).then(|| quote_identifier(kind, name))
    }));
    let mut sql = format!("SELECT * FROM {source}");
    if !predicates.is_empty() {
        sql.push_str(&format!(
            " WHERE {}",
            predicates.join(if find.match_any { " OR " } else { " AND " })
        ));
    }
    if !order.is_empty() {
        sql.push_str(&format!(" ORDER BY {}", order.join(", ")));
    }
    Ok(sql)
}
