use super::{MysqlDriver, mysql_cell};
use crate::database::catalog::{
    BrowseReply, BrowseRequest, CatalogEntry, CatalogNamespace, ChatSchema, SqlObjectKind,
    data_page, sql_data_page,
};
use crate::database::{DriverKind, ResultSet};
use ::mysql::prelude::Queryable;
use anyhow::{Result, ensure};

impl MysqlDriver {
    pub(super) fn metadata(&mut self, sql: &str, params: mysql::Params) -> Result<ResultSet> {
        let mut query = self.0.exec_iter(sql, params)?;
        let columns = query.columns().as_ref().to_vec();
        let mut rows = Vec::new();
        for row in &mut query {
            rows.push(
                row?.unwrap()
                    .into_iter()
                    .zip(&columns)
                    .map(|(value, column)| mysql_cell(value, column))
                    .collect(),
            );
        }
        Ok(ResultSet {
            columns: columns
                .iter()
                .map(|column| column.name_str().into_owned())
                .collect(),
            row_count: rows.len() as u64,
            rows,
            ..Default::default()
        })
    }
    pub(super) fn browse_request(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        match request {
            BrowseRequest::OracleRoutine { .. } | BrowseRequest::SchemaChat { .. } => anyhow::bail!("此操作仅支持 Oracle"),
            BrowseRequest::ElasticsearchIndex { .. } => anyhow::bail!("此操作仅适用于 Elasticsearch"),
            BrowseRequest::CreateSqlView { table, view, replace } => {
                anyhow::ensure!(!super::catalog::system_database(&table.database), "系统数据库受保护");
                self.0.exec_drop(view.create_sql(DriverKind::Mysql, table, *replace)?, ())?;
                Ok(BrowseReply::TableChanged)
            }
            BrowseRequest::PreviewSqlView { view, explain, .. } => {
                let sql = view.preview_sql(DriverKind::Mysql, *explain)?;
                let mut tx = self.0.start_transaction(
                    ::mysql::TxOpts::default().set_access_mode(Some(::mysql::AccessMode::ReadOnly))
                )?;
                let data = {
                    let result = tx.exec_iter(sql, ())?;
                    let columns = result.columns().as_ref().to_vec();
                    let mut data = ResultSet {
                        columns: columns.iter().map(|c| c.name_str().into_owned()).collect(),
                        ..Default::default()
                    };
                    for row in result {
                        data.push(row?.unwrap().into_iter().zip(&columns)
                            .map(|(value, col)| super::mysql_cell(value, col)).collect());
                    }
                    data
                };
                tx.rollback()?;
                Ok(BrowseReply::ViewPreview(data))
            }
            BrowseRequest::SqliteObjects(_) | BrowseRequest::SqliteFind { .. } | BrowseRequest::SqliteDefinition { .. } | BrowseRequest::SqliteDesignTables { .. } | BrowseRequest::SqliteDump { .. } | BrowseRequest::SqliteTransfer { .. } => anyhow::bail!("此操作仅支持 SQLite"),
            BrowseRequest::Mysql(request) => self.mysql_catalog(request),
            BrowseRequest::MysqlTransfer { table, transfer } => self.transfer_table(table, transfer),
            BrowseRequest::PgDump { .. } | BrowseRequest::PgTransfer { .. } => anyhow::bail!("此操作仅支持 PostgreSQL"),
            BrowseRequest::Design { table } => {
                Ok(BrowseReply::Design(Box::new(self.table_design(table)?)))
            }
            BrowseRequest::Databases => Ok(BrowseReply::Names(self.0.query("SHOW DATABASES")?)),
            BrowseRequest::Namespaces { database: None } => {
                let rows = self.metadata(
                    "SELECT SCHEMA_NAME, CASE WHEN CAST(CASE WHEN @@lower_case_table_names=0
                        THEN SCHEMA_NAME ELSE LOWER(SCHEMA_NAME) END AS BINARY)
                        IN ('mysql','sys','performance_schema','information_schema','INFORMATION_SCHEMA')
                        THEN 1 ELSE 0 END FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME",
                    mysql::Params::Empty,
                )?;
                Ok(BrowseReply::Namespaces(CatalogNamespace::from_rows(rows)?))
            }
            BrowseRequest::Namespaces { database: Some(_) } => anyhow::bail!("MySQL 数据库下直接展示表"),
            BrowseRequest::ColumnNames { table } => Ok(BrowseReply::Names(self.0.exec(
                "SELECT COLUMN_NAME FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=? AND TABLE_NAME=? ORDER BY ORDINAL_POSITION",
                (&table.database, &table.name),
            )?)),
            BrowseRequest::ChangeTable { table, change } => self.change_table(table, change),
            BrowseRequest::Mongo(_) | BrowseRequest::MongoFind { .. } | BrowseRequest::MongoSeek { .. } => anyhow::bail!("此操作仅支持 MongoDB"),
            BrowseRequest::RedisDatabases { .. } | BrowseRequest::RedisScan { .. } => anyhow::bail!("此操作仅支持 Redis"),
            BrowseRequest::PgObjects { .. } | BrowseRequest::PgRelation { .. } | BrowseRequest::PgFind { .. } | BrowseRequest::PgFunction { .. } | BrowseRequest::PgChange { .. } | BrowseRequest::PgViewDefinition { .. } | BrowseRequest::PgRoutineCall { .. } | BrowseRequest::PgDropFunction { .. } => anyhow::bail!("此操作仅支持 PostgreSQL"),
            BrowseRequest::DropView { .. } => anyhow::bail!("请使用 MySQL 视图菜单"),
            BrowseRequest::Schemas { .. } => anyhow::bail!("MySQL 数据库下直接展示表"),
            BrowseRequest::SqlObjects { database, kind } => {
                let sql = match kind {
                    SqlObjectKind::View => {
                        "SELECT TABLE_NAME FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME"
                    }
                    SqlObjectKind::Function => {
                        "SELECT ROUTINE_NAME FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? AND ROUTINE_TYPE = 'FUNCTION' ORDER BY ROUTINE_NAME"
                    }
                };
                Ok(BrowseReply::Names(self.0.exec(sql, (database,))?))
            }
            BrowseRequest::Tables { database, .. } => {
                let rows = self.metadata(
                    "SELECT TABLE_NAME, TABLE_ROWS, CONCAT(DATA_LENGTH, ' B'), ENGINE, CAST(UPDATE_TIME AS CHAR), TABLE_COMMENT FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_TYPE = 'BASE TABLE' ORDER BY TABLE_NAME",
                    (database,).into(),
                )?;
                Ok(BrowseReply::Tables(CatalogEntry::from_rows(
                    database, None, rows,
                )?))
            }
            BrowseRequest::ChatSchema { database } => {
                let rows = self.metadata(
                    "SELECT t.TABLE_SCHEMA, t.TABLE_NAME, t.TABLE_COMMENT, c.COLUMN_NAME,
                            c.COLUMN_TYPE, c.COLUMN_COMMENT
                     FROM information_schema.TABLES t
                     JOIN information_schema.COLUMNS c
                       ON c.TABLE_SCHEMA = t.TABLE_SCHEMA AND c.TABLE_NAME = t.TABLE_NAME
                      AND CAST(c.TABLE_SCHEMA AS BINARY) = CAST(t.TABLE_SCHEMA AS BINARY)
                      AND CAST(c.TABLE_NAME AS BINARY) = CAST(t.TABLE_NAME AS BINARY)
                     WHERE t.TABLE_TYPE IN ('BASE TABLE', 'SYSTEM VERSIONED')
                       AND CASE WHEN @@lower_case_table_names = 0
                           THEN CAST(t.TABLE_SCHEMA AS BINARY) = CAST(? AS BINARY)
                           ELSE CAST(LOWER(t.TABLE_SCHEMA) AS BINARY) = CAST(LOWER(?) AS BINARY)
                           END
                       AND FIND_IN_SET('select', c.PRIVILEGES) > 0
                     ORDER BY t.TABLE_NAME, c.ORDINAL_POSITION",
                    (database, database).into(),
                )?;
                Ok(BrowseReply::ChatSchema(ChatSchema::from_rows(DriverKind::Mysql, rows)?))
            }
            BrowseRequest::Data { table, page } => {
                let editing = self.edit_metadata(table)?;
                data_page(self, DriverKind::Mysql, table, *page, editing)
            }
            BrowseRequest::SqlSeek { table, page, find, boundary, backwards } => {
                if *find != super::catalog::Find::default() {
                    return self.mysql_catalog(&super::catalog::Request::Find { table: table.clone(), page: *page, find: find.clone() });
                }
                let editing = self.edit_metadata(table)?;
                sql_data_page(self, DriverKind::Mysql, table, *page, editing, Some((boundary, *backwards)))
            }
            BrowseRequest::Commit {
                table,
                columns,
                changes,
            } => Ok(BrowseReply::Commit(
                self.commit_edits(table, columns, changes, false),
            )),
            BrowseRequest::Structure { table } => {
                let columns = self.metadata("SELECT COLUMN_NAME AS `字段`, COLUMN_TYPE AS `类型`, IS_NULLABLE AS `允许NULL`, COLUMN_KEY AS `键`, COLUMN_DEFAULT AS `默认值`, EXTRA AS `扩展`, COLUMN_COMMENT AS `注释` FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION", (&table.database, &table.name).into())?;
                ensure!(!columns.rows.is_empty(), "表不存在或无权读取其结构");
                let indexes = self.metadata("SELECT INDEX_NAME AS `索引`, CASE NON_UNIQUE WHEN 0 THEN '是' ELSE '否' END AS `唯一`, SEQ_IN_INDEX AS `列顺序`, COLUMN_NAME AS `字段`, INDEX_TYPE AS `类型`, INDEX_COMMENT AS `注释` FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY INDEX_NAME, SEQ_IN_INDEX", (&table.database, &table.name).into())?;
                Ok(BrowseReply::Structure { columns, indexes })
            }
        }
    }
}
