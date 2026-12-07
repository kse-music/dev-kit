use anyhow::{Context, Result, bail, ensure};
use mongodb::bson::{Bson, Document, doc};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub struct Method {
    pub name: &'static str,
    pub signature: &'static str,
    pub arguments: &'static str,
}

pub const DATABASE_METHODS: &[Method] = &[
    Method {
        name: "getCollection",
        signature: "(name)",
        arguments: r#"("")"#,
    },
    Method {
        name: "runCommand",
        signature: "(command)",
        arguments: "({ping: 1})",
    },
];

pub const COLLECTION_METHODS: &[Method] = &[
    Method {
        name: "aggregate",
        signature: "(pipeline)",
        arguments: "([])",
    },
    Method {
        name: "count",
        signature: "(filter)",
        arguments: "({})",
    },
    Method {
        name: "distinct",
        signature: "(field, filter)",
        arguments: r#"("_id", {})"#,
    },
    Method {
        name: "find",
        signature: "(filter, projection)",
        arguments: "({})",
    },
    Method {
        name: "findOne",
        signature: "(filter, projection)",
        arguments: "({})",
    },
];

pub const CURSOR_METHODS: &[Method] = &[
    Method {
        name: "limit",
        signature: "(count)",
        arguments: "(20)",
    },
    Method {
        name: "skip",
        signature: "(count)",
        arguments: "(0)",
    },
    Method {
        name: "sort",
        signature: "(order)",
        arguments: "({_id: 1})",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Word,
    Number,
    String,
    OpenString,
    LineComment,
    BlockComment,
    Symbol,
}

#[derive(Clone, Copy, Debug)]
pub struct Token<'a> {
    pub kind: TokenKind,
    pub text: &'a str,
    pub start: usize,
}

impl Token<'_> {
    pub fn is_comment(self) -> bool {
        matches!(self.kind, TokenKind::LineComment | TokenKind::BlockComment)
    }

    pub fn end(self) -> usize {
        self.start + self.text.len()
    }
}

pub fn tokens(source: &str) -> impl Iterator<Item = Token<'_>> {
    static LEX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?xs)
            (//[^\r\n]*) | (/\*.*?(?:\*/|\z))
            | ("(?:[^"\\\r\n]|\\[^\r\n])*" | '(?:[^'\\\r\n]|\\[^\r\n])*')
            | ("(?:[^"\\\r\n]|\\[^\r\n])*\\? | '(?:[^'\\\r\n]|\\[^\r\n])*\\?)
            | ([\p{L}_$][\p{L}\p{M}\p{N}_$]*)
            | (-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)
            | [^\s]"#,
        )
        .expect("valid MongoDB lexer")
    });
    LEX.captures_iter(source).map(|captures| {
        let token = captures.get(0).unwrap();
        let kind = [
            TokenKind::LineComment,
            TokenKind::BlockComment,
            TokenKind::String,
            TokenKind::OpenString,
            TokenKind::Word,
            TokenKind::Number,
        ]
        .into_iter()
        .enumerate()
        .find_map(|(index, kind)| captures.get(index + 1).map(|_| kind))
        .unwrap_or(TokenKind::Symbol);
        Token {
            kind,
            text: token.as_str(),
            start: token.start(),
        }
    })
}

pub fn is_identifier(name: &str) -> bool {
    matches!(tokens(name).next(), Some(token)
        if token.kind == TokenKind::Word && token.text == name)
}

pub(super) fn parse_command(source: &str) -> Result<Document> {
    if !source.trim_start().starts_with('{') {
        let tokens: Vec<_> = tokens(source).collect();
        if tokens
            .iter()
            .find(|token| !token.is_comment())
            .is_some_and(|token| token.text == "db")
        {
            ensure!(
                tokens
                    .iter()
                    .all(|token| token.kind != TokenKind::BlockComment
                        || token.text[2..].ends_with("*/")),
                "MongoDB 脚本的块注释未结束"
            );
            let code: Vec<_> = tokens
                .into_iter()
                .filter(|token| !token.is_comment())
                .collect();
            return parse_call(&code);
        }
    }
    let value: Value =
        serde_json::from_str(source).context("请输入 MongoDB 查询或 JSON 命令对象")?;
    command_document(value)
}

pub fn is_simple_read_query(source: &str) -> bool {
    let Ok(command) = parse_command(source) else {
        return false;
    };
    match command.keys().next().map(String::as_str) {
        Some("find" | "count" | "distinct") => !command.iter().any(risky_query_field),
        Some("aggregate") => {
            command.get_array("pipeline").is_ok() && !command.iter().any(risky_query_field)
        }
        _ => false,
    }
}

