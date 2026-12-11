use anyhow::{Result, ensure};

// OCI accepts one statement per call. A slash on its own line terminates PL/SQL
// units, whose internal semicolons (including END;) must reach the server.
pub(super) fn statements(sql: &str) -> Result<Vec<&str>> {
    let bytes = sql.as_bytes();
    let (mut start, mut i) = (0, 0);
    let mut list = Vec::new();
    let mut head = Vec::new();
    let mut has_code = false;
    let mut block = false;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"--") {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            let end = sql[i + 2..]
                .find("*/")
                .ok_or_else(|| anyhow::anyhow!("SQL 注释不完整"))?;
            i += end + 4;
            continue;
        }
        if bytes[i] == b'/' {
            let from = sql[..i].rfind('\n').map_or(0, |p| p + 1);
            let end = sql[i..].find('\n').map_or(bytes.len(), |p| p + i);
            if sql[from..end].trim() == "/" {
                if has_code {
                    list.push(sql[start..i].trim());
                }
                start = end;
                i = end;
                head.clear();
                has_code = false;
                block = false;
                continue;
            }
        }
        if bytes[i] == b';' && !block {
            if has_code {
                list.push(sql[start..i].trim());
            }
            i += 1;
            start = i;
            head.clear();
            has_code = false;
            continue;
        }
        if !has_code && (bytes[i] == b'S' || bytes[i] == b's') {
            let end = sql[i..].find('\n').map_or(bytes.len(), |p| p + i);
            if sql[i..end].trim().eq_ignore_ascii_case("SET DEFINE OFF") {
                start = end;
                i = end;
                continue;
            }
        }
        has_code = true;
        if (bytes[i] == b'q' || bytes[i] == b'Q')
            && bytes.get(i + 1) == Some(&b'\'')
            && i + 2 < bytes.len()
        {
            let open = sql[i + 2..].chars().next().unwrap();
            let close = match open {
                '[' => ']',
                '(' => ')',
                '{' => '}',
                '<' => '>',
                x => x,
            };
            let from = i + 2 + open.len_utf8();
            let closing = format!("{close}'");
            let end = sql[from..]
                .find(&closing)
                .ok_or_else(|| anyhow::anyhow!("Oracle 字符串引号不完整"))?;
            i = from + end + closing.len();
            continue;
        }
        if matches!(bytes[i], b'\'' | b'"') {
            let quote = bytes[i];
            i += 1;
            loop {
                ensure!(i < bytes.len(), "SQL 引号不完整");
                let c = bytes[i];
                i += 1;
                if c == quote {
                    if bytes.get(i) != Some(&quote) {
                        break;
                    }
                    i += 1;
                }
            }
            continue;
        }
        if bytes[i].is_ascii_alphabetic() {
            let word = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'$' | b'#'))
            {
                i += 1;
            }
            if head.len() < 7 && !block {
                let token = sql[word..i].to_ascii_uppercase();
                block = match head.first().map(String::as_str) {
                    None => matches!(token.as_str(), "DECLARE" | "BEGIN"),
                    Some("CREATE")
                        if head[1..].iter().all(|w| {
                            matches!(
                                w.as_str(),
                                "OR" | "REPLACE" | "EDITIONABLE" | "NONEDITIONABLE"
                            )
                        }) =>
                    {
                        matches!(
                            token.as_str(),
                            "FUNCTION" | "PROCEDURE" | "PACKAGE" | "TRIGGER" | "TYPE"
                        )
                    }
                    _ => false,
                };
                head.push(token);
            }
            continue;
        }
        i += 1;
    }
    if has_code {
        list.push(sql[start..].trim());
    }
    ensure!(!list.is_empty(), "请输入 SQL 语句");
    Ok(list)
}

