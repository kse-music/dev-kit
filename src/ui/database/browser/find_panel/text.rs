use super::*;
use anyhow::{Result, ensure};

#[derive(PartialEq)]
enum Token {
    Word(String),
    Quoted(String),
    Literal(String),
    Symbol(&'static str),
}

fn tokens(mut source: &str) -> Result<std::iter::Peekable<std::vec::IntoIter<Token>>> {
    let mut items = Vec::new();
    loop {
        source = source.trim_start();
        let Some(ch) = source.chars().next() else {
            break;
        };
        if matches!(ch, '\'' | '"' | '`') {
            source = &source[1..];
            let mut value = String::new();
            loop {
                let next = source.find(ch).context("筛选文本的引号未闭合")?;
                value.push_str(&source[..next]);
                source = &source[next + 1..];
                if let Some(tail) = source.strip_prefix(ch) {
                    source = tail;
                    value.push(ch);
                } else {
                    break;
                }
            }
            items.push(if ch == '\'' {
                Token::Literal(value)
            } else {
                Token::Quoted(value)
            });
        } else if let Some(op) = ["<>", "!=", "=", "<", ">", ","]
            .into_iter()
            .find(|op| source.starts_with(op))
        {
            items.push(Token::Symbol(op));
            source = &source[op.len()..];
        } else {
            let end = source
                .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '+' | '.' | '$')))
                .unwrap_or(source.len());
            ensure!(end != 0, "不支持的筛选字符 {ch}");
            items.push(Token::Word(source[..end].into()));
            source = &source[end..];
        }
    }
    Ok(items.into_iter().peekable())
}

type Tokens = std::iter::Peekable<std::vec::IntoIter<Token>>;

fn keyword(tokens: &mut Tokens, word: &str) -> bool {
    tokens
        .next_if(|token| matches!(token, Token::Word(value) if value.eq_ignore_ascii_case(word)))
        .is_some()
}

fn field(tokens: &mut Tokens, columns: &[String]) -> Result<String> {
    let name = match tokens.next() {
        Some(Token::Word(name) | Token::Quoted(name)) => name,
        _ => anyhow::bail!("请填写字段名"),
    };
    ensure!(columns.contains(&name), "表中没有字段 {name}");
    Ok(name)
}

pub(super) fn read(criteria: &str, ordering: &str, columns: &[String]) -> Result<MysqlFind> {
    let mut filters = Vec::new();
    let mut join = None;
    let mut criteria = tokens(criteria)?;
    while criteria.peek().is_some() {
        let name = field(&mut criteria, columns)?;
        let (op, value) = if keyword(&mut criteria, "IS") {
            let negated = keyword(&mut criteria, "NOT");
            ensure!(keyword(&mut criteria, "NULL"), "IS 后须为 NULL 或 NOT NULL");
            (
                if negated {
                    Operator::NotEqual
                } else {
                    Operator::Equal
                },
                Cell::Null,
            )
        } else {
            let op = match criteria.next() {
                Some(Token::Symbol("=")) => Operator::Equal,
                Some(Token::Symbol("<>" | "!=")) => Operator::NotEqual,
                Some(Token::Symbol("<")) => Operator::Less,
                Some(Token::Symbol(">")) => Operator::Greater,
                Some(Token::Word(value)) if value.eq_ignore_ascii_case("CONTAINS") => {
                    Operator::Contains
                }
                Some(Token::Word(value))
                    if value.eq_ignore_ascii_case("NOT") && keyword(&mut criteria, "CONTAINS") =>
                {
                    Operator::NotContains
                }
                _ => anyhow::bail!("请选择常用比较符、CONTAINS 或 IS NULL"),
            };
            let value = match criteria.next() {
                Some(Token::Literal(value)) => Cell::Text(value),
                Some(Token::Word(value)) if value.parse::<f64>().is_ok_and(f64::is_finite) => {
                    Cell::Text(value)
                }
                Some(Token::Word(value)) if value.eq_ignore_ascii_case("X") => {
                    let Some(Token::Literal(hex)) = criteria.next() else {
                        anyhow::bail!("二进制格式应为 X'00FF'")
                    };
                    Cell::Binary(hex::decode(hex).context("二进制值不是有效的十六进制")?)
                }
                _ => anyhow::bail!("文本值请使用单引号，数值可直接输入"),
            };
            ensure!(
                !matches!(op, Operator::Contains | Operator::NotContains)
                    || matches!(value, Cell::Text(_)),
                "包含筛选只支持文本值"
            );
            (op, value)
        };
        filters.push((name, op, value));
        if criteria.peek().is_none() {
            break;
        }
        let any = keyword(&mut criteria, "OR");
        ensure!(
            any || keyword(&mut criteria, "AND"),
            "条件之间请使用 AND 或 OR"
        );
        ensure!(
            join.is_none_or(|previous| previous == any),
            "本面板每次使用一种条件关系"
        );
        ensure!(criteria.peek().is_some(), "请补全下一条筛选条件");
        join = Some(any);
    }
    let mut order = Vec::new();
    let mut ordering = tokens(ordering)?;
    while ordering.peek().is_some() {
        let name = field(&mut ordering, columns)?;
        ensure!(
            !order.iter().any(|(field, _)| field == &name),
            "字段 {name} 已用于排序"
        );
        let desc = keyword(&mut ordering, "DESC");
        if !desc {
            keyword(&mut ordering, "ASC");
        }
        order.push((name, desc));
        if ordering.peek().is_none() {
            break;
        }
        ensure!(
            ordering.next() == Some(Token::Symbol(",")) && ordering.peek().is_some(),
            "排序规则之间请使用逗号"
        );
    }
    Ok(MysqlFind {
        filters,
        order,
        match_any: join.unwrap_or(false),
    })
}

pub(super) fn write(find: &MysqlFind) -> (String, String) {
    let field = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let criteria = find
        .filters
        .iter()
        .map(|(name, op, value)| {
            let name = field(name);
            if matches!(value, Cell::Null) {
                return format!(
                    "{name} IS {}NULL",
                    if *op == Operator::NotEqual {
                        "NOT "
                    } else {
                        ""
                    }
                );
            }
            let op = match op {
                Operator::Equal => "=",
                Operator::NotEqual => "<>",
                Operator::Less => "<",
                Operator::Greater => ">",
                Operator::Contains => "CONTAINS",
                Operator::NotContains => "NOT CONTAINS",
            };
            let literal = match value {
                Cell::Text(value) => format!("'{}'", value.replace('\'', "''")),
                Cell::Binary(value) => format!("X'{}'", hex::encode(value)),
                Cell::Null => unreachable!(),
            };
            format!("{name} {op} {literal}")
        })
        .collect::<Vec<_>>()
        .join(if find.match_any { " OR\n" } else { " AND\n" });
    let order = find
        .order
        .iter()
        .map(|(name, desc)| format!("{} {}", field(name), if *desc { "DESC" } else { "ASC" }))
        .collect::<Vec<_>>()
        .join(", ");
    (criteria, order)
}
