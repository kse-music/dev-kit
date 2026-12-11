use super::{table::quote, *};
use crate::database::catalog::{
    TableChange,
    design::{DesignCatalog, DesignSnapshot, TableDefinition, cell, dictionary, fields},
};
use anyhow::ensure;

impl Oracle {
    pub(super) fn table_design(&self, table: &TableRef) -> Result<DesignCatalog> {
        let params = [table.schema.as_deref().context("请选择模式")?, &table.name];
        // DATA_DEFAULT and SEARCH_CONDITION are LONG on 11g; read them directly.
        let mut columns = self.query("SELECT c.COLUMN_NAME,LOWER(c.DATA_TYPE) ||
            CASE WHEN c.DATA_TYPE IN ('CHAR','VARCHAR2') THEN '(' || c.CHAR_LENGTH || CASE c.CHAR_USED WHEN 'C' THEN ' CHAR' ELSE ' BYTE' END || ')'
                 WHEN c.DATA_TYPE IN ('NCHAR','NVARCHAR2') THEN '(' || c.CHAR_LENGTH || ')'
                 WHEN c.DATA_TYPE='RAW' THEN '(' || c.DATA_LENGTH || ')'
                 WHEN c.DATA_TYPE='NUMBER' AND c.DATA_PRECISION IS NOT NULL THEN '(' || c.DATA_PRECISION || ',' || NVL(c.DATA_SCALE,0) || ')' END,
            CASE c.NULLABLE WHEN 'N' THEN 'NO' ELSE 'YES' END,c.DATA_DEFAULT,k.POSITION,f.COMMENTS,c.VIRTUAL_COLUMN
            FROM ALL_TAB_COLS c LEFT JOIN ALL_COL_COMMENTS f ON f.OWNER=c.OWNER AND f.TABLE_NAME=c.TABLE_NAME AND f.COLUMN_NAME=c.COLUMN_NAME
            LEFT JOIN (SELECT x.OWNER,x.TABLE_NAME,x.COLUMN_NAME,x.POSITION FROM ALL_CONS_COLUMNS x JOIN ALL_CONSTRAINTS p
                ON p.OWNER=x.OWNER AND p.CONSTRAINT_NAME=x.CONSTRAINT_NAME WHERE p.CONSTRAINT_TYPE='P') k
            ON k.OWNER=c.OWNER AND k.TABLE_NAME=c.TABLE_NAME AND k.COLUMN_NAME=c.COLUMN_NAME
            WHERE c.OWNER=:1 AND c.TABLE_NAME=:2 AND c.HIDDEN_COLUMN='NO' ORDER BY c.COLUMN_ID", &params)?;
        ensure!(!columns.rows.is_empty(), "表不存在或无权查看字段");
        for row in &mut columns.rows {
            if row[6].text() != "YES" {
                row[3] = Cell::Null;
            }
        }
        let primary = self.query("SELECT CONSTRAINT_NAME FROM ALL_CONSTRAINTS WHERE OWNER=:1 AND TABLE_NAME=:2 AND CONSTRAINT_TYPE='P'",&params)?;
        let comment = self.query(
            "SELECT COMMENTS FROM ALL_TAB_COMMENTS WHERE OWNER=:1 AND TABLE_NAME=:2",
            &params,
        )?;
        let indexes = self.query("SELECT i.INDEX_NAME,i.UNIQUENESS,k.COLUMN_NAME,k.DESCEND FROM ALL_INDEXES i
            JOIN ALL_IND_COLUMNS k ON k.INDEX_OWNER=i.OWNER AND k.INDEX_NAME=i.INDEX_NAME
            WHERE i.TABLE_OWNER=:1 AND i.TABLE_NAME=:2 AND i.GENERATED='N' AND NOT EXISTS (SELECT 1 FROM ALL_CONSTRAINTS c
            WHERE c.OWNER=i.TABLE_OWNER AND c.TABLE_NAME=i.TABLE_NAME AND c.CONSTRAINT_TYPE IN ('P','U')
            AND NVL(c.INDEX_OWNER,c.OWNER)=i.OWNER AND NVL(c.INDEX_NAME,c.CONSTRAINT_NAME)=i.INDEX_NAME) ORDER BY i.INDEX_NAME,k.COLUMN_POSITION",&params)?;
        let cons = self.query("SELECT c.CONSTRAINT_NAME,c.CONSTRAINT_TYPE,c.SEARCH_CONDITION,k.COLUMN_NAME,
            r.OWNER,r.TABLE_NAME,rk.COLUMN_NAME,CASE WHEN c.DELETE_RULE<>'NO ACTION' THEN c.DELETE_RULE END
            FROM ALL_CONSTRAINTS c LEFT JOIN ALL_CONS_COLUMNS k ON k.OWNER=c.OWNER AND k.CONSTRAINT_NAME=c.CONSTRAINT_NAME
            LEFT JOIN ALL_CONSTRAINTS r ON r.OWNER=c.R_OWNER AND r.CONSTRAINT_NAME=c.R_CONSTRAINT_NAME
            LEFT JOIN ALL_CONS_COLUMNS rk ON rk.OWNER=r.OWNER AND rk.CONSTRAINT_NAME=r.CONSTRAINT_NAME AND rk.POSITION=k.POSITION
            WHERE c.OWNER=:1 AND c.TABLE_NAME=:2 AND c.CONSTRAINT_TYPE IN ('C','U','R') ORDER BY c.CONSTRAINT_NAME,k.POSITION",&params)?;
        let triggers = self.query(
            "SELECT TRIGGER_NAME,TRIGGER_TYPE,TRIGGERING_EVENT,TRIGGER_BODY FROM ALL_TRIGGERS
            WHERE TABLE_OWNER=:1 AND TABLE_NAME=:2 ORDER BY TRIGGER_NAME",
            &params,
        )?;
        Ok(DesignCatalog {
            snapshot: DesignSnapshot {
                primary_name: primary.rows.first().map(|r| cell(r, 0)).unwrap_or_default(),
                definition: TableDefinition {
                    fields: fields(columns),
                    comment: comment.rows.first().map(|r| cell(r, 0)).unwrap_or_default(),
                    objects: dictionary::objects(indexes, cons, triggers),
                },
                ..Default::default()
            },
        })
    }

    pub(super) fn change_table(
        &self,
        table: &TableRef,
        change: &TableChange,
    ) -> Result<BrowseReply> {
        let kind = DriverKind::Oracle;
        change.validate(kind, table)?;
        let schema = table.schema.as_deref().context("请选择模式")?;
        if matches!(change, TableChange::Create(_))
            || matches!(change,TableChange::Design(edit) if edit.before.is_none())
        {
            let predicate = if self.major >= 12 {
                "ORACLE_MAINTAINED='N'"
            } else {
                "USERNAME NOT IN ('SYS','SYSTEM')"
            };
            ensure!(
                !self
                    .query(
                        &format!("SELECT 1 FROM ALL_USERS WHERE USERNAME=:1 AND {predicate}"),
                        &[schema]
                    )?
                    .rows
                    .is_empty(),
                "请选择自建模式"
            );
        } else {
            ensure!(self.writable_table(table)?, "系统对象和视图只供浏览");
        }
        match change {
            TableChange::Design(edit) => {
                if let Some(before) = &edit.before {
                    ensure!(
                        &self.table_design(table)?.snapshot == before,
                        "表结构已更改，请重新载入设计后保存"
                    );
                }
                let statements = edit.sql(table, kind)?;
                ensure!(!statements.is_empty(), "没有可保存的改动");
                for (i, sql) in statements.iter().enumerate() {
                    self.connection.execute(sql, &[]).with_context(|| {
                        format!("第 {} 条设计语句失败，此前已执行 {i} 条，请刷新核对", i + 1)
                    })?;
                }
            }
            TableChange::Copy(name) | TableChange::CopyStructure(name) => {
                self.copy_table(table, name, matches!(change, TableChange::Copy(_)))?;
            }
            _ => {
                self.connection
                    .execute(&change.statement(table, kind)?, &[])?;
                if matches!(change, TableChange::DeleteRows) {
                    self.connection
                        .commit()
                        .context("清空操作的提交结果未确认，请刷新核对")?;
                }
            }
        }
        Ok(BrowseReply::TableChanged)
    }

    fn copy_table(&self, table: &TableRef, new_name: &str, with_data: bool) -> Result<()> {
        let schema = table.schema.as_deref().context("请选择模式")?;
        let target = TableRef {
            name: new_name.into(),
            ..table.clone()
        }
        .qualified_name(DriverKind::Oracle)?;
        let source = table.qualified_name(DriverKind::Oracle)?;
        // Let Oracle remap dictionary objects so quoted identifiers, expressions and defaults survive the copy.
        let sql = "DECLARE h NUMBER; m NUMBER; d NUMBER; ddls SYS.KU$_DDLS;
            BEGIN h:=SYS.DBMS_METADATA.OPEN('TABLE');
              SYS.DBMS_METADATA.SET_FILTER(h,'SCHEMA',:owner);
              SYS.DBMS_METADATA.SET_FILTER(h,'NAME',:src);
              m:=SYS.DBMS_METADATA.ADD_TRANSFORM(h,'MODIFY');
              SYS.DBMS_METADATA.SET_REMAP_PARAM(m,'REMAP_NAME',:src,:dst);
              FOR c IN (SELECT CONSTRAINT_NAME FROM ALL_CONSTRAINTS WHERE OWNER=:owner AND TABLE_NAME=:src AND GENERATED='USER NAME') LOOP
                m:=SYS.DBMS_METADATA.ADD_TRANSFORM(h,'MODIFY');
                SYS.DBMS_METADATA.SET_REMAP_PARAM(m,'REMAP_NAME',c.CONSTRAINT_NAME,'DK_'||SUBSTR(RAWTOHEX(SYS_GUID()),1,24));
              END LOOP;
              d:=SYS.DBMS_METADATA.ADD_TRANSFORM(h,'DDL');
              SYS.DBMS_METADATA.SET_TRANSFORM_PARAM(d,'SEGMENT_ATTRIBUTES',FALSE);
              ddls:=SYS.DBMS_METADATA.FETCH_DDL(h); SYS.DBMS_METADATA.CLOSE(h);
              FOR i IN 1..ddls.COUNT LOOP EXECUTE IMMEDIATE ddls(i).ddlText; END LOOP;
            END;";
        self.connection.execute_named(
            sql,
            &[("owner", &schema), ("src", &table.name), ("dst", &new_name)],
        )?;
        if with_data {
            let (before, after) = self.identity_copy_steps(table, &target)?;
            if let Some(sql) = before {
                self.connection
                    .execute(&sql, &[])
                    .context("目标表已创建，准备复制标识列失败")?;
            }
            let columns = self
                .stored_columns(table)?
                .iter()
                .map(|s| quote(s))
                .collect::<Vec<_>>()
                .join(", ");
            let insert = self
                .connection
                .execute(
                    &format!("INSERT INTO {target} ({columns}) SELECT {columns} FROM {source}"),
                    &[],
                )
                .context("目标表已创建，复制数据失败，请核对目标表");
            if let Some(sql) = after {
                self.connection
                    .execute(&sql, &[])
                    .context("目标表已创建，恢复标识列规则失败，请核对目标表")?;
            }
            insert?;
            self.connection
                .commit()
                .context("目标表已创建，复制数据的提交结果未确认")?;
        }
        for ddl in self.comments(table, &target)? {
            self.connection
                .execute(&ddl, &[])
                .context("目标表已创建，复制注释失败")?;
        }
        for row in self.dependent_objects(table)?.rows {
            let (ty, name, owner) = (row[0].text(), row[1].text(), row[2].text());
            ensure!(
                owner == schema,
                "目标表已创建，无法在当前模式中复制其他模式拥有的索引或触发器"
            );
            let new_object = format!(
                "DK_{}",
                &uuid::Uuid::new_v4().simple().to_string().to_uppercase()[..24]
            );
            let ddl = self.ddl_script(&ty, &name, &owner)?;
            for statement in script::statements(&ddl)? {
                let renamed = script::copy_dependent(
                    statement,
                    &ty,
                    &owner,
                    &name,
                    &new_object,
                    &table.name,
                    new_name,
                )
                .with_context(|| format!("目标表已创建，无法复制 {ty} {name} 的定义"))?;
                self.connection
                    .execute(&renamed, &[])
                    .with_context(|| format!("目标表已创建，复制 {ty} {name} 失败，请刷新核对"))?;
            }
        }
        Ok(())
    }

    pub(super) fn dependent_objects(&self, table: &TableRef) -> Result<ResultSet> {
        let owner = table.schema.as_deref().context("请选择模式")?;
        self.query("SELECT 'INDEX', i.INDEX_NAME, i.OWNER FROM ALL_INDEXES i WHERE i.TABLE_OWNER=:1 AND i.TABLE_NAME=:2
            AND i.GENERATED='N' AND NOT EXISTS (SELECT 1 FROM ALL_CONSTRAINTS k WHERE k.OWNER=i.TABLE_OWNER AND k.TABLE_NAME=i.TABLE_NAME AND k.CONSTRAINT_TYPE IN ('P','U')
            AND NVL(k.INDEX_OWNER,k.OWNER)=i.OWNER AND NVL(k.INDEX_NAME,k.CONSTRAINT_NAME)=i.INDEX_NAME)
            UNION ALL SELECT 'TRIGGER',TRIGGER_NAME,OWNER FROM ALL_TRIGGERS WHERE TABLE_OWNER=:3 AND TABLE_NAME=:4", &[owner,&table.name,owner,&table.name])
    }

    pub(super) fn comments(&self, table: &TableRef, target: &str) -> Result<Vec<String>> {
        let owner = table.schema.as_deref().context("请选择模式")?;
        let rows=self.query("SELECT NULL,COMMENTS FROM ALL_TAB_COMMENTS WHERE OWNER=:1 AND TABLE_NAME=:2 AND COMMENTS IS NOT NULL
            UNION ALL SELECT COLUMN_NAME,COMMENTS FROM ALL_COL_COMMENTS WHERE OWNER=:3 AND TABLE_NAME=:4 AND COMMENTS IS NOT NULL",
            &[owner,&table.name,owner,&table.name])?;
        Ok(rows
            .rows
            .into_iter()
            .map(|row| {
                let object = if row[0] == Cell::Null {
                    format!("TABLE {target}")
                } else {
                    format!("COLUMN {target}.{}", quote(&row[0].text()))
                };
                format!(
                    "COMMENT ON {object} IS '{}'",
                    row[1].text().replace('\'', "''")
                )
            })
            .collect())
    }

    pub(super) fn identity_copy_steps(
        &self,
        table: &TableRef,
        target: &str,
    ) -> Result<(Option<String>, Option<String>)> {
        if self.major < 12 {
            return Ok((None, None));
        }
        let rows=self.query("SELECT i.COLUMN_NAME,i.GENERATION_TYPE,c.DEFAULT_ON_NULL FROM ALL_TAB_IDENTITY_COLS i
            JOIN ALL_TAB_COLS c ON c.OWNER=i.OWNER AND c.TABLE_NAME=i.TABLE_NAME AND c.COLUMN_NAME=i.COLUMN_NAME
            WHERE i.OWNER=:1 AND i.TABLE_NAME=:2",&[table.schema.as_deref().context("请选择模式")?,&table.name])?;
        let Some(row) = rows.rows.first() else {
            return Ok((None, None));
        };
        let generation = match row[1].text().as_str() {
            "ALWAYS" => "ALWAYS",
            "BY DEFAULT" if row[2].text() == "YES" => "BY DEFAULT ON NULL",
            "BY DEFAULT" => "BY DEFAULT",
            "BY DEFAULT ON NULL" => "BY DEFAULT ON NULL",
            _ => anyhow::bail!("无法识别标识列的生成规则"),
        };
        let col = quote(&row[0].text());
        let before = (generation == "ALWAYS").then(|| {
            format!("ALTER TABLE {target} MODIFY ({col} GENERATED BY DEFAULT AS IDENTITY)")
        });
        let after = format!(
            "ALTER TABLE {target} MODIFY ({col} GENERATED {generation} AS IDENTITY (START WITH LIMIT VALUE))"
        );
        Ok((before, Some(after)))
    }

    pub(super) fn stored_columns(&self, table: &TableRef) -> Result<Vec<String>> {
        let stored = if self.major >= 12 {
            "(HIDDEN_COLUMN='NO' OR USER_GENERATED='YES')"
        } else {
            "HIDDEN_COLUMN='NO'"
        };
        let rows = self.query(
            &format!(
                "SELECT COLUMN_NAME FROM ALL_TAB_COLS WHERE OWNER=:1 AND TABLE_NAME=:2 AND {stored}
            AND VIRTUAL_COLUMN='NO' ORDER BY INTERNAL_COLUMN_ID"
            ),
            &[table.schema.as_deref().context("请选择模式")?, &table.name],
        )?;
        ensure!(!rows.rows.is_empty(), "没有可复制的数据列");
        Ok(rows.rows.iter().map(|r| r[0].text()).collect())
    }
}