fn risky_query_field((key, value): (&String, &Bson)) -> bool {
    matches!(
        key.as_str(),
        "$out" | "$merge" | "$where" | "$function" | "$accumulator"
    ) || contains_risky_query_fields(value)
}

fn contains_risky_query_fields(value: &Bson) -> bool {
    match value {
        Bson::Document(document) => document.iter().any(risky_query_field),
        Bson::Array(values) => values.iter().any(contains_risky_query_fields),
        Bson::JavaScriptCode(_) | Bson::JavaScriptCodeWithScope(_) => true,
        _ => false,
    }
}

fn command_document(value: Value) -> Result<Document> {
    let Value::Object(map) = value else {
        bail!("MongoDB 命令必须是 JSON 对象");
    };
    let document = Document::try_from(map).context("MongoDB Extended JSON 格式错误")?;
    ensure!(!document.is_empty(), "MongoDB 命令不能为空");
    Ok(document)
}

fn parse_call(tokens: &[Token<'_>]) -> Result<Document> {
    let mut remaining = tokens;
    expect(&mut remaining, "db")?;
    expect(&mut remaining, ".")?;
    let member = word(&mut remaining)?;
    let call = remaining.first().is_some_and(|token| token.text == "(");
    if member == "runCommand" && call {
        let mut args = arguments(&mut remaining, 1, 1)?.into_iter();
        finish(remaining)?;
        return command_document(args.next().unwrap());
    }
    let collection = if member == "getCollection" && call {
        let mut args = arguments(&mut remaining, 1, 1)?.into_iter();
        let Some(Value::String(name)) = args.next() else {
            bail!("getCollection 需要字符串形式的集合名");
        };
        name
    } else {
        member.to_owned()
    };
    ensure!(
        !collection.is_empty() && !collection.contains('\0'),
        "MongoDB 集合名无效"
    );
    expect(&mut remaining, ".")?;
    let method = word(&mut remaining)?;
    let mut command = match method {
        "find" | "findOne" => {
            let mut args = arguments(&mut remaining, 0, 2)?.into_iter();
            let mut command = doc! { "find": collection, "filter": document(args.next())? };
            if let Some(value) = args.next() {
                command.insert("projection", document(Some(value))?);
            }
            if method == "findOne" {
                command.insert("limit", 1);
                command.insert("singleBatch", true);
            }
            command
        }
        "aggregate" => {
            let mut args = arguments(&mut remaining, 1, 1)?.into_iter();
            let Some(Value::Array(pipeline)) = args.next() else {
                bail!("aggregate 需要管道数组");
            };
            let pipeline = pipeline
                .into_iter()
                .map(|stage| document(Some(stage)))
                .collect::<Result<Vec<_>>>()?;
            doc! { "aggregate": collection, "pipeline": pipeline, "cursor": {} }
        }
        "count" => {
            let mut args = arguments(&mut remaining, 0, 1)?.into_iter();
            doc! { "count": collection, "query": document(args.next())? }
        }
        "distinct" => {
            let mut args = arguments(&mut remaining, 1, 2)?.into_iter();
            let Some(Value::String(key)) = args.next() else {
                bail!("distinct 需要字符串形式的字段名");
            };
            doc! { "distinct": collection, "key": key, "query": document(args.next())? }
        }
        _ => bail!("不支持此 MongoDB 集合方法"),
    };
    while method == "find" && take(&mut remaining, ".") {
        let modifier = word(&mut remaining)?;
        ensure!(
            !command.contains_key(modifier),
            "MongoDB 游标方法只能调用一次"
        );
        let mut args = arguments(&mut remaining, 1, 1)?.into_iter();
        let value = match modifier {
            "sort" => Bson::Document(document(args.next())?),
            "skip" | "limit" => {
                let Some(Value::Number(number)) = args.next() else {
                    bail!("skip 和 limit 需要非负整数");
                };
                Bson::Int64(
                    number
                        .as_i64()
                        .filter(|value| *value >= 0)
                        .context("skip 和 limit 需要非负整数")?,
                )
            }
            _ => bail!("不支持此 MongoDB 游标方法"),
        };
        command.insert(modifier, value);
    }
    finish(remaining)?;
    Ok(command)
}

fn document(value: Option<Value>) -> Result<Document> {
    match value {
        Some(Value::Object(map)) => {
            Document::try_from(map).context("MongoDB Extended JSON 格式错误")
        }
        None => Ok(Document::new()),
        _ => bail!("MongoDB 方法的参数必须是对象"),
    }
}

fn word<'a>(tokens: &mut &[Token<'a>]) -> Result<&'a str> {
    let Some((first, rest)) = tokens.split_first() else {
        bail!("请输入 MongoDB 集合或方法名称");
    };
    ensure!(first.kind == TokenKind::Word, "MongoDB 集合或方法名称无效");
    *tokens = rest;
    Ok(first.text)
}

