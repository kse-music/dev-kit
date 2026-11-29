use super::{dump::insert_columns, quote};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, Transaction};

pub(super) fn copy_table(
    tx: &Transaction<'_>,
    source: &str,
    target: &str,
    data: bool,
) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE)",
        [target],
        |r| r.get(0),
    )?;
    ensure!(!exists, "目标名称已存在");
    let ddl: String = tx.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE type='table' AND name=?1",
        [source],
        |r| r.get(0),
    )?;
    let scratch = Connection::open_in_memory()?;
    scratch.execute(&ddl, [])?;
    // SQLite rewrites quoted names and self-referencing keys using its own schema parser.
    scratch.execute(
        &format!("ALTER TABLE {} RENAME TO {}", quote(source), quote(target)),
        [],
    )?;
    let ddl: String = scratch.query_row(
        "SELECT sql FROM sqlite_schema WHERE type='table' AND name=?1",
        [target],
        |r| r.get(0),
    )?;
    tx.execute(&ddl, [])?;
    let to = quote(target);
    if data {
        let without_rowid: bool = tx.query_row(
            "SELECT wr FROM pragma_table_list WHERE schema='main' AND name=?1",
            [source],
            |r| r.get(0),
        )?;
        let names = insert_columns(tx, source, without_rowid)?.join(", ");
        tx.execute(
            &format!(
                "INSERT INTO {to} ({names}) SELECT {names} FROM {}",
                quote(source)
            ),
            [],
        )?;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='sqlite_sequence')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute("DELETE FROM sqlite_sequence WHERE name=?1", [target])?;
            tx.execute("INSERT INTO sqlite_sequence(name,seq) SELECT ?1,seq FROM sqlite_sequence WHERE name=?2",[target,source])?;
        }
    }
    let mut list=tx.prepare("SELECT s.name,s.sql,i.\"unique\" FROM main.sqlite_schema s JOIN pragma_index_list(?1) i ON i.name=s.name WHERE s.tbl_name=?1 AND s.type='index' AND s.sql IS NOT NULL")?;
    let indexes = list
        .query_map([source], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (name, sql, unique) in indexes {
        let suffix = index_columns(&sql).context("无法读取索引定义")?;
        let name = quote(&format!("{target}_{name}"));
        tx.execute(
            &format!(
                "CREATE {}INDEX {name} ON {to} {suffix}",
                if unique { "UNIQUE " } else { "" }
            ),
            [],
        )?;
    }
    Ok(())
}

// Retain the complete expression list, collation, sort order and optional WHERE clause.
fn index_columns(sql: &str) -> Option<&str> {
    let mut chars = sql.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '(' => return Some(&sql[i..]),
            '"' | '\'' | '`' | '[' => {
                let end = if c == '[' { ']' } else { c };
                while let Some((_, next)) = chars.next() {
                    if next == end {
                        if c != '[' && chars.next_if(|(_, x)| *x == end).is_some() {
                            continue;
                        }
                        break;
                    }
                }
            }
            '-' if chars.next_if(|(_, x)| *x == '-').is_some() => {
                chars.by_ref().find(|(_, x)| *x == '\n');
            }
            '/' if chars.next_if(|(_, x)| *x == '*').is_some() => {
                while let Some((_, next)) = chars.next() {
                    if next == '*' && chars.next_if(|(_, x)| *x == '/').is_some() {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    None
}
