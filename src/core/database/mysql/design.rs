use super::MysqlDriver;
use crate::database::DriverKind;
use crate::database::catalog::design::{
    DesignCatalog, DesignEdit, DesignItem, DesignSnapshot, ItemGroup, PartialDesign,
    TableDefinition, TableOptions, cell, fields, objects, sql_parts,
};
use crate::database::catalog::{BrowseReply, TableRef, quote_identifier};
use ::mysql::prelude::Queryable;
use anyhow::{Context, Result, ensure};

impl MysqlDriver {
    fn design_mode(&mut self) -> Result<String> {
        let previous: String = self
            .0
            .query_first("SELECT @@SESSION.sql_mode")?
            .context("读取 SQL 模式失败")?;
        let mut modes: Vec<_> = previous
            .split(',')
            .filter(|s| !s.is_empty() && *s != "ANSI_QUOTES")
            .collect();
        if !modes.contains(&"NO_BACKSLASH_ESCAPES") {
            modes.push("NO_BACKSLASH_ESCAPES");
        }
        self.0
            .exec_drop("SET SESSION sql_mode = ?", (modes.join(","),))?;
        Ok(previous)
    }
    fn design_catalog(&mut self, t: &TableRef) -> Result<DesignCatalog> {
        let params = mysql::Params::from((&t.database, &t.name));
        let columns = fields(self.metadata(
            "SELECT c.COLUMN_NAME, c.COLUMN_TYPE, c.IS_NULLABLE, c.GENERATION_EXPRESSION,
                    k.ORDINAL_POSITION, c.COLUMN_COMMENT
             FROM information_schema.COLUMNS c
             LEFT JOIN information_schema.KEY_COLUMN_USAGE k ON k.TABLE_SCHEMA=c.TABLE_SCHEMA
                 AND k.TABLE_NAME=c.TABLE_NAME AND k.COLUMN_NAME=c.COLUMN_NAME AND k.CONSTRAINT_NAME='PRIMARY'
             WHERE c.TABLE_SCHEMA=? AND c.TABLE_NAME=? ORDER BY c.ORDINAL_POSITION",
            params.clone(),
        )?);
        ensure!(!columns.is_empty(), "表不存在或无权读取其结构");
        let (_, create): (String, String) = self
            .0
            .query_first(format!(
                "SHOW CREATE TABLE {}",
                t.qualified_name(DriverKind::Mysql)?
            ))?
            .context("无法读取建表定义")?;
        let body = sql_parts(&create, false)?
            .into_iter()
            .find_map(|part| part.strip_prefix('(')?.strip_suffix(')'))
            .context("无法识别服务器建表定义")?;
        let parts = sql_parts(body, true)?;
        let mut raw = vec![];
        for (i, f) in columns.iter().enumerate() {
            let line = parts.get(i).context("字段定义缺失")?;
            let prefix = quote_identifier(DriverKind::Mysql, &f.name);
            raw.push(
                line.strip_prefix(&prefix)
                    .or_else(|| line.strip_prefix(&f.name))
                    .and_then(|s| s.strip_prefix(' '))
                    .context("无法匹配服务器字段定义")?
                    .to_owned(),
            );
        }
        let mut objects = objects::mysql_objects(&parts[columns.len()..])?;
        let references = self.metadata(
            "SELECT k.CONSTRAINT_NAME,k.REFERENCED_TABLE_SCHEMA,k.REFERENCED_TABLE_NAME,r.DELETE_RULE,r.UPDATE_RULE
             FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r
             ON k.CONSTRAINT_SCHEMA=r.CONSTRAINT_SCHEMA AND k.CONSTRAINT_NAME=r.CONSTRAINT_NAME AND k.TABLE_NAME=r.TABLE_NAME
             WHERE k.TABLE_SCHEMA=? AND k.TABLE_NAME=? AND k.ORDINAL_POSITION=1 AND k.REFERENCED_TABLE_NAME IS NOT NULL",
            params.clone(),
        )?;
        for item in objects.items_mut(ItemGroup::ForeignKey) {
            let row = references
                .rows
                .iter()
                .find(|r| cell(r, 0) == item.name)
                .context("缺少外键引用表信息")?;
            item.referenced_schema = cell(row, 1);
            item.referenced_table = cell(row, 2);
            item.on_delete = cell(row, 3);
            item.on_update = cell(row, 4);
        }
        let statistics = self.metadata(
            "SELECT INDEX_NAME,INDEX_TYPE,INDEX_COMMENT FROM information_schema.STATISTICS
             WHERE TABLE_SCHEMA=? AND TABLE_NAME=? AND SEQ_IN_INDEX=1",
            params.clone(),
        )?;
        for item in objects.items_mut(ItemGroup::Index) {
            if let Some(row) = statistics.rows.iter().find(|r| cell(r, 0) == item.name) {
                item.index_method = cell(row, 1);
                item.index_comment = cell(row, 2);
            }
        }
        for (i, raw) in raw.iter().enumerate() {
            if let Some((expression, _)) = objects::inline_check(raw)? {
                let mut item = DesignItem::existing(columns[i].name.clone(), "", &expression, "");
                item.inline_column = Some(i);
                objects.items_mut(ItemGroup::Check).push(item);
            }
        }
        let triggers = self.metadata(
            "SELECT TRIGGER_NAME,ACTION_TIMING,EVENT_MANIPULATION,ACTION_STATEMENT,DEFINER,SQL_MODE,ACTION_ORDER
             FROM information_schema.TRIGGERS WHERE EVENT_OBJECT_SCHEMA=? AND EVENT_OBJECT_TABLE=?
             ORDER BY ACTION_TIMING, EVENT_MANIPULATION, ACTION_ORDER", params.clone(),
        )?;
        let mut trigger_context = std::collections::BTreeMap::new();
        for row in triggers.rows {
            let name = cell(&row, 0);
            let timing = format!("{} {}", cell(&row, 1), cell(&row, 2));
            objects
                .items_mut(ItemGroup::Trigger)
                .push(DesignItem::existing(
                    name.clone(),
                    &timing,
                    &cell(&row, 3),
                    "",
                ));
            trigger_context.insert(
                name,
                objects::TriggerContext {
                    definer: cell(&row, 4),
                    mode: cell(&row, 5),
                    order: cell(&row, 6),
                    ..Default::default()
                },
            );
        }
        let options = self.metadata(
            "SELECT ENGINE AS 引擎, TABLE_COLLATION AS 排序规则, ROW_FORMAT AS 行格式,
                    CREATE_OPTIONS AS 选项, TABLE_COMMENT AS 注释
             FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?",
            params,
        )?;
        let row = options.rows.first().context("表不存在")?;
        objects.options = TableOptions {
            engine: cell(row, 0),
            collation: cell(row, 1),
            row_format: cell(row, 2),
            ..Default::default()
        };
        Ok(DesignCatalog {
            snapshot: DesignSnapshot {
                definition: TableDefinition {
                    fields: columns,
                    comment: cell(row, 4),
                    objects,
                },
                primary_name: "PRIMARY".into(),
                mysql_fields: raw,
                sqlite_definition: None,
                trigger_context,
            },
        })
    }
    pub(super) fn table_design(&mut self, t: &TableRef) -> Result<DesignCatalog> {
        let previous = self.design_mode()?;
        let catalog = self.design_catalog(t);
        self.0.exec_drop("SET SESSION sql_mode = ?", (previous,))?;
        catalog
    }
    pub(super) fn save_design(&mut self, t: &TableRef, edit: &DesignEdit) -> Result<BrowseReply> {
        self.design_mode()?;
        if let Some(before) = &edit.before {
            ensure!(
                &self.design_catalog(t)?.snapshot == before,
                "表结构已更改，请重新载入设计后保存"
            );
        }
        let plan = edit.save_plan(t, DriverKind::Mysql)?;
        let sql = plan.statements;
        ensure!(!sql.is_empty(), "没有可保存的改动");
        for (i, statement) in sql.iter().enumerate() {
            if let Err(cause) = self.0.query_drop(statement) {
                let confirmed = matches!(&cause, mysql::Error::MySqlError(_));
                let error = anyhow::Error::new(cause).context(format!(
                    "第 {} / {} 条设计语句失败，此前已执行 {} 条",
                    i + 1,
                    sql.len(),
                    i
                ));
                if i > 0 && confirmed {
                    let catalog = self
                        .table_design(t)
                        .map_err(|e| anyhow::anyhow!("{error:#}；无法重新读取表设计：{e:#}"))?;
                    let draft =
                        if plan.table_statement.is_some_and(|step| step >= i) {
                            // Only preliminary FK drops succeeded; columns still use the original ordinals.
                            let mut draft = edit.after.clone();
                            let current = catalog
                                .snapshot
                                .definition
                                .objects
                                .items(ItemGroup::ForeignKey);
                            for fk in draft.objects.items_mut(ItemGroup::ForeignKey) {
                                if fk.original.as_ref().is_some_and(|name| {
                                    !current.iter().any(|item| &item.name == name)
                                }) {
                                    fk.original = None;
                                }
                            }
                            draft
                        } else {
                            let applied = plan
                                .trigger_steps
                                .iter()
                                .take_while(|(step, _)| *step < i)
                                .map(|(_, name)| name.as_str())
                                .collect();
                            objects::remaining_triggers(edit, &catalog, &applied)
                        };
                    return Err(error.context(PartialDesign {
                        catalog,
                        draft,
                        completed: i,
                    }));
                }
                return Err(error);
            }
        }
        Ok(BrowseReply::TableChanged)
    }
}
