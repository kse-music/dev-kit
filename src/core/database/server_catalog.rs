use super::{
    Cell, DriverKind, ResultSet,
    catalog::{
        BrowseReply, BrowseRequest, CatalogEntry, CatalogNamespace, ChatSchema, PgObjectKind,
        TABLE_PAGE_SIZE, edit::EditMetadata, finish_data_page, quote_identifier,
    },
};
use anyhow::{Context, Result};

struct CatalogSql {
    schemas: &'static str,
    objects: &'static str,
    columns: &'static str,
    indexes: &'static str,
    primary_key: &'static str,
    chat: &'static str,
}

const SQL_SERVER: CatalogSql = CatalogSql {
    schemas: "SELECT name FROM sys.schemas ORDER BY name",
    objects: "SELECT o.name, s.name, o.type_desc, CAST(p.value AS nvarchar(4000))
        FROM sys.objects o JOIN sys.schemas s ON s.schema_id=o.schema_id
        LEFT JOIN sys.extended_properties p ON p.class=1 AND p.major_id=o.object_id AND p.minor_id=0 AND p.name=N'MS_Description'
        WHERE s.name=@P1 AND o.type=@P2 AND o.is_ms_shipped=0 ORDER BY o.name",
    columns: "SELECT COLUMN_NAME, DATA_TYPE, IS_NULLABLE, COLUMN_DEFAULT
        FROM INFORMATION_SCHEMA.COLUMNS WHERE TABLE_SCHEMA=@P1 AND TABLE_NAME=@P2 ORDER BY ORDINAL_POSITION",
    indexes: "SELECT i.name, c.name, i.type_desc, i.is_unique
        FROM sys.indexes i JOIN sys.objects o ON o.object_id=i.object_id JOIN sys.schemas s ON s.schema_id=o.schema_id
        JOIN sys.index_columns ic ON ic.object_id=i.object_id AND ic.index_id=i.index_id
        JOIN sys.columns c ON c.object_id=ic.object_id AND c.column_id=ic.column_id
        WHERE s.name=@P1 AND o.name=@P2 AND i.index_id>0 ORDER BY i.name, ic.index_column_id",
    primary_key: "SELECT c.name FROM sys.indexes i JOIN sys.objects o ON o.object_id=i.object_id
        JOIN sys.schemas s ON s.schema_id=o.schema_id JOIN sys.index_columns ic ON ic.object_id=i.object_id AND ic.index_id=i.index_id
        JOIN sys.columns c ON c.object_id=ic.object_id AND c.column_id=ic.column_id
        WHERE s.name=@P1 AND o.name=@P2 AND i.is_primary_key=1 AND ic.key_ordinal>0 ORDER BY ic.key_ordinal",
    chat: "SELECT s.name, o.name, CAST(p.value AS nvarchar(4000)), c.name, t.name, CAST(cp.value AS nvarchar(4000))
        FROM sys.objects o JOIN sys.schemas s ON s.schema_id=o.schema_id JOIN sys.columns c ON c.object_id=o.object_id
        JOIN sys.types t ON t.user_type_id=c.user_type_id
        LEFT JOIN sys.extended_properties p ON p.class=1 AND p.major_id=o.object_id AND p.minor_id=0 AND p.name=N'MS_Description'
        LEFT JOIN sys.extended_properties cp ON cp.class=1 AND cp.major_id=o.object_id AND cp.minor_id=c.column_id AND cp.name=N'MS_Description'
        WHERE o.type IN ('U','V') AND o.is_ms_shipped=0 ORDER BY s.name,o.name,c.column_id",
};

