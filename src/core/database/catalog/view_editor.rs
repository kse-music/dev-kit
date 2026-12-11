use super::{TableRef, validate_name};
use crate::database::DriverKind;
use anyhow::{Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlView {
    pub query: String,
    pub materialized: bool,
    pub options: ViewOptions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewOptions {
    pub check: Option<ViewCheck>,
    pub algorithm: Option<MysqlAlgorithm>,
    pub security_invoker: bool,
    pub security_barrier: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewCheck {
    Local,
    Cascaded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MysqlAlgorithm {
    Merge,
    TempTable,
}

impl SqlView {
    pub fn definition(&self) -> &str {
        self.query
            .trim()
            .strip_suffix(';')
            .unwrap_or(self.query.trim())
            .trim_end()
    }

    pub fn create_sql(&self, kind: DriverKind, table: &TableRef, replace: bool) -> Result<String> {
        validate_name(kind, &table.name)?;
        ensure!(
            !self.materialized
                || matches!(
                    kind,
                    DriverKind::Postgres | DriverKind::Dameng | DriverKind::Oracle
                ),
            "此驱动不支持物化视图"
        );
        ensure!(
            !self.materialized || !replace,
            "修改物化视图的定义需要显式重建"
        );
        ensure!(!self.definition().is_empty(), "请输入视图定义");
        let object = if self.materialized {
            "MATERIALIZED VIEW"
        } else {
            "VIEW"
        };
        let create = if replace && kind != DriverKind::Sqlite {
            "CREATE OR REPLACE"
        } else {
            "CREATE"
        };
        let mut modifiers = String::new();
        if kind == DriverKind::Mysql {
            if let Some(algorithm) = self.options.algorithm {
                modifiers.push_str(match algorithm {
                    MysqlAlgorithm::Merge => " ALGORITHM = MERGE",
                    MysqlAlgorithm::TempTable => " ALGORITHM = TEMPTABLE",
                });
            }
            if self.options.security_invoker {
                modifiers.push_str(" SQL SECURITY INVOKER");
            }
        }
        let mut name = table.qualified_name(kind)?;
        if kind == DriverKind::Postgres && self.options.security_barrier && !self.materialized {
            name.push_str(" WITH (security_barrier = true)");
        }
        let check = match self.options.check.filter(|_| {
            matches!(
                kind,
                DriverKind::Mysql | DriverKind::Postgres | DriverKind::Dameng | DriverKind::Oracle
            ) && !self.materialized
        }) {
            Some(_) if kind == DriverKind::Oracle => "WITH CHECK OPTION\n",
            Some(ViewCheck::Local) => "WITH LOCAL CHECK OPTION\n",
            Some(ViewCheck::Cascaded) => "WITH CASCADED CHECK OPTION\n",
            None => "",
        };
        Ok(format!(
            "{create}{modifiers} {object} {name} AS\n{}\n{check}",
            self.definition(),
        ))
    }

    pub(in crate::database) fn preview_sql(
        &self,
        kind: DriverKind,
        explain: bool,
    ) -> Result<String> {
        ensure!(!self.definition().is_empty(), "请输入视图定义");
        if kind == DriverKind::Oracle {
            return Ok(format!(
                "SELECT * FROM (\n{}\n) WHERE ROWNUM <= 100",
                self.definition()
            ));
        }
        let statement = format!(
            "SELECT * FROM (\n{}\n) AS devkit_view_preview LIMIT 100",
            self.definition()
        );
        Ok(if explain {
            format!(
                "{} {statement}",
                if kind == DriverKind::Sqlite {
                    "EXPLAIN QUERY PLAN"
                } else {
                    "EXPLAIN"
                }
            )
        } else {
            statement
        })
    }
}
