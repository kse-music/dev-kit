use super::DriverKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplainFormat {
    GridWithJson,
    Json,
    Grid,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatabaseSwitchMode {
    InSession,
    Reconnect { confirm: bool },
}

/// SQL transfer and dump requests share these three catalog protocols.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlTransferKind {
    Mysql,
    Pg,
    Sqlite,
}

impl DriverKind {
    pub fn is_sql(self) -> bool {
        match self {
            Self::Mysql
            | Self::Postgres
            | Self::Sqlite
            | Self::Dameng
            | Self::SqlServer
            | Self::Oracle => true,
            Self::Mongodb | Self::Redis | Self::Elasticsearch => false,
        }
    }

    pub fn supports_completion(self) -> bool {
        self.is_sql() || self == Self::Mongodb
    }

    pub fn supports_chat2db(self) -> bool {
        self.is_sql() || matches!(self, Self::Mongodb | Self::Redis | Self::Elasticsearch)
    }

    pub fn uses_query_selection(self, explain: bool) -> bool {
        self.is_sql() && (explain || self != Self::Postgres)
    }

    pub fn uses_query_preview(self) -> bool {
        matches!(self, Self::Mysql | Self::Postgres | Self::Sqlite)
    }

    pub fn supports_explain(self) -> bool {
        self.explain_format().is_some()
    }

    pub fn explain_format(self) -> Option<ExplainFormat> {
        match self {
            Self::Mysql => Some(ExplainFormat::GridWithJson),
            Self::Postgres | Self::Mongodb => Some(ExplainFormat::Json),
            Self::Sqlite | Self::Dameng => Some(ExplainFormat::Grid),
            Self::Oracle => Some(ExplainFormat::Text),
            Self::SqlServer | Self::Redis | Self::Elasticsearch => None,
        }
    }

    pub fn query_waits_for_database(self, database: &str) -> bool {
        database.is_empty() && matches!(self, Self::Postgres | Self::Mongodb | Self::Redis)
    }

    pub fn database_switch_mode(self) -> Option<DatabaseSwitchMode> {
        match self {
            Self::Mysql => Some(DatabaseSwitchMode::InSession),
            Self::Postgres | Self::Dameng | Self::SqlServer | Self::Redis => {
                Some(DatabaseSwitchMode::Reconnect { confirm: true })
            }
            Self::Mongodb => Some(DatabaseSwitchMode::Reconnect { confirm: false }),
            Self::Oracle | Self::Sqlite | Self::Elasticsearch => None,
        }
    }

    /// Dameng uses the database slot itself for the schema.
    pub fn has_schema_catalog(self) -> bool {
        matches!(self, Self::Postgres | Self::SqlServer | Self::Oracle)
    }

    pub fn requires_query_schema(self) -> bool {
        matches!(self, Self::SqlServer | Self::Oracle)
    }

    pub fn supports_session_schema(self) -> bool {
        matches!(self, Self::Postgres | Self::Oracle)
    }

    pub fn supports_sql_table_changes(self) -> bool {
        matches!(
            self,
            Self::Mysql | Self::Postgres | Self::Dameng | Self::Oracle | Self::Sqlite
        )
    }

    pub fn has_table_designer(self) -> bool {
        self.supports_sql_table_changes()
    }

    pub fn has_cell_filters(self) -> bool {
        matches!(
            self,
            Self::Mysql | Self::Postgres | Self::Dameng | Self::Oracle | Self::Sqlite
        )
    }

    pub fn has_table_filters(self) -> bool {
        self.has_cell_filters() || matches!(self, Self::Mongodb | Self::Redis | Self::Elasticsearch)
    }

    pub fn supports_truncate_table(self) -> bool {
        self.supports_sql_table_changes() && self != Self::Sqlite
    }

    pub fn sql_transfer(self) -> Option<SqlTransferKind> {
        match self {
            Self::Mysql => Some(SqlTransferKind::Mysql),
            Self::Postgres | Self::Oracle | Self::Dameng => Some(SqlTransferKind::Pg),
            Self::Sqlite => Some(SqlTransferKind::Sqlite),
            Self::SqlServer | Self::Mongodb | Self::Redis | Self::Elasticsearch => None,
        }
    }

    pub fn supports_full_transfer(self) -> bool {
        self.sql_transfer().is_some() || self == Self::Mongodb
    }
}