fn take(tokens: &mut &[Token<'_>], symbol: &str) -> bool {
    if let Some((first, rest)) = tokens.split_first()
        && first.text == symbol
    {
        *tokens = rest;
        return true;
    }
    false
}

fn expect(tokens: &mut &[Token<'_>], symbol: &str) -> Result<()> {
    ensure!(take(tokens, symbol), "MongoDB 脚本需要「{symbol}」");
    Ok(())
}

fn finish(mut tokens: &[Token<'_>]) -> Result<()> {
    take(&mut tokens, ";");
    ensure!(tokens.is_empty(), "每次运行只支持一条 MongoDB 命令");
    Ok(())
}

fn arguments(tokens: &mut &[Token<'_>], min: usize, max: usize) -> Result<Vec<Value>> {
    expect(tokens, "(")?;
    let end = tokens
        .iter()
        .position(|token| token.text == ")")
        .context("MongoDB 方法缺少右括号")?;
    // Normalize the shell's data literals, then let the JSON parser validate their structure.
    let mut json = String::from("[");
    for (index, token) in tokens[..end].iter().enumerate() {
        let next = tokens.get(index + 1).map(|token| token.text);
        match (token.kind, token.text) {
            (TokenKind::Word, key) if next == Some(":") => {
                json.push_str(&Value::String(key.into()).to_string())
            }
            (TokenKind::String, literal) if literal.starts_with('\'') => {
                json.push_str(&single_quoted(literal)?)
            }
            (TokenKind::Symbol, ",")
                if matches!(next, Some("]" | "}" | ")"))
                    && index > 0
                    && !matches!(tokens[index - 1].text, "[" | "{" | ",") =>
            {
                continue;
            }
            (TokenKind::Number | TokenKind::String, _)
            | (TokenKind::Word, "true" | "false" | "null")
            | (TokenKind::Symbol, "{" | "}" | "[" | "]" | "," | ":") => json.push_str(token.text),
            _ => bail!("MongoDB 方法参数需要 JSON 或对象、数组和字符串字面量"),
        }
        json.push(' ');
    }
    json.push(']');
    let args: Vec<Value> = serde_json::from_str(&json).context("MongoDB 方法参数格式错误")?;
    ensure!(
        (min..=max).contains(&args.len()),
        "MongoDB 方法参数数量不正确"
    );
    *tokens = &tokens[end + 1..];
    Ok(args)
}

fn single_quoted(literal: &str) -> Result<String> {
    let mut json = String::from("\"");
    let mut content = literal[1..literal.len() - 1].chars();
    while let Some(ch) = content.next() {
        match ch {
            '\\' => {
                let escaped = content.next().context("MongoDB 字符串转义不完整")?;
                if escaped != '\'' {
                    json.push('\\');
                }
                json.push(escaped);
            }
            '"' => json.push_str("\\\""),
            ch => json.push(ch),
        }
    }
    json.push('"');
    Ok(json)
}

pub fn format(source: &str) -> Result<String> {
    if source.trim().is_empty() {
        return Ok(source.to_owned());
    }
    parse_command(source)?;
    let mut output = String::with_capacity(source.len());
    let code: Vec<_> = tokens(source).collect();
    let mut delimiters = Vec::new();
    let mut indent = 0usize;
    for (index, token) in code.iter().enumerate() {
        let previous = index.checked_sub(1).map(|index| code[index]);
        let prev = previous.map_or("", |token| token.text);
        let current = token.text;
        let closes_block = matches!(current, "}" | "]");
        if closes_block {
            indent -= 1;
        }
        let empty_block = matches!((prev, current), ("{", "}") | ("[", "]"));
        let newline = previous.is_some_and(|token| token.kind == TokenKind::LineComment)
            || (!empty_block && (closes_block || matches!(prev, "{" | "[")))
            || (prev == "," && matches!(delimiters.last(), Some(&("{" | "["))));
        if newline {
            output.push('\n');
            for _ in 0..indent {
                output.push_str("  ");
            }
        } else if matches!(prev, ":" | ",")
            || (previous.is_some() && token.is_comment())
            || previous.is_some_and(Token::is_comment)
        {
            output.push(' ');
        }
        output.push_str(current);
        match current {
            "{" | "[" => {
                indent += 1;
                delimiters.push(current);
            }
            "(" => delimiters.push(current),
            "}" | "]" | ")" => {
                delimiters.pop();
            }
            _ => {}
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mongo_generated_query_requires_review_for_writes_and_server_code() {
        for source in [
            r#"{"find":"items","filter":{"stock":{"$gt":0}}}"#,
            "db.items.aggregate([{$group: {_id: '$status'}}])",
        ] {
            assert!(is_simple_read_query(source), "{source}");
        }
        for source in [
            "db.items.aggregate([{$out: 'archive'}])",
            r#"{"aggregate":"items","pipeline":[{"$merge":"archive"}],"cursor":{}}"#,
            r#"{"find":"items","filter":{"$or":[{"$where":"return true"}]}}"#,
            r#"{"insert":"items","documents":[{"name":"fixture"}]}"#,
            "db.items.find({}); db.runCommand({drop: 'items'})",
        ] {
            assert!(!is_simple_read_query(source), "{source}");
        }
    }

    #[test]
    fn mongo_commands_preserve_order_and_extended_json() {
        let json = r#"{"find":"users","filter":{"_id":{"$oid":"507f1f77bcf86cd799439011"},"n":9223372036854775807}}"#;
        let command = parse_command(json).unwrap();
        assert_eq!(command.keys().next().unwrap(), "find");
        let filter = command.get_document("filter").unwrap();
        assert!(filter.get_object_id("_id").is_ok());
        assert_eq!(filter.get_i64("n").unwrap(), i64::MAX);
        let formatted = format(json).unwrap();
        assert!(formatted.starts_with("{\n  \"find\": \"users\",\n"));
        assert_eq!(parse_command(&formatted).unwrap(), command);
    }

    #[test]
    fn mongo_shell_queries_build_native_commands() {
        let command = parse_command(
            r#"db.getCollection('active.users').find({n: {$gte: 2}}, {name: 1})
                    .sort({_id: -1}).skip(2).limit(5);"#,
        )
        .unwrap();
        assert_eq!(
            command,
            doc! {
                "find": "active.users", "filter": {"n": {"$gte": 2}}, "projection": {"name": 1},
                "sort": {"_id": -1}, "skip": 2i64, "limit": 5i64
            }
        );
        let command = parse_command("db.users.aggregate([{$match: {enabled: true}}])").unwrap();
        assert_eq!(
            command,
            doc! { "aggregate": "users", "pipeline": [{"$match": {"enabled": true}}], "cursor": {} }
        );
        for method in COLLECTION_METHODS {
            parse_command(&format!("db.users.{}{}", method.name, method.arguments)).unwrap();
        }
    }

    #[test]
    fn mongo_script_format_preserves_comments_literals_and_command() {
        let source = r#"/* heading */db.users.find({name:'O\'Neil "quoted"  ', // keep
data: ['};', '//', {'x.y':-2e3}],}).limit(5); // tail"#;
        let formatted = format(source).unwrap();
        assert!(formatted.contains("\n  name: 'O\\'Neil \"quoted\"  ',\n"));
        assert!(formatted.contains("// keep\n  data: [\n"));
        assert_eq!(format(&formatted).unwrap(), formatted);
        assert!(
            tokens(source)
                .map(|token| token.text)
                .eq(tokens(&formatted).map(|token| token.text))
        );
        let command = parse_command(source).unwrap();
        assert_eq!(
            command
                .get_document("filter")
                .unwrap()
                .get_str("name")
                .unwrap(),
            "O'Neil \"quoted\"  "
        );
        assert_eq!(parse_command(&formatted).unwrap(), command);
    }

    #[test]
    fn mongo_script_rejects_javascript_and_invalid_arguments_before_execution() {
        for source in [
            "[]",
            "db.users.find({a: compute()})",
            "db.users.find(,)",
            "db.users.find({a: [,]})",
            "db.users.find({a: 1 2})",
            "db.users.find({}).limit(-1)",
            "db.users.find({}).limit(1).limit(2)",
            "db.users.aggregate({})",
            "db.users.find({}); db.runCommand({drop: 'users'})",
            "db.users.find({}) /* unterminated",
        ] {
            assert!(parse_command(source).is_err(), "{source}");
            assert!(format(source).is_err(), "{source}");
        }
    }
}
