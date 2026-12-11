use super::{edit::quote, *};
use crate::database::catalog::{
    TableChange, TableRef,
    design::{
        DesignCatalog, DesignItem, DesignSnapshot, ItemGroup, TableDefinition, TableObjects, cell,
        fields,
    },
};
use anyhow::ensure;

impl TableRef {
    pub fn dameng_index_maintenance(&self, rebuild: bool) -> String {
        let owner = self.database.replace('\'', "''");
        let scope = if self.name.is_empty() {
            String::new()
        } else {
            format!(" AND i.TABLE_NAME='{}'", self.name.replace('\'', "''"))
        };
        let action = if rebuild {
            "SP_REBUILD_INDEX(idx.OWNER, idx.ID)"
        } else {
            "SP_REORGANIZE_INDEX(idx.OWNER, idx.INDEX_NAME)"
        };
        format!(
            "BEGIN
            FOR idx IN (SELECT i.OWNER,i.INDEX_NAME,o.ID FROM SYS.ALL_INDEXES i
                JOIN SYS.SYSOBJECTS s ON s.TYPE$='SCH' AND s.NAME=i.OWNER
                JOIN SYS.SYSOBJECTS o ON o.SCHID=s.ID AND o.SUBTYPE$='INDEX' AND o.NAME=i.INDEX_NAME
                WHERE i.TABLE_OWNER='{owner}' AND i.GENERATED='N' AND i.INDEX_TYPE='NORMAL'{scope})
            LOOP {action}; END LOOP;
        END;"
        )
    }
}

