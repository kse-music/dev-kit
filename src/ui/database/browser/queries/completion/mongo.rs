use super::{App, QueryCompletion, Rope, RopeExt, Scope, Task, tr};
use devkit::database::{
    catalog::{BrowseRequest, mongo::Operation},
    mongo_script::{
        COLLECTION_METHODS, CURSOR_METHODS, DATABASE_METHODS, Method, TokenKind, is_identifier,
        tokens,
    },
};
use lsp_types::{CompletionItem, CompletionItemKind as Item, CompletionResponse, Range, TextEdit};
use std::ops;

const COLLECTION_COMMANDS: &[&str] = &[
    "aggregate",
    "count",
    "delete",
    "distinct",
    "find",
    "findAndModify",
    "insert",
    "update",
];

const OPERATORS: &str = "$abs $add $addFields $all $and $arrayElemAt $avg $bucket $bucketAuto
    $ceil $cmp $concat $concatArrays $cond $convert $count $dateAdd $dateSubtract $dateToString
    $densify $divide $elemMatch $eq $exists $expr $facet $filter $first $floor $geoNear $getField
    $group $gt $gte $ifNull $in $inc $isArray $last $let $limit $lookup $lt $lte $map $match $max
    $merge $mergeObjects $min $mod $multiply $ne $nin $nor $not $or $out $project $pull $push
    $reduce $regex $regexMatch $replaceRoot $replaceWith $round $sample $set $setDifference
    $setIntersection $setUnion $size $skip $slice $sort $sortByCount $split $substrCP $subtract
    $sum $switch $toDate $toDouble $toInt $toLong $toLower $toObjectId $toString $toUpper $type
    $unionWith $unset $unwind $where";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Root,
    Database,
    Collection,
    Cursor,
    Command,
    CollectionName,
    Operator,
}

struct Position<'a> {
    target: Target,
    prefix: &'a str,
    range: ops::Range<usize>,
    db_start: usize,
    quoted: bool,
    has_arguments: bool,
    has_colon: bool,
}

impl<'a> Position<'a> {
    fn at(source: &'a str, cursor: usize) -> Option<Self> {
        source.get(..cursor)?;
        let mut before = Vec::new();
        let mut nesting = Vec::new();
        let mut current = None;
        for token in tokens(source) {
            if token.start >= cursor {
                break;
            }
            if cursor < token.end()
                || (cursor == token.end()
                    && matches!(
                        token.kind,
                        TokenKind::Word | TokenKind::OpenString | TokenKind::LineComment
                    ))
            {
                if token.is_comment() {
                    return None;
                }
                current = Some(token);
                break;
            }
            if !token.is_comment() {
                match token.text {
                    "{" | "[" | "(" => nesting.push(token.text),
                    "}" | "]" | ")" => {
                        nesting.pop();
                    }
                    _ => {}
                }
                before.push(token);
            } else if token.kind == TokenKind::BlockComment && !token.text[2..].ends_with("*/") {
                return None;
            }
        }
        let range = current.map_or(cursor..cursor, |token| token.start..token.end());
        let prefix = &source[range.start..cursor];
        let quoted = current
            .is_some_and(|token| matches!(token.kind, TokenKind::String | TokenKind::OpenString));
        let prefix = if quoted { &prefix[1..] } else { prefix };
        let code: Vec<_> = before.iter().map(|token| token.text).collect();
        let last = code.last().copied().unwrap_or_default();
        let json = code.first() == Some(&"{");
        let target = match code.as_slice() {
            [] if !quoted => Target::Root,
            ["db", "."] if !quoted => Target::Database,
            ["db", ".", collection, "."] if !quoted && is_identifier(collection) => {
                Target::Collection
            }
            ["db", ".", "getCollection", "(", name, ")", "."]
                if !quoted && name.starts_with(['"', '\'']) =>
            {
                Target::Collection
            }
            ["db", ".", "getCollection", "("] if quoted || current.is_none() => {
                Target::CollectionName
            }
            ["{"] if quoted || current.is_none() || !prefix.starts_with('$') => Target::Command,
            ["{", command, ":"]
                if COLLECTION_COMMANDS.iter().any(|name| {
                    command
                        .strip_prefix('"')
                        .and_then(|key| key.strip_suffix('"'))
                        == Some(name)
                }) =>
            {
                Target::CollectionName
            }
            _ if prefix.starts_with('$')
                && nesting.last() == Some(&"{")
                && matches!(last, "{" | ",") =>
            {
                Target::Operator
            }
            _ if !quoted && last == "." && nesting.is_empty() && find_cursor(&code) => {
                Target::Cursor
            }
            _ => return None,
        };
        let suffix = source[range.end..].trim_start();
        Some(Self {
            target,
            prefix,
            range,
            db_start: before.first().map_or(0, |token| token.start),
            quoted: quoted || json,
            has_arguments: suffix.starts_with('('),
            has_colon: suffix.starts_with(':'),
        })
    }
}

fn find_cursor(code: &[&str]) -> bool {
    code.ends_with(&[")", "."])
        && matches!(
            code,
            ["db", ".", _, ".", "find", "(", ..]
                | [
                    "db",
                    ".",
                    "getCollection",
                    "(",
                    _,
                    ")",
                    ".",
                    "find",
                    "(",
                    ..
                ]
        )
}

