use super::PostgresDriver;
use crate::database::catalog::edit::EditMetadata;
use crate::database::catalog::{
    BrowseReply, BrowseRequest, CatalogEntry, PgCatalogChange, PgObjectKind, SqlObjectKind,
    data_page, quote_identifier,
};
use crate::database::{Cell, DriverKind, QUERY_TIMEOUT, ResultSet};
use anyhow::{Context, Result, ensure};

impl PostgresDriver {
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
            BrowseRequest::SqliteObjects(_) | BrowseRequest::SqliteFind { .. } | BrowseRequest::SqliteDefinition { .. } => anyhow::bail!("此操作仅支持 SQLite"),
            BrowseRequest::Mysql(_) => anyhow::bail!("此操作仅支持 MySQL"),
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
            BrowseRequest::Mongo(_) | BrowseRequest::MongoFind { .. } => anyhow::bail!("此操作仅支持 MongoDB"),
            BrowseRequest::RedisScan { .. } => anyhow::bail!("此操作仅支持 Redis"),
            BrowseRequest::Schemas { .. } => Ok(BrowseReply::Names(self.names("SELECT nspname FROM pg_catalog.pg_namespace WHERE left(nspname, 3) <> 'pg_' AND nspname <> 'information_schema' AND has_schema_privilege(oid, 'USAGE') ORDER BY nspname", &[])?)),
            BrowseRequest::PgObjects { database, schema, kind } => {
                if *kind == PgObjectKind::Function {
                    return Ok(BrowseReply::Names(self.names(
                        "SELECT pg_catalog.format('%I.%I(%s)', n.nspname, p.proname,
                            pg_catalog.oidvectortypes(p.proargtypes))
                         FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
                         WHERE n.nspname = $1 AND p.prokind IN ('f','w') AND has_function_privilege(p.oid, 'EXECUTE') ORDER BY 1",
                        &[schema],
                    )?));
                }
                let kind = if *kind == PgObjectKind::View { "v" } else { "m" };
                let names = self.names(
                    "SELECT c.relname::text FROM pg_catalog.pg_class c
                     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                     WHERE n.nspname = $1 AND c.relkind::text = $2 AND has_table_privilege(c.oid, 'SELECT') ORDER BY 1",
                    &[schema, &kind],
                )?;
                Ok(BrowseReply::Tables(names.into_iter().map(|name| CatalogEntry::new(database, Some(schema), name, vec![])).collect()))
            }
            BrowseRequest::PgRelation { table, page } => {
                let editing = EditMetadata {
                    read_only_reason: Some("PostgreSQL 视图为只读".into()),
                    ..EditMetadata::default()
                };
                data_page(self, DriverKind::Postgres, table, *page, editing)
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
                self.runtime.block_on(async {
                    tokio::time::timeout(QUERY_TIMEOUT, self.client.batch_execute(&sql)).await
                }).context("PostgreSQL 操作超时，执行结果未确认，请刷新目录核对")?
                    .map_err(|error| {
                        if let Some(db_error) = error.as_db_error() {
                            let message = format!("{}（SQLSTATE {}）", db_error.message(), db_error.code().code());
                            anyhow::Error::new(error).context(message)
                        } else {
                            anyhow::Error::new(error)
                        }
                    })?;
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
                let rows = self.metadata("SELECT c.relname::text, n.nspname::text, CASE c.relkind WHEN 'p' THEN '分区表' ELSE '表' END, pg_catalog.obj_description(c.oid, 'pg_class') FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ('r','p') ORDER BY c.relname", &[schema])?;
                Ok(BrowseReply::Tables(CatalogEntry::from_rows(database, Some(schema), rows)?))
            }
            BrowseRequest::Data { table, page } => {
                let editing = self.edit_metadata(table)?;
                data_page(self, DriverKind::Postgres, table, *page, editing)
            }
            BrowseRequest::Commit { table, columns, changes } => Ok(BrowseReply::Commit(self.commit_edits(table, columns, changes))),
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