impl DamengDriver {
    pub(super) fn table_design(&mut self, table: &TableRef) -> Result<DesignCatalog> {
        let params = [
            Value::String(table.database.clone()),
            Value::String(table.name.clone()),
        ];
        let columns = self.catalog_query(
            "SELECT c.COLUMN_NAME, LOWER(c.DATA_TYPE) ||
                    CASE WHEN c.DATA_TYPE IN ('CHAR','VARCHAR','VARCHAR2','BINARY','VARBINARY') THEN '(' || TRIM(TO_CHAR(c.DATA_LENGTH)) || ')'
                         WHEN c.DATA_TYPE IN ('DECIMAL','NUMBER','NUMERIC') AND c.DATA_PRECISION IS NOT NULL THEN '(' || TRIM(TO_CHAR(c.DATA_PRECISION)) || ',' || TRIM(TO_CHAR(NVL(c.DATA_SCALE,0))) || ')' ELSE '' END,
                    CASE WHEN c.NULLABLE='N' THEN 'NO' ELSE 'YES' END,
                    CASE WHEN c.VIRTUAL_COLUMN IN ('YES','Y') THEN c.DATA_DEFAULT END,
                    (SELECT k.POSITION FROM SYS.ALL_CONSTRAINTS p JOIN SYS.ALL_CONS_COLUMNS k ON k.OWNER=p.OWNER AND k.CONSTRAINT_NAME=p.CONSTRAINT_NAME WHERE p.CONSTRAINT_TYPE='P' AND p.OWNER=c.OWNER AND p.TABLE_NAME=c.TABLE_NAME AND k.COLUMN_NAME=c.COLUMN_NAME),
                    f.COMMENT$
             FROM SYS.ALL_TAB_COLS c LEFT JOIN SYS.SYSCOLUMNCOMMENTS f ON f.SCHNAME=c.OWNER AND f.TVNAME=c.TABLE_NAME AND f.COLNAME=c.COLUMN_NAME
             WHERE c.OWNER=? AND c.TABLE_NAME=? AND c.HIDDEN_COLUMN='NO' ORDER BY c.COLUMN_ID", &params)?;
        ensure!(!columns.rows.is_empty(), "表不存在或无权查看字段");
        let primary_name=self.names("SELECT CONSTRAINT_NAME FROM SYS.ALL_CONSTRAINTS WHERE OWNER=? AND TABLE_NAME=? AND CONSTRAINT_TYPE='P'",&params)?.pop().unwrap_or_default();
        let comments = self.catalog_query(
            "SELECT COMMENT$ FROM SYS.SYSTABLECOMMENTS WHERE SCHNAME=? AND TVNAME=?",
            &params,
        )?;
        let mut objects = TableObjects::default();
        let indexes=self.catalog_query("SELECT i.INDEX_NAME, i.UNIQUENESS, k.COLUMN_NAME, k.DESCEND
             FROM SYS.ALL_INDEXES i JOIN SYS.ALL_IND_COLUMNS k ON k.INDEX_OWNER=i.OWNER AND k.INDEX_NAME=i.INDEX_NAME
             WHERE i.TABLE_OWNER=? AND i.TABLE_NAME=? AND NOT EXISTS (SELECT 1 FROM SYS.ALL_CONSTRAINTS c WHERE c.OWNER=i.TABLE_OWNER AND c.TABLE_NAME=i.TABLE_NAME AND c.INDEX_NAME=i.INDEX_NAME)
             ORDER BY i.INDEX_NAME,k.COLUMN_POSITION",&params)?;
        for group in indexes.rows.chunk_by(|a, b| a[0] == b[0]) {
            let row = &group[0];
            let keys = group
                .iter()
                .map(|r| {
                    format!(
                        "{}{}",
                        quote(&cell(r, 2)),
                        if cell(r, 3) == "DESC" { " DESC" } else { "" }
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            objects
                .items_mut(ItemGroup::Index)
                .push(DesignItem::existing(
                    cell(row, 0),
                    if cell(row, 1) == "UNIQUE" {
                        "UNIQUE"
                    } else {
                        "INDEX"
                    },
                    &keys,
                    "",
                ));
        }
        let cons=self.catalog_query("SELECT c.CONSTRAINT_NAME,c.CONSTRAINT_TYPE,c.SEARCH_CONDITION,k.COLUMN_NAME,r.OWNER,r.TABLE_NAME,rk.COLUMN_NAME,c.DELETE_RULE
            FROM SYS.ALL_CONSTRAINTS c LEFT JOIN SYS.ALL_CONS_COLUMNS k ON k.OWNER=c.OWNER AND k.CONSTRAINT_NAME=c.CONSTRAINT_NAME
            LEFT JOIN SYS.ALL_CONSTRAINTS r ON r.OWNER=c.R_OWNER AND r.CONSTRAINT_NAME=c.R_CONSTRAINT_NAME
            LEFT JOIN SYS.ALL_CONS_COLUMNS rk ON rk.OWNER=r.OWNER AND rk.CONSTRAINT_NAME=r.CONSTRAINT_NAME AND rk.POSITION=k.POSITION
            WHERE c.OWNER=? AND c.TABLE_NAME=? AND c.CONSTRAINT_TYPE IN ('C','U','R') ORDER BY c.CONSTRAINT_NAME,k.POSITION",&params)?;
        for group in cons.rows.chunk_by(|a, b| a[0] == b[0]) {
            let row = &group[0];
            let keys = |i| {
                group
                    .iter()
                    .map(|r| quote(&cell(r, i)))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let (kind, item) = match cell(row, 1).as_str() {
                "C" => (
                    ItemGroup::Check,
                    DesignItem::existing(cell(row, 0), "", &cell(row, 2), ""),
                ),
                "U" => (
                    ItemGroup::Index,
                    DesignItem::existing(cell(row, 0), "UNIQUE CONSTRAINT", &keys(3), ""),
                ),
                _ => {
                    let mut item = DesignItem::existing(cell(row, 0), &keys(3), &keys(6), "");
                    item.referenced_schema = cell(row, 4);
                    item.referenced_table = cell(row, 5);
                    item.on_delete = cell(row, 7);
                    (ItemGroup::ForeignKey, item)
                }
            };
            objects.items_mut(kind).push(item);
        }
        let triggers=self.catalog_query("SELECT TRIGGER_NAME,TRIGGERING_TYPE,TRIGGERING_EVENT,TRIGGER_BODY FROM SYS.ALL_TRIGGERS WHERE
                 TABLE_OWNER=? AND TABLE_NAME=? ORDER BY TRIGGER_NAME",&params)?;
        for row in &triggers.rows {
            let timing = cell(row, 1);
            let event = cell(row, 2);
            let qualifier = format!(
                "{} {event}",
                timing
                    .split(" EACH ROW")
                    .next()
                    .unwrap_or(&timing)
                    .trim_end_matches(" STATEMENT")
            );
            let rules = if timing.contains("EACH ROW") {
                "FOR EACH ROW"
            } else {
                ""
            };
            objects
                .items_mut(ItemGroup::Trigger)
                .push(DesignItem::existing(
                    cell(row, 0),
                    &qualifier,
                    &cell(row, 3),
                    rules,
                ));
        }
        Ok(DesignCatalog {
            snapshot: DesignSnapshot {
                definition: TableDefinition {
                    fields: fields(columns),
                    comment: comments
                        .rows
                        .first()
                        .map(|r| cell(r, 0))
                        .unwrap_or_default(),
                    objects,
                },
                primary_name,
                ..Default::default()
            },
        })
    }

    pub(super) fn change_table(
        &mut self,
        table: &TableRef,
        change: &TableChange,
    ) -> Result<BrowseReply> {
        let kind = DriverKind::Dameng;
        ensure!(table.database != "SYS", "系统表只供浏览");
        change.validate(kind, table)?;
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
                    self.ddl(sql).with_context(|| {
                        format!(
                            "第 {} / {} 条设计语句失败，此前已执行 {i} 条，请刷新核对",
                            i + 1,
                            statements.len()
                        )
                    })?;
                }
                Ok(BrowseReply::TableChanged)
            }
            TableChange::Copy(name) | TableChange::CopyStructure(name) => {
                let source = table.qualified_name(kind)?;
                let target = TableRef {
                    name: name.clone(),
                    ..table.clone()
                }
                .qualified_name(kind)?;
                let data = matches!(change, TableChange::Copy(_));
                let (columns, identity) = self.stored_columns(table)?;
                let ddl = self.object_ddl("TABLE", &table.database, &table.name)?;
                let ddl = copy_definition(&ddl, &source, &target)?;
                let related = self.table_extras(table, Some(&target))?;
                self.ddl(&ddl)?;
                if data {
                    if identity {
                        self.ddl(&format!("SET IDENTITY_INSERT {target} ON"))
                            .context("目标表已建立，未能启用自增值复制")?;
                    }
                    self.ddl(&format!(
                        "INSERT INTO {target} ({columns}) SELECT {columns} FROM {source}"
                    ))
                    .context("目标表已建立，复制记录失败，请核对目标表")?;
                }
                for statement in related {
                    self.ddl(&statement)
                        .context("目标表已建立，未能复制全部索引或注释，请刷新核对")?;
                }
                Ok(BrowseReply::TableChanged)
            }
            _ => self.ddl(&change.statement(table, kind)?),
        }
    }

    pub(super) fn stored_columns(&mut self, table: &TableRef) -> Result<(String, bool)> {
        let rows=self.catalog_query("SELECT c.COLUMN_NAME,BITAND(sc.INFO2,1) FROM SYS.ALL_TAB_COLS c JOIN SYS.SYSOBJECTS s ON
                 s.TYPE$='SCH' AND s.NAME=c.OWNER JOIN SYS.SYSOBJECTS t ON t.SCHID=s.ID AND t.NAME=c.TABLE_NAME
                 AND t.TYPE$='SCHOBJ' JOIN SYS.SYSCOLUMNS sc ON sc.ID=t.ID AND sc.NAME=c.COLUMN_NAME WHERE
                 c.OWNER=? AND c.TABLE_NAME=? AND NVL(c.VIRTUAL_COLUMN,'NO') NOT IN ('YES','Y') AND
                 c.HIDDEN_COLUMN='NO' ORDER BY c.COLUMN_ID",&[Value::String(table.database.clone()),Value::String(table.name.clone())])?;
        ensure!(!rows.rows.is_empty(), "没有可复制的数据列");
        Ok((
            rows.rows
                .iter()
                .map(|r| quote(&cell(r, 0)))
                .collect::<Vec<_>>()
                .join(", "),
            rows.rows.iter().any(|r| cell(r, 1) == "1"),
        ))
    }

    pub(super) fn table_extras(
        &mut self,
        table: &TableRef,
        copy: Option<&str>,
    ) -> Result<Vec<String>> {
        let source = table.qualified_name(DriverKind::Dameng)?;
        let target = copy.unwrap_or(&source);
        let params = [
            Value::String(table.database.clone()),
            Value::String(table.name.clone()),
        ];
        let mut statements = Vec::new();
        let indexes=self.names("SELECT i.INDEX_NAME FROM SYS.ALL_INDEXES i WHERE i.TABLE_OWNER=? AND i.TABLE_NAME=? AND
                 i.GENERATED='N' AND NOT EXISTS(SELECT 1 FROM SYS.ALL_CONSTRAINTS c WHERE c.OWNER=i.TABLE_OWNER
                 AND c.TABLE_NAME=i.TABLE_NAME AND c.INDEX_NAME=i.INDEX_NAME) ORDER BY i.INDEX_NAME",&params)?;
        for ix in indexes {
            let ddl = self.object_ddl("INDEX", &table.database, &ix)?;
            let statement = if copy.is_some() {
                let (head, definition) = ddl
                    .trim()
                    .split_once(&source)
                    .context("索引定义与源表不匹配")?;
                let head = head
                    .trim_end()
                    .strip_suffix("ON")
                    .context("无法识别索引目标")?
                    .trim_end();
                let quoted = quote(&ix);
                let qualified = format!("{}.{}", quote(&table.database), quoted);
                let prefix = head
                    .strip_suffix(&qualified)
                    .or_else(|| head.strip_suffix(&quoted))
                    .or_else(|| head.strip_suffix(&ix))
                    .context("无法识别索引名称")?;
                let new_index = format!("DK_{}", uuid::Uuid::new_v4().simple());
                format!("{prefix}{} ON {target}{definition}", quote(&new_index))
            } else {
                ddl
            };
            statements.push(statement);
        }
        let comments=self.catalog_query("SELECT NULL,COMMENT$ FROM SYS.SYSTABLECOMMENTS WHERE SCHNAME=? AND TVNAME=? UNION ALL SELECT
                 COLNAME,COMMENT$ FROM SYS.SYSCOLUMNCOMMENTS WHERE SCHNAME=? AND TVNAME=?",&[params.clone(),params.clone()].concat())?;
        for row in comments.rows {
            let object = if row[0] == Cell::Null {
                format!("TABLE {target}")
            } else {
                format!("COLUMN {target}.{}", quote(&cell(&row, 0)))
            };
            statements.push(format!(
                "COMMENT ON {object} IS '{}'",
                cell(&row, 1).replace('\'', "''")
            ));
        }
        if copy.is_none() {
            for trigger in self.names("SELECT TRIGGER_NAME FROM SYS.ALL_TRIGGERS WHERE TABLE_OWNER=? AND TABLE_NAME=? ORDER BY TRIGGER_NAME",&params)?{
                statements.push(self.object_ddl("TRIGGER",&table.database,&trigger)?);
            }
        }
        Ok(statements)
    }
}

fn copy_definition(ddl: &str, source: &str, target: &str) -> Result<String> {
    use regex::Regex;
    use std::sync::LazyLock;
    // Rename only the table declared at the start and let DM allocate new constraint names.
    // Literals, quoted identifiers and comments in defaults and CHECK expressions stay intact.
    static CREATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^\s*CREATE\s+TABLE\s+").unwrap());
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)'(?:''|[^'])*'|"(?:""|[^"])*"|--[^\n]*|/\*.*?\*/|\b(?P<constraint>CONSTRAINT)\s+(?:"(?:""|[^"])*"|[\p{L}_][\p{L}\p{N}_$]*)"#).unwrap()
    });
    let head = CREATE.find(ddl).context("无法识别达梦建表定义")?;
    let body = ddl[head.end()..]
        .strip_prefix(source)
        .context("建表定义与源表不匹配")?
        .trim();
    ensure!(body.starts_with('('), "源表类型不支持复制");
    let body = single_statement(body)?;
    let body = TOKENS.replace_all(body, |m: &regex::Captures| {
        if m.name("constraint").is_some() {
            String::new()
        } else {
            m[0].to_owned()
        }
    });
    Ok(format!("CREATE TABLE {target} {body}"))
}
