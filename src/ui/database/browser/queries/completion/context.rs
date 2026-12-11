use devkit::database::DriverKind;
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

const BACKTICK: &str = r"\x60(?:\x60\x60|[^\x60])*(?:\x60|\z)";
const STANDARD_QUOTES: &str = r#"'(?:''|[^'])*(?:'|\z) | "(?:""|[^"])*(?:"|\z)"#;
const ESCAPED_STRING: &str = r"'(?:''|\\[\s\S]|[^'\\])*(?:'|\\?\z)";

fn tokens_for(kind: DriverKind) -> &'static Regex {
    static MYSQL: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r#"\#[^\n]* | {BACKTICK} | {ESCAPED_STRING} | "(?:""|\\[\s\S]|[^"\\])*(?:"|\\?\z)"#
        ))
    });
    static POSTGRES: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"(?i:e){ESCAPED_STRING} | \$ (?:[a-zA-Z_][a-zA-Z_0-9]*)? \$ | {STANDARD_QUOTES}"
        ))
    });
    static SQLITE: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            r"{STANDARD_QUOTES} | {BACKTICK} | \[[^\]]*(?:\]|\z)"
        ))
    });
    static TSQL: LazyLock<Regex> =
        LazyLock::new(|| pattern(&format!(r"{STANDARD_QUOTES} | \[(?:\]\]|[^\]])*(?:\]|\z)")));
    static DM: LazyLock<Regex> = LazyLock::new(|| pattern(STANDARD_QUOTES));
    match kind {
        DriverKind::Dameng | DriverKind::Oracle => &DM,
        DriverKind::SqlServer => &TSQL,
        DriverKind::Mysql => &MYSQL,
        DriverKind::Postgres => &POSTGRES,
        _ => &SQLITE,
    }
}

// The shortcut is for ordinary read queries. Anything ambiguous can be reviewed
// in the confirmation dialog before the SQL is sent to the current connection.
pub(in crate::ui::database::browser::queries) fn is_simple_read_query(
    sql: &str,
    kind: DriverKind,
) -> bool {
    if sql.contains("--") || sql.contains("/*") || sql.contains(['#', '$', '@', '\\', '\0']) {
        return false;
    }
    let mut tokens = tokens_for(kind).find_iter(sql).map(|token| token.as_str());
    if !tokens.next().is_some_and(|head| {
        head.eq_ignore_ascii_case("select") || head.eq_ignore_ascii_case("with")
    }) {
        return false;
    }
    const REVIEW: &[&str] = &[
        "INTO", "UPDATE", "DELETE", "INSERT", "MERGE", "REPLACE", "LOCK", "FOR",
    ];
    while let Some(token) = tokens.next() {
        if token == ";" {
            return tokens.next().is_none();
        }
        if REVIEW.iter().any(|word| token.eq_ignore_ascii_case(word)) {
            return false;
        }
    }
    true
}

fn pattern(dialect: &str) -> Regex {
    Regex::new(&format!(
        r"(?x) --[^\n]* | /\*[\s\S]*?(?:\*/|\z) | {dialect} |
        [\p{{L}}\p{{M}}\p{{N}}_][\p{{L}}\p{{M}}\p{{N}}_$]* | [^\s]"
    ))
    .expect("SQL token pattern")
}

pub(super) struct SqlContext {
    pub edit: Range<usize>,
    pub prefix: String,
    pub quoted: bool,
    pub qualifiers: Vec<String>,
    pub alias: Option<Vec<String>>,
    pub relation: bool,
}

