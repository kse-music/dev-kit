use super::{
    PostgresDriver, Result, TableRef, Transaction, export_file, server, table_transaction,
};
use anyhow::{Context, ensure};
use futures::{StreamExt, pin_mut};
use std::{
    io::{BufWriter, Write},
    path::Path,
};
use tokio_postgres::types::ToSql;

impl PostgresDriver {
    pub(in crate::database::postgres) fn dump_table(
        &mut self,
        table: &TableRef,
        path: &Path,
        data: bool,
    ) -> Result<()> {
        let source = table.qualified_name(crate::database::DriverKind::Postgres)?;
        self.runtime.block_on(async {
            let tx=table_transaction(&mut self.client,&source,"ACCESS SHARE").await?;
            server(tx.batch_execute("SET LOCAL search_path=pg_catalog; SET LOCAL row_security=off; SET LOCAL standard_conforming_strings=on; SET LOCAL bytea_output=hex")).await?;
            let relation=server(tx.query_one(
                "SELECT relkind='r' AND relpersistence IN ('p','u') AND NOT relrowsecurity AND NOT relhasrules
                 AND NOT EXISTS(SELECT FROM pg_inherits WHERE inhrelid=c.oid OR inhparent=c.oid),relpersistence='u'
                 FROM pg_class c WHERE oid=$1::text::regclass",&[&source])).await?;
            ensure!(relation.get::<_,bool>(0),"此转储支持普通表。分区、继承、行安全策略及自定义规则请使用 PostgreSQL 的 pg_dump");
            let mut file=export_file(path)?;
            {
                let mut out=BufWriter::new(file.as_file_mut());
                writeln!(out,"BEGIN;\nSET LOCAL search_path=pg_catalog;\nSET LOCAL standard_conforming_strings=on;\nSET LOCAL DateStyle=ISO;\nSET LOCAL IntervalStyle=postgres;")?;
                write_table(&tx,&mut out,&source,relation.get(1),data).await?;
                writeln!(out,"COMMIT;")?;
                out.flush()?;
            }
            server(tx.commit()).await?;
            file.persist(path).context("无法保存 SQL 转储")?;
            Ok(())
        })
    }
}

async fn write_table(
    tx: &Transaction<'_>,
    out: &mut impl Write,
    source: &str,
    unlogged: bool,
    data: bool,
) -> Result<()> {
    let fields=server(tx.query(
        "SELECT quote_ident(a.attname),format_type(a.atttypid,a.atttypmod),a.attnotnull,
         CASE WHEN a.attcollation<>t.typcollation THEN a.attcollation::regcollation::text END,
         pg_get_expr(d.adbin,d.adrelid),a.attidentity::text,a.attgenerated::text,seq.oid::regclass::text,
         format('INCREMENT BY %s MINVALUE %s MAXVALUE %s START WITH %s CACHE %s %s',
           s.seqincrement,s.seqmin,s.seqmax,s.seqstart,s.seqcache,CASE WHEN s.seqcycle THEN 'CYCLE' ELSE 'NO CYCLE' END),
         s.seqtypid::regtype::text
         FROM pg_attribute a JOIN pg_type t ON t.oid=a.atttypid
         LEFT JOIN pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum
         LEFT JOIN pg_class seq ON seq.oid=pg_get_serial_sequence($1, a.attname)::regclass
         LEFT JOIN pg_sequence s ON s.seqrelid=seq.oid
         WHERE a.attrelid=$1::text::regclass AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum",&[&source])).await?;
    let mut definitions = Vec::new();
    let mut insert_columns = Vec::new();
    let mut owned_sequences = Vec::new();
    let mut sequences = Vec::new();
    let mut override_identity = false;
    for field in fields {
        let name: String = field.get(0);
        let typ: String = field.get(1);
        let default: Option<String> = field.get(4);
        let identity: String = field.get(5);
        let generated: String = field.get(6);
        let seq: Option<String> = field.get(7);
        let mut definition = format!("{name} {typ}");
        if let Some(collation) = field.get::<_, Option<String>>(3) {
            definition.push_str(&format!(" COLLATE {collation}"))
        }
        if let Some(seq) = seq {
            let options: String = field.get(8);
            if identity.is_empty() {
                let seqtype: String = field.get(9);
                writeln!(out, "CREATE SEQUENCE {seq} AS {seqtype} {options};")?;
                owned_sequences.push(format!("ALTER SEQUENCE {seq} OWNED BY {source}.{name};"));
            } else {
                let mode = if identity == "a" {
                    "ALWAYS"
                } else {
                    "BY DEFAULT"
                };
                definition.push_str(&format!(
                    " GENERATED {mode} AS IDENTITY (SEQUENCE NAME {seq} {options})"
                ));
                override_identity = true;
            }
            sequences.push(seq);
        }
        if generated.is_empty() {
            insert_columns.push(name.clone());
            if let Some(expr) = default {
                definition.push_str(&format!(" DEFAULT {expr}"))
            }
        } else {
            let storage = match generated.as_str() {
                "s" => "STORED",
                "v" => "VIRTUAL",
                _ => anyhow::bail!("无法导出未知生成列类型"),
            };
            definition.push_str(&format!(
                " GENERATED ALWAYS AS ({}) {storage}",
                default.context("缺少生成列表达式")?
            ));
        }
        if field.get::<_, bool>(2) {
            definition.push_str(" NOT NULL")
        }
        definitions.push(definition);
    }
    writeln!(
        out,
        "CREATE {}TABLE {source} (\n  {}\n);",
        if unlogged { "UNLOGGED " } else { "" },
        definitions.join(",\n  ")
    )?;
    for ddl in owned_sequences {
        writeln!(out, "{ddl}")?
    }
    if data {
        let literals = insert_columns
            .iter()
            .map(|field| format!("quote_nullable({field}::text)"))
            .collect::<Vec<_>>()
            .join(",");
        let statement = format!("SELECT ARRAY[{literals}]::text[] FROM ONLY {source}");
        let stream =
            server(tx.query_raw(&statement, std::iter::empty::<&(dyn ToSql + Sync)>())).await?;
        pin_mut!(stream);
        let prefix = format!(
            "INSERT INTO {source} ({}){} VALUES",
            insert_columns.join(", "),
            if override_identity {
                " OVERRIDING SYSTEM VALUE"
            } else {
                ""
            }
        );
        while let Some(row) = stream.next().await {
            let values: Vec<String> = row?.get(0);
            if values.is_empty() {
                writeln!(out, "INSERT INTO {source} DEFAULT VALUES;")?
            } else {
                writeln!(out, "{prefix} ({});", values.join(", "))?
            }
        }
        for sequence in sequences {
            let row =
                server(tx.query_one(&format!("SELECT last_value,is_called FROM {sequence}"), &[]))
                    .await?;
            let value: i64 = row.get(0);
            let called: bool = row.get(1);
            writeln!(
                out,
                "SELECT pg_catalog.setval('{}'::regclass,{value},{called});",
                sequence.replace('\'', "''")
            )?;
        }
    }
    for query in [
        "SELECT format('ALTER TABLE %s ADD CONSTRAINT %I %s',conrelid::regclass,conname,pg_get_constraintdef(oid)) FROM pg_constraint WHERE conrelid=$1::text::regclass AND contype IN ('c','p','u','f','x') ORDER BY contype='f',conname",
        "SELECT pg_get_indexdef(i.indexrelid) FROM pg_index i WHERE i.indrelid=$1::text::regclass AND NOT EXISTS(SELECT FROM pg_constraint c WHERE c.conindid=i.indexrelid AND c.conrelid=i.indrelid AND c.contype IN ('p','u','x')) ORDER BY i.indexrelid",
        "SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE tgrelid=$1::text::regclass AND NOT tgisinternal ORDER BY tgname",
        "SELECT format('ALTER TABLE %s %s TRIGGER %I',tgrelid::regclass,CASE tgenabled WHEN 'D' THEN 'DISABLE' WHEN 'R' THEN 'ENABLE REPLICA' WHEN 'A' THEN 'ENABLE ALWAYS' END,tgname) FROM pg_trigger WHERE tgrelid=$1::text::regclass AND NOT tgisinternal AND tgenabled<>'O'",
        "SELECT format('COMMENT ON TABLE %s IS %L',oid::regclass,obj_description(oid,'pg_class')) FROM pg_class WHERE oid=$1::text::regclass AND obj_description(oid,'pg_class') IS NOT NULL",
        "SELECT format('COMMENT ON COLUMN %s.%I IS %L',attrelid::regclass,attname,col_description(attrelid,attnum)) FROM pg_attribute WHERE attrelid=$1::text::regclass AND attnum>0 AND NOT attisdropped AND col_description(attrelid,attnum) IS NOT NULL",
    ] {
        for row in server(tx.query(query, &[&source])).await? {
            writeln!(out, "{};", row.get::<_, String>(0))?;
        }
    }
    Ok(())
}