pub(super) fn trigger(input: &str) -> bool {
    matches!(input, "." | "$" | "\"" | "'" | ":")
        || (!input.is_empty() && input.chars().all(|ch| ch.is_alphanumeric() || ch == '_'))
}

pub(super) fn complete(
    provider: &QueryCompletion,
    text: &Rope,
    cursor: usize,
    cx: &mut App,
) -> Task<anyhow::Result<CompletionResponse>> {
    let source = text.to_string();
    let Some(position) = Position::at(&source, cursor) else {
        return Task::ready(Ok(CompletionResponse::Array(vec![])));
    };
    let direct = position.items(text, &[]);
    if !matches!(position.target, Target::Database | Target::CollectionName) {
        return Task::ready(Ok(CompletionResponse::Array(direct)));
    }
    let scope = provider
        .workbench
        .read_with(cx, |view, _| {
            provider
                .target(view)
                .map(|(connection, draft)| Scope::get(connection, draft))
        })
        .ok()
        .flatten();
    let Some(scope) = scope.filter(|scope| !scope.database.is_empty()) else {
        return Task::ready(Ok(CompletionResponse::Array(direct)));
    };
    let provider = provider.clone();
    let text = text.clone();
    cx.spawn(async move |cx| {
        let request = BrowseRequest::Mongo(Operation::CollectionNames(scope.database.clone()));
        let names = provider
            .catalog
            .names(&provider, &scope, request, false, cx)
            .await;
        let current = provider
            .workbench
            .read_with(cx, |view, _| {
                provider
                    .target(view)
                    .map(|(connection, draft)| Scope::get(connection, draft))
            })
            .ok()
            .flatten();
        let items = if current.as_ref() == Some(&scope) {
            Position::at(&source, cursor)
                .map_or_else(Vec::new, |position| position.items(&text, &names))
        } else {
            Vec::new()
        };
        Ok(CompletionResponse::Array(items))
    })
}

impl Position<'_> {
    fn items(&self, text: &Rope, names: &[String]) -> Vec<CompletionItem> {
        let mut items = Vec::new();
        let prefix = self.prefix.to_lowercase();
        let mut add = |name: &str, kind, detail: &str, insert: String, start| {
            if name.to_lowercase().starts_with(&prefix) {
                items.push(CompletionItem {
                    label: name.to_owned(),
                    detail: Some(detail.to_owned()),
                    kind: Some(kind),
                    filter_text: Some(self.prefix.to_owned()),
                    text_edit: Some(
                        TextEdit::new(
                            Range::new(
                                text.offset_to_position(start),
                                text.offset_to_position(self.range.end),
                            ),
                            insert,
                        )
                        .into(),
                    ),
                    ..Default::default()
                });
            }
        };
        let methods: &[Method] = match self.target {
            Target::Root => {
                add(
                    "db",
                    Item::KEYWORD,
                    tr("当前数据库"),
                    "db".into(),
                    self.range.start,
                );
                &[]
            }
            Target::Database | Target::CollectionName => {
                for name in names {
                    let (insert, start) = if self.target == Target::CollectionName {
                        (json_string(name), self.range.start)
                    } else if is_identifier(name)
                        && !DATABASE_METHODS.iter().any(|method| method.name == name)
                    {
                        (name.clone(), self.range.start)
                    } else {
                        (
                            format!("db.getCollection({})", json_string(name)),
                            self.db_start,
                        )
                    };
                    add(name, Item::STRUCT, tr("集合"), insert, start);
                }
                if self.target == Target::Database {
                    DATABASE_METHODS
                } else {
                    &[]
                }
            }
            Target::Collection => COLLECTION_METHODS,
            Target::Cursor => CURSOR_METHODS,
            Target::Command => {
                for name in COLLECTION_COMMANDS.iter().copied().chain(["ping"]) {
                    let suffix = if self.has_colon { "" } else { ": " };
                    add(
                        name,
                        Item::KEYWORD,
                        tr("JSON 命令"),
                        format!("\"{name}\"{suffix}"),
                        self.range.start,
                    );
                }
                &[]
            }
            Target::Operator => {
                for name in OPERATORS.split_ascii_whitespace() {
                    let mut insert = if self.quoted {
                        json_string(name)
                    } else {
                        name.into()
                    };
                    if !self.has_colon {
                        insert.push_str(": ");
                    }
                    add(
                        name,
                        Item::OPERATOR,
                        tr("MongoDB 操作符"),
                        insert,
                        self.range.start,
                    );
                }
                &[]
            }
        };
        for method in methods {
            let arguments = if self.has_arguments {
                ""
            } else {
                method.arguments
            };
            add(
                method.name,
                Item::METHOD,
                method.signature,
                format!("{}{arguments}", method.name),
                self.range.start,
            );
        }
        items.sort_by(|a, b| {
            (a.kind == Some(Item::METHOD), &a.label).cmp(&(b.kind == Some(Item::METHOD), &b.label))
        });
        items.truncate(80);
        items
    }
}

fn json_string(value: &str) -> String {
    serde_json::Value::String(value.into()).to_string()
}