const ORACLE: CatalogSql = CatalogSql {
    schemas: "SELECT USERNAME FROM ALL_USERS ORDER BY USERNAME",
    objects: "SELECT t.TABLE_NAME, t.OWNER, t.TABLE_TYPE, t.COMMENTS FROM ALL_TAB_COMMENTS t
        WHERE t.OWNER=:1 AND t.TABLE_TYPE=:2 AND NOT EXISTS
        (SELECT 1 FROM ALL_MVIEWS m WHERE m.OWNER=t.OWNER AND m.CONTAINER_NAME=t.TABLE_NAME) ORDER BY t.TABLE_NAME",
    columns: "SELECT COLUMN_NAME, DATA_TYPE, NULLABLE, DATA_DEFAULT FROM ALL_TAB_COLUMNS
        WHERE OWNER=:1 AND TABLE_NAME=:2 ORDER BY COLUMN_ID",
    indexes: "SELECT i.INDEX_NAME, c.COLUMN_NAME, i.INDEX_TYPE, i.UNIQUENESS FROM ALL_INDEXES i
        JOIN ALL_IND_COLUMNS c ON c.INDEX_OWNER=i.OWNER AND c.INDEX_NAME=i.INDEX_NAME
        WHERE i.TABLE_OWNER=:1 AND i.TABLE_NAME=:2 ORDER BY i.INDEX_NAME,c.COLUMN_POSITION",
    primary_key: "SELECT c.COLUMN_NAME FROM ALL_CONSTRAINTS k JOIN ALL_CONS_COLUMNS c
        ON c.OWNER=k.OWNER AND c.CONSTRAINT_NAME=k.CONSTRAINT_NAME
        WHERE k.OWNER=:1 AND k.TABLE_NAME=:2 AND k.CONSTRAINT_TYPE='P' ORDER BY c.POSITION",
    chat: "SELECT c.OWNER,c.TABLE_NAME,t.COMMENTS,c.COLUMN_NAME,c.DATA_TYPE,p.COMMENTS
        FROM ALL_TAB_COLUMNS c JOIN ALL_USERS u ON u.USERNAME=c.OWNER
        LEFT JOIN ALL_TAB_COMMENTS t ON t.OWNER=c.OWNER AND t.TABLE_NAME=c.TABLE_NAME
        LEFT JOIN ALL_COL_COMMENTS p ON p.OWNER=c.OWNER AND p.TABLE_NAME=c.TABLE_NAME AND p.COLUMN_NAME=c.COLUMN_NAME
        WHERE u.ORACLE_MAINTAINED='N' OR u.USERNAME=USER ORDER BY c.OWNER,c.TABLE_NAME,c.COLUMN_ID",
};

fn names(data: ResultSet) -> Result<Vec<String>> {
    data.rows
        .into_iter()
        .map(|row| match row.into_iter().next() {
            Some(Cell::Text(name)) => Ok(name),
            _ => anyhow::bail!("数据库目录返回了无效名称"),
        })
        .collect()
}

