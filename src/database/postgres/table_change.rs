use super::PostgresDriver;
use crate::database::catalog::{BrowseReply, TableChange, TableRef, quote_identifier};
use crate::database::{DriverKind, QUERY_TIMEOUT};
use anyhow::{Context, Result};

impl PostgresDriver {
    pub(super) fn change_table(
        &mut self,
        table: &TableRef,
        change: &TableChange,
    ) -> Result<BrowseReply> {
        change.validate(DriverKind::Postgres, table)?;
        if let TableChange::Design(edit) = change {
            return self.save_design(table, edit);
        }
        self.runtime.block_on(async {
            tokio::time::timeout(QUERY_TIMEOUT, async {
                let tx = self.client.transaction().await?;
                if let TableChange::Copy(name) | TableChange::CopyStructure(name) = change {
                    copy_postgres_table(&tx, table, name, matches!(change, TableChange::Copy(_)))
                        .await?;
                } else {
                    tx.batch_execute(&change.statement(table, DriverKind::Postgres)?)
                        .await?;
                }
                tx.commit().await?;
                Ok(BrowseReply::TableChanged)
            })
            .await
            .context("表操作等待超时，请刷新目录核对结果")?
        })
    }
}

async fn copy_postgres_table(
    tx: &tokio_postgres::Transaction<'_>,
    table: &TableRef,
    name: &str,
    data: bool,
) -> Result<()> {
    let kind = DriverKind::Postgres;
    let source = table.qualified_name(kind)?;
    let target = TableRef {
        name: name.to_owned(),
        ..table.clone()
    }
    .qualified_name(kind)?;
    let schema = table
        .schema
        .as_deref()
        .context("请选择 PostgreSQL schema")?;
    tx.batch_execute("SET LOCAL row_security = off").await?;
    tx.batch_execute(&format!(
        "CREATE TABLE {target} (LIKE {source} INCLUDING ALL)"
    ))
    .await?;
    let fields = tx.query(
        "SELECT a.attname::text, a.attidentity <> '', pg_catalog.pg_get_serial_sequence($1, a.attname)
         FROM pg_catalog.pg_attribute a
         WHERE a.attrelid = $1::text::regclass AND a.attnum > 0 AND NOT a.attisdropped
           AND a.attgenerated = '' ORDER BY a.attnum",
        &[&source],
    ).await?;
    let mut columns = Vec::new();
    let mut sequences = Vec::new();
    for field in fields {
        let column: String = field.get(0);
        let quoted = quote_identifier(kind, &column);
        if let Some(sequence) = field.get::<_, Option<String>>(2) {
            if !field.get::<_, bool>(1) {
                copy_serial_sequence(tx, schema, &sequence, &target, &column).await?;
            }
            sequences.push((column, quoted.clone()));
        }
        columns.push(quoted);
    }

    if !data {
        return Ok(());
    }
    let insertion = if columns.is_empty() {
        format!("INSERT INTO {target} SELECT FROM {source}")
    } else {
        let list = columns.join(", ");
        format!("INSERT INTO {target} ({list}) OVERRIDING SYSTEM VALUE SELECT {list} FROM {source}")
    };
    tx.batch_execute(&insertion).await?;
    for (column, quoted) in sequences {
        let sql = format!(
            "SELECT pg_catalog.setval(seqrelid, next_value, true)
             FROM pg_catalog.pg_sequence
             CROSS JOIN (SELECT max({quoted}) AS hi, min({quoted}) AS lo FROM {target}) vals
             CROSS JOIN LATERAL (SELECT CASE WHEN seqincrement > 0 THEN hi ELSE lo END AS next_value) v
             WHERE seqrelid = pg_catalog.pg_get_serial_sequence($1, $2)::regclass AND
                   CASE WHEN seqincrement > 0 THEN next_value >= seqstart ELSE next_value <= seqstart END"
        );
        tx.query(&sql, &[&target, &column]).await?;
    }
    Ok(())
}

// LIKE copies a serial default verbatim. Give the destination its own sequence
// with the original options, owned by the new column.
async fn copy_serial_sequence(
    tx: &tokio_postgres::Transaction<'_>,
    schema: &str,
    source: &str,
    target: &str,
    column: &str,
) -> Result<()> {
    let schema = quote_identifier(DriverKind::Postgres, schema);
    let sequence = format!("{schema}.devkit_seq_{}", uuid::Uuid::new_v4().simple());
    let row = tx.query_one(
        "SELECT pg_catalog.format('CREATE SEQUENCE %s AS %s INCREMENT BY %s MINVALUE %s MAXVALUE %s START WITH %s CACHE %s %s;
                                   ALTER SEQUENCE %s OWNED BY %s.%I;
                                   ALTER TABLE %s ALTER COLUMN %I SET DEFAULT nextval(%L::regclass)',
                $2::text, seqtypid::regtype, seqincrement, seqmin, seqmax, seqstart, seqcache,
                CASE WHEN seqcycle THEN 'CYCLE' ELSE 'NO CYCLE' END, $2, $3::text, $4::text, $3, $4, $2)
         FROM pg_catalog.pg_sequence WHERE seqrelid = $1::text::regclass",
        &[&source, &sequence, &target, &column],
    ).await?;
    tx.batch_execute(row.get(0)).await?;
    Ok(())
}
