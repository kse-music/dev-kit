use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexKeyOptions {
    pub descending: bool,
    pub prefix: Option<u32>,
}

/// A single key part from SHOW CREATE TABLE or pg_get_indexdef.
pub struct IndexKey {
    original: String,
    operand: String,
    suffix: String,
    original_options: IndexKeyOptions,
    explicit_order: bool,
    pub options: IndexKeyOptions,
}

impl IndexKey {
    pub fn parse(term: &str, driver: DriverKind) -> Result<Self> {
        let words = split_sql_parts(term, false, Some(driver))?;
        ensure!(!words.is_empty(), "缺少索引字段");
        let mut end = words.len();
        // PostgreSQL places NULLS FIRST/LAST and exclusion operators after the order.
        if driver == DriverKind::Postgres {
            if let Some(i) = words
                .iter()
                .skip(1)
                .position(|w| w.eq_ignore_ascii_case("WITH"))
            {
                end = i + 1;
            }
            if end >= 3
                && words[end - 2].eq_ignore_ascii_case("NULLS")
                && ["FIRST", "LAST"]
                    .iter()
                    .any(|w| words[end - 1].eq_ignore_ascii_case(w))
            {
                end -= 2;
            }
        }
        let suffix = words[end..].join(" ");
        let order = words[end - 1];
        let explicit_order =
            end > 1 && (order.eq_ignore_ascii_case("ASC") || order.eq_ignore_ascii_case("DESC"));
        let descending = explicit_order && order.eq_ignore_ascii_case("DESC");
        if explicit_order {
            end -= 1;
        }
        let mut operand = words[..end].join(" ");
        let mut prefix = None;
        if driver == DriverKind::Mysql
            && let Some((column, length)) =
                operand.strip_suffix(')').and_then(|s| s.rsplit_once('('))
            && column_identifier(column.trim_end(), driver).is_some()
            && let Ok(length) = length.trim().parse::<u32>()
        {
            prefix = Some(length);
            operand.truncate(column.trim_end().len());
        }
        let options = IndexKeyOptions { descending, prefix };
        Ok(Self {
            original: term.into(),
            operand,
            suffix,
            explicit_order,
            original_options: options,
            options,
        })
    }

    pub fn column(&self, driver: DriverKind) -> Option<String> {
        column_identifier(&self.operand, driver)
    }
    pub fn operand(&self) -> &str {
        &self.operand
    }

    pub fn sql(&self) -> String {
        if self.options == self.original_options {
            return self.original.clone();
        }
        let mut sql = self.operand.clone();
        if let Some(length) = self.options.prefix {
            sql.push_str(&format!("({length})"));
        }
        if self.options.descending {
            sql.push_str(" DESC");
        } else if self.explicit_order {
            sql.push_str(" ASC");
        }
        if !self.suffix.is_empty() {
            sql.push(' ');
            sql.push_str(&self.suffix);
        }
        sql
    }
}

#[cfg(test)]
mod tests {
    use super::{DriverKind, IndexKey};

    #[test]
    fn edits_preserve_quoted_identifiers_expressions_and_null_order() {
        let term = "`part(``x)`(12)   DESC";
        let mut key = IndexKey::parse(term, DriverKind::Mysql).unwrap();
        assert_eq!(key.column(DriverKind::Mysql).as_deref(), Some("part(`x)"));
        assert_eq!(key.options.prefix, Some(12));
        assert!(key.options.descending);
        key.options.prefix = None;
        key.options.descending = false;
        assert_eq!(key.sql(), "`part(``x)` ASC");
        key.options.prefix = Some(12);
        key.options.descending = true;
        assert_eq!(key.sql(), term);

        let term = r#"(coalesce("DESC", 'a,b')) DESC NULLS LAST"#;
        let mut key = IndexKey::parse(term, DriverKind::Postgres).unwrap();
        assert!(key.column(DriverKind::Postgres).is_none());
        key.options.descending = false;
        assert_eq!(key.sql(), r#"(coalesce("DESC", 'a,b')) ASC NULLS LAST"#);
    }
}
