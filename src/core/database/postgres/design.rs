use super::PostgresDriver;
use crate::database::catalog::design::{
    DesignCatalog, DesignEdit, DesignSnapshot, TableDefinition, TableOptions, cell, fields, objects,
};
use crate::database::catalog::{BrowseReply, TableRef};
use crate::database::{DriverKind, QUERY_TIMEOUT};
use anyhow::{Context, Result, ensure};

impl PostgresDriver {
    pub(super) fn table_design(&mut self, t: &TableRef) -> Result<DesignCatalog> {
        let qualified = t.qualified_name(DriverKind::Postgres)?;
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&qualified];
        let columns = fields(self.metadata(
            "SELECT a.attname::text, pg_catalog.format_type(a.atttypid,a.atttypmod), CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END,
            CASE WHEN a.attgenerated<>'' THEN pg_catalog.pg_get_expr(d.adbin,d.adrelid) END,
            (SELECT k.ord::text FROM pg_catalog.pg_constraint p CROSS JOIN LATERAL unnest(p.conkey) WITH ORDINALITY k(num,ord) WHERE p.conrelid=a.attrelid AND p.contype='p' AND k.num=a.attnum),
            pg_catalog.col_description(a.attrelid,a.attnum)
            FROM pg_catalog.pg_attribute a LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum
            WHERE a.attrelid=$1::text::regclass AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum",
            params,
        )?);
        let options = self.metadata(
            r#"SELECT am.amname::text AS "访问方法", pg_catalog.pg_get_userbyid(c.relowner)::text AS "所有者",
                      array_to_string(c.reloptions,', ') AS "存储选项", pg_catalog.obj_description(c.oid,'pg_class') AS "注释",
                      (SELECT conname::text FROM pg_catalog.pg_constraint WHERE conrelid=c.oid AND contype='p') AS "主键约束"
               FROM pg_catalog.pg_class c LEFT JOIN pg_catalog.pg_am am ON c.relam=am.oid WHERE c.oid=$1::text::regclass"#,
            params,
        )?;
        let opt = options.rows.first().context("表不存在")?;
        let indexes = self.metadata(
            "SELECT ix.relname::text,pg_catalog.pg_get_indexdef(ix.oid),c.contype::text,pg_catalog.pg_get_constraintdef(c.oid),pg_catalog.obj_description(ix.oid,'pg_class'),am.amname::text
             FROM pg_catalog.pg_index i JOIN pg_catalog.pg_class ix ON ix.oid=i.indexrelid JOIN pg_catalog.pg_am am ON am.oid=ix.relam
             LEFT JOIN pg_catalog.pg_constraint c ON c.conindid=ix.oid AND c.conrelid=i.indrelid AND c.contype IN ('u','x')
             WHERE i.indrelid=$1::text::regclass AND NOT i.indisprimary ORDER BY ix.relname",params)?;
        let constraints=self.metadata(
            "SELECT c.conname::text,c.contype::text,pg_catalog.pg_get_constraintdef(c.oid),n.nspname::text,r.relname::text
             FROM pg_catalog.pg_constraint c LEFT JOIN pg_catalog.pg_class r ON r.oid=c.confrelid
             LEFT JOIN pg_catalog.pg_namespace n ON n.oid=r.relnamespace
             WHERE c.conrelid=$1::text::regclass AND c.contype IN ('c','f') ORDER BY c.conname",params)?;
        let triggers=self.metadata(
            "SELECT tgname::text,pg_catalog.pg_get_triggerdef(oid),tgenabled::text
             FROM pg_catalog.pg_trigger WHERE tgrelid=$1::text::regclass AND NOT tgisinternal ORDER BY tgname",params)?;
        let (mut objects, trigger_context) = objects::pg_objects(indexes, constraints, triggers)?;
        objects.options = TableOptions {
            access_method: cell(opt, 0),
            owner: cell(opt, 1),
            storage: cell(opt, 2),
            ..Default::default()
        };
        Ok(DesignCatalog {
            snapshot: DesignSnapshot {
                definition: TableDefinition {
                    fields: columns,
                    comment: cell(opt, 3),
                    objects,
                },
                primary_name: cell(opt, 4),
                mysql_fields: vec![],
                sqlite_definition: None,
                trigger_context,
            },
        })
    }
    pub(super) fn save_design(&mut self, t: &TableRef, edit: &DesignEdit) -> Result<BrowseReply> {
        // The browser discards this connection on error; an uncommitted transaction rolls back.
        let lock = if edit.before.is_some() {
            format!(
                "LOCK TABLE {} IN ACCESS EXCLUSIVE MODE",
                t.qualified_name(DriverKind::Postgres)?
            )
        } else {
            String::new()
        };
        self.runtime.block_on(self.client.batch_execute(&format!("BEGIN; SET LOCAL statement_timeout='30s'; SET LOCAL standard_conforming_strings=on; {lock}")))?;
        if let Some(before) = &edit.before {
            ensure!(
                &self.table_design(t)?.snapshot == before,
                "表结构已更改，请重新载入设计后保存"
            );
        }
        let sql = edit.sql(t, DriverKind::Postgres)?;
        ensure!(!sql.is_empty(), "没有可保存的改动");
        self.runtime.block_on(async {
            for (i, statement) in sql.iter().enumerate() {
                tokio::time::timeout(QUERY_TIMEOUT, self.client.execute(statement, &[]))
                    .await
                    .context("保存表设计超时")?
                    .with_context(|| {
                        format!(
                            "第 {} / {} 条设计语句失败，本次事务将回滚",
                            i + 1,
                            sql.len()
                        )
                    })?;
            }
            tokio::time::timeout(QUERY_TIMEOUT, self.client.batch_execute("COMMIT"))
                .await
                .context("提交超时，请刷新核对结果")??;
            Ok(BrowseReply::TableChanged)
        })
    }
}
