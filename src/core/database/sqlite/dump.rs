use super::{Sqlite, quote};
use crate::database::catalog::transfer::export_file;
use anyhow::{Context, Result, ensure};
use rusqlite::{Transaction, types::ValueRef};
use std::{io::Write, path::Path};

impl Sqlite {
    pub(super) fn dump(&mut self, table: Option<&str>, path: &Path, data: bool) -> Result<()> {
        if path.exists() {
            let dest = path.canonicalize()?;
            let source = self.db.path().context("未找到源数据库文件")?;
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let active = format!("{source}{suffix}");
                if Path::new(&active).exists() {
                    ensure!(
                        Path::new(&active).canonicalize()? != dest,
                        "请选择独立的 SQL 输出文件"
                    );
                }
            }
        }
        let tx = self.db.transaction()?;
        let tables = tx.prepare(
            "SELECT name,type,wr FROM pragma_table_list WHERE schema='main' AND name NOT GLOB 'sqlite_*'
             AND type IN ('table','virtual','shadow') AND (?1 IS NULL OR name=?1) ORDER BY name"
        )?.query_map([table], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?)))?
          .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(table.is_none() || !tables.is_empty(), "目标表不存在");
        let mut file = export_file(path)?;
        {
            let mut out = std::io::BufWriter::new(file.as_file_mut());
            writeln!(out, "PRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;")?;
            for (name, kind, without_rowid) in tables {
                ensure!(
                    kind == "table",
                    "{name} 是虚拟表或其底层表，需要使用对应扩展的导出工具"
                );
                let ddl: String = tx.query_row(
                    "SELECT sql FROM main.sqlite_schema WHERE type='table' AND name=?1",
                    [&name],
                    |r| r.get(0),
                )?;
                writeln!(out, "{ddl};")?;
                if data {
                    write_rows(&tx, &name, without_rowid, |cols, values| {
                        writeln!(
                            out,
                            "INSERT INTO {} ({cols}) VALUES ({values});",
                            quote(&name)
                        )?;
                        Ok(())
                    })?;
                }
            }
            if data
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='sqlite_sequence')",
                    [],
                    |r| r.get::<_, bool>(0),
                )?
            {
                let mut sequences = tx.prepare(
                    "SELECT quote(name),seq FROM main.sqlite_sequence WHERE ?1 IS NULL OR name=?1",
                )?;
                let mut rows = sequences.query([table])?;
                while let Some(row) = rows.next()? {
                    let name: String = row.get(0)?;
                    let value: i64 = row.get(1)?;
                    writeln!(
                        out,
                        "DELETE FROM sqlite_sequence WHERE name={name};\nINSERT INTO sqlite_sequence VALUES({name},{value});"
                    )?;
                }
            }
            let mut objects=tx.prepare("SELECT sql FROM main.sqlite_schema WHERE type IN ('view','index','trigger') AND sql IS NOT NULL AND (?1 IS NULL OR tbl_name=?1) ORDER BY CASE type WHEN 'view' THEN 0 WHEN 'index' THEN 1 ELSE 2 END,rowid")?;
            let mut rows = objects.query([table])?;
            while let Some(row) = rows.next()? {
                writeln!(out, "{};", row.get::<_, String>(0)?)?;
            }
            writeln!(out, "COMMIT;\nPRAGMA foreign_keys=ON;")?;
            out.flush()?;
        }
        tx.commit()?;
        file.persist(path).context("无法保存 SQL 转储")?;
        Ok(())
    }
}

pub(super) fn insert_columns(
    tx: &Transaction<'_>,
    table: &str,
    without_rowid: bool,
) -> Result<Vec<String>> {
    let metadata = tx
        .prepare("SELECT name,hidden FROM pragma_table_xinfo(?1) ORDER BY cid")?
        .query_map([table], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut columns: Vec<_> = metadata
        .iter()
        .filter(|(_, hidden)| *hidden == 0)
        .map(|(name, _)| quote(name))
        .collect();
    if !without_rowid
        && let Some(alias) = ["rowid", "_rowid_", "oid"].into_iter().find(|a| {
            !metadata
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(a))
        })
    {
        columns.insert(0, quote(alias));
    }
    Ok(columns)
}