// 11g retains the original ON clause in trigger source even after a metadata
// remap. Limit replacements to the object declaration and its base table.
pub(super) fn copy_dependent(
    sql: &str,
    kind: &str,
    owner: &str,
    object: &str,
    new_object: &str,
    table: &str,
    new_table: &str,
) -> Result<String> {
    use anyhow::Context;
    use regex::{Match, Regex};
    use std::sync::LazyLock;
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?s)/\*.*?\*/|--[^\r\n]*|"(?:[^"]|"")*"|'(?:[^']|'')*'|[\p{L}\p{N}_$#]+|[^\s]"#,
        )
        .unwrap()
    });
    let mut tokens = HEADER
        .find_iter(sql)
        .filter(|m| !m.as_str().starts_with("--") && !m.as_str().starts_with("/*"))
        .peekable();
    let first = tokens.next().context("DDL 为空")?;
    let creating = first.as_str().eq_ignore_ascii_case("CREATE");
    ensure!(
        creating || first.as_str().eq_ignore_ascii_case("ALTER"),
        "无法识别依赖对象的 DDL"
    );
    let mut edits = Vec::new();
    if creating
        && tokens
            .next_if(|m| m.as_str().eq_ignore_ascii_case("OR"))
            .is_some()
    {
        let replace = tokens.next().context("缺少 REPLACE")?;
        ensure!(
            replace.as_str().eq_ignore_ascii_case("REPLACE"),
            "不支持的 CREATE 语句"
        );
        edits.push((first.end()..replace.end(), String::new()));
    }
    tokens
        .find(|m| m.as_str().eq_ignore_ascii_case(kind))
        .context("缺少对象类型")?;
    let identifier = |m: Match<'_>| {
        if let Some(quoted) = m
            .as_str()
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
        {
            quoted.replace("\"\"", "\"")
        } else {
            m.as_str().to_uppercase()
        }
    };
    for (i, (expected, dest)) in [(object, new_object), (table, new_table)]
        .into_iter()
        .enumerate()
    {
        if i == 1 {
            if !creating {
                break;
            }
            tokens
                .find(|m| m.as_str().eq_ignore_ascii_case("ON"))
                .context("缺少 ON 目标表")?;
        }
        let start = tokens.next().context("缺少对象名称")?;
        let end = if tokens.next_if(|m| m.as_str() == ".").is_some() {
            ensure!(identifier(start) == owner, "定义中的模式与源模式不符");
            tokens.next().context("缺少限定名称")?
        } else {
            start
        };
        ensure!(identifier(end) == expected, "定义中的名称与源对象不符");
        edits.push((
            start.start()..end.end(),
            format!(
                "{}.{}",
                super::table::quote(owner),
                super::table::quote(dest)
            ),
        ));
    }
    let mut out = sql.to_owned();
    for (range, value) in edits.into_iter().rev() {
        out.replace_range(range, &value);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retargets_only_the_trigger_header() {
        let ddl = r#"CREATE OR REPLACE TRIGGER "u"."t" BEFORE UPDATE OF "ON" /* ON fake */ ON "u"."a" FOR EACH ROW BEGIN log('ON "u"."a"'); END;"#;
        let sql = copy_dependent(ddl, "TRIGGER", "u", "t", "t2", "a", "b").unwrap();
        assert!(sql.starts_with(r#"CREATE TRIGGER "u"."t2""#));
        assert!(sql.contains(r#"ON "u"."b" FOR EACH ROW BEGIN log('ON "u"."a"')"#));
        assert!(copy_dependent(ddl, "TRIGGER", "u", "t", "t2", "other", "b").is_err());
    }
    #[test]
    fn keeps_oracle_blocks_quotes_and_never_replays_a_slash() {
        let unit = "CREATE OR REPLACE EDITIONABLE FUNCTION f RETURN NUMBER AS BEGIN RETURN 1; END;";
        let script =
            format!("SET DEFINE OFF\n{unit}\r\n/\r\nSELECT q'[x;'y]' FROM DUAL;\n/\n-- end");
        assert_eq!(
            statements(&script).unwrap(),
            [unit, "SELECT q'[x;'y]' FROM DUAL"]
        );
        assert_eq!(
            statements("BEGIN NULL; END;").unwrap(),
            ["BEGIN NULL; END;"]
        );
        assert!(statements("SELECT 'missing;").is_err());
    }
}
