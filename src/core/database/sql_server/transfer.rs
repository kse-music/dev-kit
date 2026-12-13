use super::*;
use crate::database::data_transfer::TableSql;
use anyhow::ensure;

impl SqlServer {
    pub(super) fn transfer_table(&mut self, sql: &mut TableSql<'_>) -> Result<()> {
        self.runtime.block_on(nosql::interruptible(
            sql.cancel,
            read_table(&mut self.client, sql),
        ))
    }
}

async fn read_table(client: &mut Client<Compat<TcpStream>>, sql: &mut TableSql<'_>) -> Result<()> {
    let source = sql.source.qualified_name(DriverKind::SqlServer)?;
    let target = sql.target.qualified_name(DriverKind::SqlServer)?;
    let columns=client.query(
                "SELECT QUOTENAME(c.name),t.name,CAST(c.max_length AS int),CAST(c.precision AS int),CAST(c.scale AS int),
                 c.is_nullable,CONVERT(varchar(80),i.seed_value),CONVERT(varchar(80),i.increment_value),d.definition,
                 cc.definition,cc.is_persisted,c.collation_name
                 FROM sys.columns c JOIN sys.types t ON t.user_type_id=c.user_type_id
                 LEFT JOIN sys.identity_columns i ON i.object_id=c.object_id AND i.column_id=c.column_id
                 LEFT JOIN sys.default_constraints d ON d.object_id=c.default_object_id
                 LEFT JOIN sys.computed_columns cc ON cc.object_id=c.object_id AND cc.column_id=c.column_id
                 WHERE c.object_id=OBJECT_ID(@P1,'U') ORDER BY c.column_id",&[&source]).await?.into_first_result().await?;
    let mut definitions = vec![];
    let mut fields = vec![];
    let mut values = vec![];
    let mut identity = false;
    for row in columns {
        let name = row.try_get::<&str, _>(0)?.context("缺少列名")?;
        let ty = row.try_get::<&str, _>(1)?.context("缺少列类型")?;
        if let Some(expr) = row.try_get::<&str, _>(9)? {
            let persist = if row.get::<bool, _>(10) == Some(true) {
                " PERSISTED"
            } else {
                ""
            };
            definitions.push(format!("{name} AS {expr}{persist}"));
            continue;
        }
        let len = row.get::<i32, _>(2).context("无效的列长度")?;
        let precision = row.get::<i32, _>(3).context("无效的精度")?;
        let scale = row.get::<i32, _>(4).context("无效的小数位数")?;
        let suffix = match ty {
            "nvarchar" | "varchar" | "nchar" | "char" | "varbinary" | "binary" => {
                if len == -1 {
                    "(max)".to_string()
                } else {
                    format!("({})", if ty.starts_with('n') { len / 2 } else { len })
                }
            }
            "decimal" | "numeric" => format!("({precision},{scale})"),
            "time" | "datetime2" | "datetimeoffset" => format!("({scale})"),
            "float" => format!("({precision})"),
            "date" | "datetime" | "smalldatetime" | "uniqueidentifier" | "money" | "smallmoney"
            | "bigint" | "int" | "bit" | "smallint" | "tinyint" | "real" => String::new(),
            _ => anyhow::bail!("暂不支持传输该 SQL Server 列类型"),
        };
        let mut def = format!("{name} {ty}{suffix}");
        if let Some(collation) = row.get::<&str, _>(11) {
            def.push_str(&format!(" COLLATE {collation}"))
        }
        if let (Some(seed), Some(step)) = (row.get::<&str, _>(6), row.get::<&str, _>(7)) {
            identity = true;
            def.push_str(&format!(" IDENTITY({seed},{step})"));
        }
        def.push_str(if row.get::<bool, _>(5) == Some(true) {
            " NULL"
        } else {
            " NOT NULL"
        });
        if let Some(expr) = row.get::<&str, _>(8) {
            def.push_str(&format!(" DEFAULT {expr}"))
        }
        definitions.push(def);
        fields.push(name.to_string());
        // Convert on the server to avoid lossy floating point and date conversions.
        let expr = match ty {
            "binary" | "varbinary" => format!("CONVERT(varchar(max),{name},1)"),
            "float" | "real" => format!("CONVERT(varchar(max),{name},3)"),
            "money" | "smallmoney" => format!("CONVERT(varchar(max),{name},2)"),
            "datetime" | "datetime2" | "date" | "time" | "datetimeoffset" | "smalldatetime" => {
                format!("CONVERT(varchar(max),{name},126)")
            }
            _ => format!("CONVERT(nvarchar(max),{name})"),
        };
        values.push((expr, matches!(ty, "binary" | "varbinary")));
    }
    ensure!(!fields.is_empty(), "没有可传输的列");
    for row in client
        .query(
            "SELECT definition FROM sys.check_constraints WHERE parent_object_id=OBJECT_ID(@P1)",
            &[&source],
        )
        .await?
        .into_first_result()
        .await?
    {
        definitions.push(format!(
            "CHECK {}",
            row.try_get::<&str, _>(0)?.context("缺少检查约束")?
        ));
    }
    sql.statement(&format!(
        "CREATE TABLE {target} ({})",
        definitions.join(", ")
    ))?;
    if identity {
        sql.statement(&format!("SET IDENTITY_INSERT {target} ON"))?
    }
    let prefix = format!("INSERT INTO {target} ({}) VALUES ", fields.join(", "));
    let projection = values
        .iter()
        .map(|(expr, _)| expr.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mut stream = client
        .simple_query(format!("SELECT {projection} FROM {source}"))
        .await?;
    while let Some(item) = stream.try_next().await? {
        if let QueryItem::Row(row) = item {
            let mut literals = vec![];
            for (i, (_, binary)) in values.iter().enumerate() {
                literals.push(match row.try_get::<&str, _>(i)? {
                    None => "NULL".into(),
                    Some(s) if *binary => s.to_owned(),
                    Some(s) => format!("N'{}'", s.replace('\'', "''")),
                });
            }
            sql.row(&prefix, &literals.join(", "))?;
        }
    }
    drop(stream);
    if identity {
        sql.statement(&format!("SET IDENTITY_INSERT {target} OFF"))?
    }
    let indexes=client.query("SELECT QUOTENAME(i.name),i.is_primary_key,i.is_unique_constraint,i.is_unique,i.type_desc,
                STUFF((SELECT ','+QUOTENAME(COL_NAME(c.object_id,c.column_id))+CASE WHEN c.is_descending_key=1 THEN ' DESC' ELSE '' END
                FROM sys.index_columns c WHERE c.object_id=i.object_id AND c.index_id=i.index_id AND c.key_ordinal>0 ORDER BY c.key_ordinal FOR XML PATH(''),TYPE).value('.','nvarchar(max)'),1,1,''), i.filter_definition
                FROM sys.indexes i WHERE i.object_id=OBJECT_ID(@P1) AND i.type IN (1,2) AND i.is_hypothetical=0",&[&source]).await?.into_first_result().await?;
    for row in indexes {
        let name = row.try_get::<&str, _>(0)?.context("缺少索引名")?;
        let keys = row.try_get::<&str, _>(5)?.context("缺少索引列")?;
        let kind = row.try_get::<&str, _>(4)?.context("缺少索引类型")?;
        let primary = row.get::<bool, _>(1) == Some(true);
        if primary || row.get::<bool, _>(2) == Some(true) {
            let key = if primary { "PRIMARY KEY" } else { "UNIQUE" };
            sql.statement(&format!("ALTER TABLE {target} ADD {key} {kind} ({keys})"))?;
        } else if sql.options.indexes {
            let unique = if row.get::<bool, _>(3) == Some(true) {
                "UNIQUE "
            } else {
                ""
            };
            let filter = row
                .get::<&str, _>(6)
                .map(|f| format!(" WHERE {f}"))
                .unwrap_or_default();
            sql.statement(&format!(
                "CREATE {unique}{kind} INDEX {name} ON {target} ({keys}){filter}"
            ))?;
        }
    }
    if sql.options.foreign_keys {
        let keys=client.query("SELECT OBJECT_SCHEMA_NAME(f.referenced_object_id),OBJECT_NAME(f.referenced_object_id),
                    STUFF((SELECT ','+QUOTENAME(COL_NAME(c.parent_object_id,c.parent_column_id)) FROM sys.foreign_key_columns c WHERE c.constraint_object_id=f.object_id ORDER BY c.constraint_column_id FOR XML PATH(''),TYPE).value('.','nvarchar(max)'),1,1,''),
                    STUFF((SELECT ','+QUOTENAME(COL_NAME(c.referenced_object_id,c.referenced_column_id)) FROM sys.foreign_key_columns c WHERE c.constraint_object_id=f.object_id ORDER BY c.constraint_column_id FOR XML PATH(''),TYPE).value('.','nvarchar(max)'),1,1,''),
                    f.delete_referential_action_desc,f.update_referential_action_desc
                    FROM sys.foreign_keys f WHERE f.parent_object_id=OBJECT_ID(@P1)",&[&source]).await?.into_first_result().await?;
        for row in keys {
            let value = |i: usize| row.try_get::<&str, _>(i)?.context("无权读取外键定义");
            let schema = value(0)?;
            let name = value(1)?;
            let mut reference = sql.target.clone();
            reference.name = name.to_owned();
            if sql.source.schema.as_deref() == Some(schema) {
                if let Some(mapped) = sql.mappings.iter().find(|m| m.source == name) {
                    reference.name = mapped.target.clone();
                }
            } else {
                reference.schema = Some(schema.into())
            }
            let reference = reference.qualified_name(DriverKind::SqlServer)?;
            sql.deferred.push(format!("ALTER TABLE {target} ADD FOREIGN KEY ({}) REFERENCES {reference} ({}) ON DELETE {} ON UPDATE {}",value(2)?,value(3)?,value(4)?.replace('_'," "),value(5)?.replace('_'," ")));
        }
    }
    Ok(())
}