fn write_rows(
    tx: &Transaction<'_>,
    table: &str,
    without_rowid: bool,
    mut emit: impl FnMut(&str, &str) -> Result<()>,
) -> Result<()> {
    let columns = insert_columns(tx, table, without_rowid)?;
    let name = quote(table);
    let names = columns.join(", ");
    let mut read = tx.prepare(&format!("SELECT {names} FROM {name}"))?;
    let mut rows = read.query([])?;
    while let Some(row) = rows.next()? {
        let mut literals = Vec::with_capacity(columns.len());
        for i in 0..columns.len() {
            literals.push(match row.get_ref(i)? {
                ValueRef::Null => "NULL".into(),
                ValueRef::Integer(n) => n.to_string(),
                ValueRef::Real(n) if n == f64::INFINITY => "9e999".into(),
                ValueRef::Real(n) if n == f64::NEG_INFINITY => "-9e999".into(),
                ValueRef::Real(n) => format!("{n:e}"),
                ValueRef::Blob(bytes) => format!("X'{}'", hex::encode(bytes)),
                ValueRef::Text(bytes) => std::str::from_utf8(bytes)
                    .context("文本列包含无效的 UTF-8")?
                    .split('\0')
                    .map(|s| format!("'{}'", s.replace('\'', "''")))
                    .collect::<Vec<_>>()
                    .join("||char(0)||"),
            });
        }
        emit(&names, &literals.join(", "))?;
    }
    Ok(())
}

impl Sqlite {
    pub(super) fn transfer_table(
        &mut self,
        sql: &mut crate::database::data_transfer::TableSql<'_>,
    ) -> Result<()> {
        let source = &sql.source.name;
        let target = &sql.target.name;
        let tx = self.db.transaction()?;
        let without_rowid = tx
            .query_row(
                "SELECT wr FROM pragma_table_list WHERE schema='main' AND type='table' AND name=?1",
                [source],
                |r| r.get(0),
            )
            .context("仅支持普通表")?;
        // Let SQLite parse DDL, including quoted identifiers, generated columns and trigger bodies.
        let scratch = rusqlite::Connection::open_in_memory()?;
        let mut objects=tx.prepare("SELECT type,sql FROM main.sqlite_schema WHERE tbl_name=?1 AND sql IS NOT NULL AND type IN ('table','index','trigger') ORDER BY type='table' DESC,rowid")?;
        let mut rows = objects.query([source])?;
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?;
            if (kind == "index" && !sql.options.indexes)
                || (kind == "trigger" && !sql.options.triggers)
            {
                continue;
            }
            scratch.execute(&row.get::<_, String>(1)?, [])?;
        }
        let mut renamed = vec![];
        for (i, m) in sql
            .mappings
            .iter()
            .enumerate()
            .filter(|(_, m)| m.source != m.target)
        {
            if m.source != *source {
                scratch.execute(&format!("CREATE TABLE {}(id)", quote(&m.source)), [])?;
            }
            let tmp = quote(&format!("devkit_rename_{i}"));
            scratch.execute(
                &format!("ALTER TABLE {} RENAME TO {tmp}", quote(&m.source)),
                [],
            )?;
            renamed.push((tmp, quote(&m.target)));
        }
        for (tmp, to) in renamed {
            scratch.execute(&format!("ALTER TABLE {tmp} RENAME TO {to}"), [])?;
        }
        let ddl: String = scratch.query_row(
            "SELECT sql FROM sqlite_schema WHERE type='table' AND name=?1",
            [target],
            |r| r.get(0),
        )?;
        sql.statement(&ddl)?;
        let table = quote(target);
        write_rows(&tx, source, without_rowid, |cols, values| {
            sql.row(&format!("INSERT INTO {table} ({cols}) VALUES "), values)
        })?;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='sqlite_sequence')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            use rusqlite::OptionalExtension;
            if let Some(seq) = tx
                .query_row(
                    "SELECT seq FROM main.sqlite_sequence WHERE name=?1",
                    [source],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
            {
                let name = target.replace('\'', "''");
                sql.statement(&format!("DELETE FROM sqlite_sequence WHERE name='{name}'"))?;
                sql.statement(&format!(
                    "INSERT INTO sqlite_sequence(name,seq) VALUES('{name}',{seq})"
                ))?;
            }
        }
        let mut extras=scratch.prepare("SELECT sql FROM sqlite_schema WHERE tbl_name=?1 AND sql IS NOT NULL AND type IN ('index','trigger') ORDER BY rowid")?;
        for ddl in extras.query_map([target], |r| r.get::<_, String>(0))? {
            sql.statement(&ddl?)?
        }
        Ok(())
    }
}