impl SqlContext {
    pub fn at(sql: &str, cursor: usize, kind: DriverKind) -> Option<Self> {
        let mut tokens = Vec::new();
        let mut next = 0;
        let mut edit = cursor..cursor;
        let mut prefix = String::new();
        let mut quoted = false;
        let mut before = 0;
        let pattern = tokens_for(kind);
        while let Some(token) = pattern.find_at(sql, next) {
            next = token.end();
            let value = token.as_str();
            let pg_string =
                kind == DriverKind::Postgres && value.starts_with('$') && value.len() > 1;
            if pg_string {
                next = sql[next..]
                    .find(value)
                    .map_or(sql.len(), |end| next + end + value.len());
            }
            let comment = value.starts_with("--")
                || value.starts_with("/*")
                || (kind == DriverKind::Mysql && value.starts_with('#'));
            let literal = pg_string
                || value.starts_with('\'')
                || (kind == DriverKind::Mysql && value.starts_with('"'))
                || (kind == DriverKind::Postgres
                    && (value.starts_with("E'") || value.starts_with("e'")));
            if (comment || literal) && token.start() < cursor && cursor <= next {
                return None;
            }
            if comment {
                continue;
            }
            if value == ";" {
                if token.start() >= cursor {
                    break;
                }
                tokens.clear();
                before = 0;
            } else if let Some(quote) = identifier_quote(value, kind)
                && token.start() < cursor
                && cursor <= token.end()
            {
                edit = token.range();
                prefix = unquote(&sql[token.start()..cursor], quote);
                quoted = true;
            } else if !literal
                && value.chars().all(word_char)
                && token.start() <= cursor
                && cursor <= token.end()
            {
                edit = token.range();
                prefix = sql[token.start()..cursor].into();
            } else {
                tokens.push(if literal { "" } else { value });
                if next <= cursor {
                    before = tokens.len();
                }
            }
        }
        if !quoted && prefix.chars().next().is_some_and(char::is_numeric) {
            return None;
        }

        let mut start = before;
        let mut qualifiers = Vec::new();
        while let [.., name, "."] = &tokens[..start] {
            qualifiers.push(identifier(name, kind)?);
            start -= 2;
        }
        qualifiers.reverse();
        let relation = start > 0 && is_relation_keyword(tokens[start - 1]);
        let alias = qualifiers
            .first()
            .filter(|_| qualifiers.len() == 1 && !relation)
            .and_then(|name| find_relation(&tokens, name, kind));
        Some(Self {
            edit,
            prefix,
            quoted,
            qualifiers,
            alias,
            relation,
        })
    }
}

pub(super) fn word_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '$')
}

pub(super) fn bare_identifier(name: &str) -> bool {
    name.starts_with(|ch: char| ch.is_alphabetic() || ch == '_') && name.chars().all(word_char)
}

fn identifier_quote(token: &str, kind: DriverKind) -> Option<char> {
    match token.chars().next()? {
        '"' if kind != DriverKind::Mysql => Some('"'),
        '\x60' if matches!(kind, DriverKind::Mysql | DriverKind::Sqlite) => Some('\x60'),
        '[' if matches!(kind, DriverKind::Sqlite | DriverKind::SqlServer) => Some(']'),
        _ => None,
    }
}

fn unquote(token: &str, quote: char) -> String {
    let inner = &token[1..];
    inner
        .strip_suffix(quote)
        .unwrap_or(inner)
        .replace(&quote.to_string().repeat(2), &quote.to_string())
}

pub(super) fn identifier(token: &str, kind: DriverKind) -> Option<String> {
    if let Some(quote) = identifier_quote(token, kind) {
        return Some(unquote(token, quote));
    }
    bare_identifier(token).then(|| {
        if kind == DriverKind::Postgres {
            token.to_ascii_lowercase()
        } else if matches!(kind, DriverKind::Dameng | DriverKind::Oracle) {
            token.to_ascii_uppercase()
        } else {
            token.into()
        }
    })
}

fn is_relation_keyword(word: &str) -> bool {
    ["FROM", "JOIN", "UPDATE", "INTO", "TABLE", "VIEW"]
        .iter()
        .any(|keyword| word.eq_ignore_ascii_case(keyword))
}

fn find_relation(tokens: &[&str], name: &str, kind: DriverKind) -> Option<Vec<String>> {
    for (index, word) in tokens.iter().enumerate() {
        if !is_relation_keyword(word) {
            continue;
        }
        let mut rest = &tokens[index + 1..];
        let Some(table) = rest.first().and_then(|token| identifier(token, kind)) else {
            continue;
        };
        let mut path = vec![table];
        rest = &rest[1..];
        while let [".", part, tail @ ..] = rest {
            let Some(part) = identifier(part, kind) else {
                break;
            };
            path.push(part);
            rest = tail;
        }
        if rest
            .first()
            .is_some_and(|word| word.eq_ignore_ascii_case("AS"))
        {
            rest = &rest[1..];
        }
        let alias = rest
            .first()
            .filter(|word| {
                !super::KEYWORDS
                    .split_ascii_whitespace()
                    .any(|keyword| keyword.eq_ignore_ascii_case(word))
            })
            .and_then(|word| identifier(word, kind));
        let matches = |value: &String| {
            if kind == DriverKind::Postgres {
                value == name
            } else {
                value.eq_ignore_ascii_case(name)
            }
        };
        if alias.is_some_and(|alias| matches(&alias)) || path.last().is_some_and(matches) {
            return Some(path);
        }
    }
    None
}

pub(super) fn pg_function_name(signature: &str) -> Option<String> {
    let mut tokens = tokens_for(DriverKind::Postgres)
        .find_iter(signature)
        .map(|token| token.as_str());
    tokens.next()?;
    (tokens.next()? == ".").then_some(())?;
    identifier(tokens.next()?, DriverKind::Postgres)
}