pub(super) fn browse(
    kind: DriverKind,
    service: &str,
    request: &BrowseRequest,
    mut query: impl FnMut(&str, &[&str]) -> Result<ResultSet>,
) -> Result<BrowseReply> {
    let sql = match kind {
        DriverKind::Oracle => &ORACLE,
        DriverKind::SqlServer => &SQL_SERVER,
        _ => anyhow::bail!("无效的数据库类型"),
    };
    match request {
        BrowseRequest::Namespaces { database: None } if kind == DriverKind::Oracle => {
            let current_schema = names(query(
                "SELECT SYS_CONTEXT('USERENV','CURRENT_SCHEMA') FROM DUAL",
                &[],
            )?)?
            .pop()
            .context("Oracle 未返回当前模式")?;
            Ok(BrowseReply::OracleService {
                service: service.into(),
                current_schema,
            })
        }
        BrowseRequest::Namespaces { database } if kind == DriverKind::SqlServer => {
            let statement = if database.is_some() {
                "SELECT s.name, CASE WHEN s.schema_id IN (2,3,4) OR r.is_fixed_role=1 THEN 1 ELSE 0 END
                 FROM sys.schemas s LEFT JOIN sys.database_principals r
                 ON r.principal_id=s.schema_id AND r.name=s.name ORDER BY s.name"
            } else {
                "SELECT name, CASE WHEN database_id<=4 OR is_distributor=1 THEN 1 ELSE 0 END
                 FROM sys.databases WHERE state=0 AND HAS_DBACCESS(name)=1 ORDER BY name"
            };
            Ok(BrowseReply::Namespaces(CatalogNamespace::from_rows(
                query(statement, &[])?,
            )?))
        }
        BrowseRequest::Namespaces { database: Some(_) } if kind == DriverKind::Oracle => {
            let rows = query("SELECT USERNAME, CASE WHEN ORACLE_MAINTAINED='Y' THEN 1 ELSE 0 END FROM ALL_USERS ORDER BY USERNAME", &[])
                .or_else(|error| {
                    // Pre-12c dictionaries do not expose ORACLE_MAINTAINED.
                    if error.downcast_ref::<::oracle::Error>().and_then(|e| e.oci_code()) == Some(904) {
                        query("SELECT USERNAME, CASE WHEN USERNAME IN ('SYS','SYSTEM') THEN 1 ELSE 0 END FROM ALL_USERS ORDER BY USERNAME", &[])
                    } else {
                        Err(error)
                    }
                })?;
            Ok(BrowseReply::Namespaces(CatalogNamespace::from_rows(rows)?))
        }
        BrowseRequest::Databases if kind == DriverKind::Oracle => {
            Ok(BrowseReply::Names(vec![service.into()]))
        }
        BrowseRequest::Databases => Ok(BrowseReply::Names(names(query(
            "SELECT name FROM sys.databases WHERE state=0 AND HAS_DBACCESS(name)=1 ORDER BY name",
            &[],
        )?)?)),
        BrowseRequest::Schemas { .. } => Ok(BrowseReply::Names(names(query(sql.schemas, &[])?)?)),
        BrowseRequest::Tables {
            database,
            schema: Some(schema),
        }
        | BrowseRequest::PgObjects {
            database,
            schema,
            kind: PgObjectKind::View,
        } => {
            let object_type = match (kind, request) {
                (DriverKind::SqlServer, BrowseRequest::Tables { .. }) => "U",
                (DriverKind::SqlServer, _) => "V",
                (_, BrowseRequest::Tables { .. }) => "TABLE",
                _ => "VIEW",
            };
            Ok(BrowseReply::Tables(CatalogEntry::from_rows(
                database,
                Some(schema),
                query(sql.objects, &[schema, object_type])?,
            )?))
        }
        BrowseRequest::PgObjects {
            database,
            schema,
            kind: PgObjectKind::Function,
        } if kind == DriverKind::SqlServer => {
            let functions = query("SELECT o.name, s.name, o.type_desc, CAST(p.value AS nvarchar(4000))
                FROM sys.all_objects o JOIN sys.schemas s ON s.schema_id=o.schema_id
                LEFT JOIN sys.extended_properties p ON p.class=1 AND p.major_id=o.object_id AND p.minor_id=0 AND p.name=N'MS_Description'
                WHERE s.name=@P1 AND o.type IN ('FN','IF','TF','FS','FT','AF') ORDER BY o.name", &[schema])?;
            Ok(BrowseReply::Tables(CatalogEntry::from_rows(
                database,
                Some(schema),
                functions,
            )?))
        }
        BrowseRequest::PgObjects {
            database,
            schema,
            kind: object,
        } if kind == DriverKind::Oracle => {
            let statement = match object {
                PgObjectKind::MaterializedView => "SELECT m.MVIEW_NAME,m.OWNER,'MATERIALIZED VIEW',t.COMMENTS
                    FROM ALL_MVIEWS m LEFT JOIN ALL_TAB_COMMENTS t ON t.OWNER=m.OWNER AND t.TABLE_NAME=m.MVIEW_NAME
                    WHERE m.OWNER=:1 ORDER BY m.MVIEW_NAME",
                PgObjectKind::Function => "SELECT o.OBJECT_NAME,o.OWNER,a.DATA_TYPE,o.STATUS
                    FROM ALL_OBJECTS o LEFT JOIN ALL_ARGUMENTS a ON a.OBJECT_ID=o.OBJECT_ID
                    AND a.POSITION=0 AND a.DATA_LEVEL=0 AND a.PACKAGE_NAME IS NULL
                    WHERE o.OWNER=:1 AND o.OBJECT_TYPE='FUNCTION' ORDER BY o.OBJECT_NAME",
                PgObjectKind::View => unreachable!(),
            };
            Ok(BrowseReply::Tables(CatalogEntry::from_rows(
                database,
                Some(schema),
                query(statement, &[schema])?,
            )?))
        }
        BrowseRequest::PgFunction { signature, .. } if kind == DriverKind::SqlServer => {
            let data = query(
                "SELECT OBJECT_DEFINITION(o.object_id) FROM sys.all_objects o
                WHERE o.object_id=OBJECT_ID(@P1) AND o.type IN ('FN','IF','TF','FS','FT','AF')",
                &[signature],
            )?;
            match data
                .rows
                .into_iter()
                .next()
                .and_then(|row| row.into_iter().next())
            {
                Some(Cell::Text(definition)) => Ok(BrowseReply::Definition(definition)),
                _ => anyhow::bail!(
                    "无法读取函数定义。请检查对象和 VIEW DEFINITION 权限，加密或 CLR 函数可能没有可见的 T-SQL 定义"
                ),
            }
        }
        BrowseRequest::SchemaChat { schema, .. } if kind == DriverKind::Oracle => {
            let rows = query("SELECT c.OWNER,c.TABLE_NAME,t.COMMENTS,c.COLUMN_NAME,c.DATA_TYPE,p.COMMENTS
                FROM ALL_TAB_COLUMNS c JOIN ALL_TAB_COMMENTS t ON t.OWNER=c.OWNER AND t.TABLE_NAME=c.TABLE_NAME
                LEFT JOIN ALL_COL_COMMENTS p ON p.OWNER=c.OWNER AND p.TABLE_NAME=c.TABLE_NAME AND p.COLUMN_NAME=c.COLUMN_NAME
                WHERE c.OWNER=:1 ORDER BY c.TABLE_NAME,c.COLUMN_ID", &[schema])?;
            Ok(BrowseReply::ChatSchema(ChatSchema::from_rows(kind, rows)?))
        }
        BrowseRequest::ChatSchema { .. } => {
            let rows = match query(sql.chat, &[]) {
                Err(e)
                    if kind == DriverKind::Oracle
                        && e.downcast_ref::<::oracle::Error>()
                            .and_then(|e| e.oci_code())
                            == Some(904) =>
                {
                    query(
                        &sql.chat.replace(
                            "u.ORACLE_MAINTAINED='N'",
                            "u.USERNAME NOT IN ('SYS','SYSTEM')",
                        ),
                        &[],
                    )?
                }
                other => other?,
            };
            Ok(BrowseReply::ChatSchema(ChatSchema::from_rows(kind, rows)?))
        }
        BrowseRequest::ColumnNames { table } | BrowseRequest::Structure { table } => {
            let params = [table.schema.as_deref().context("请选择模式")?, &table.name];
            let mut columns = query(sql.columns, &params)?;
            if matches!(request, BrowseRequest::ColumnNames { .. }) {
                return Ok(BrowseReply::Names(names(columns)?));
            }
            columns.columns = ["列名", "类型", "允许空值", "默认值"]
                .map(str::to_owned)
                .to_vec();
            let mut indexes = query(sql.indexes, &params)?;
            indexes.columns = ["索引", "列名", "类型", "唯一"].map(str::to_owned).to_vec();
            Ok(BrowseReply::Structure { columns, indexes })
        }
        BrowseRequest::Data { table, page } | BrowseRequest::PgRelation { table, page } => {
            let source = table.qualified_name(kind)?;
            let keys = names(query(
                sql.primary_key,
                &[table.schema.as_deref().context("请选择模式")?, &table.name],
            )?)?;
            let order = if keys.is_empty() {
                if kind == DriverKind::SqlServer {
                    " ORDER BY (SELECT NULL)".into()
                } else {
                    String::new()
                }
            } else {
                format!(
                    " ORDER BY {}",
                    keys.iter()
                        .map(|key| quote_identifier(kind, key))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            let offset = page
                .checked_mul(TABLE_PAGE_SIZE as u64)
                .context("分页位置超出范围")?;
            let statement = format!(
                "SELECT * FROM {source}{order} OFFSET {offset} ROWS FETCH NEXT {} ROWS ONLY",
                TABLE_PAGE_SIZE + 1
            );
            let result = query(&statement, &[])?;
            Ok(finish_data_page(
                result,
                *page,
                EditMetadata {
                    read_only_reason: Some("结果网格为只读，可在查询页执行 SQL 修改数据".into()),
                    ..Default::default()
                },
            ))
        }
        _ => anyhow::bail!("{} 不支持此目录操作", kind.name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::catalog::TableRef;

    #[test]
    fn oracle_system_objects_follow_dictionary_ownership() -> Result<()> {
        let db = rusqlite::Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE ALL_USERS (USERNAME TEXT, ORACLE_MAINTAINED TEXT);
            INSERT INTO ALL_USERS VALUES ('APP','N'),('MDSYS','Y'),('SYS_APP','N');",
        )?;
        let request = BrowseRequest::Namespaces {
            database: Some("service".into()),
        };
        let BrowseReply::Namespaces(schemas) =
            browse(DriverKind::Oracle, "service", &request, |sql, _| {
                let mut stmt = db.prepare(sql)?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok(vec![
                            Cell::Text(row.get(0)?),
                            Cell::Text(row.get::<_, i32>(1)?.to_string()),
                        ])
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(ResultSet {
                    rows,
                    ..Default::default()
                })
            })?
        else {
            anyhow::bail!("目录未返回模式")
        };
        let items: Vec<_> = schemas
            .iter()
            .map(|s| (s.name.as_str(), s.system))
            .collect();
        assert_eq!(items, [("APP", false), ("MDSYS", true), ("SYS_APP", false)]);
        Ok(())
    }

    #[test]
    fn server_catalog_keeps_schema_names_bound_and_quotes_paging_identifiers() {
        for (kind, qualified) in [
            (DriverKind::SqlServer, "[a]]b].[c\"d]"),
            (DriverKind::Oracle, "\"a]b\".\"c\"\"d\""),
        ] {
            let table = TableRef {
                database: "db".into(),
                schema: Some("a]b".into()),
                name: "c\"d".into(),
            };
            let request = BrowseRequest::Data { table, page: 2 };
            let mut calls = 0;
            let reply = browse(kind, "service", &request, |sql, params| {
                calls += 1;
                if calls == 1 {
                    assert_eq!(params, ["a]b", "c\"d"]);
                    assert!(!sql.contains("a]b"));
                    return Ok(ResultSet { rows: vec![vec![Cell::Text("seq".into())]], ..Default::default() });
                }
                assert!(params.is_empty());
                let sort = quote_identifier(kind,"seq");
                assert_eq!(sql, format!("SELECT * FROM {qualified} ORDER BY {sort} OFFSET {} ROWS FETCH NEXT {} ROWS ONLY", 2*TABLE_PAGE_SIZE, TABLE_PAGE_SIZE+1));
                let rows = vec![vec![Cell::Null]; TABLE_PAGE_SIZE+1];
                Ok(ResultSet { columns: vec!["seq".into()], rows, ..Default::default() })
            }).unwrap();
            assert_eq!(calls, 2);
            let BrowseReply::Data {
                result,
                page,
                has_more,
                editing,
                ..
            } = reply
            else {
                panic!()
            };
            assert_eq!(page, 2);
            assert!(has_more);
            assert_eq!(result.rows.len(), TABLE_PAGE_SIZE);
            assert!(editing.read_only_reason.is_some());
        }
    }

    #[test]
    fn oracle_service_is_a_single_descriptor_value() {
        let mut server = crate::database::ServerConfig {
            host: "db.example.test".into(),
            port: 1521,
            user: "reader".into(),
            database: "testpdb.example".into(),
            tls: true,
        };
        assert!(
            crate::database::ConnectionConfig::Oracle {
                server: server.clone(),
                show_system_objects: false
            }
            .validate()
            .is_ok()
        );
        server.database = "pdb)(ADDRESS=(HOST=other)".into();
        assert!(
            crate::database::ConnectionConfig::Oracle {
                server,
                show_system_objects: false
            }
            .validate()
            .is_err()
        );
    }
}
