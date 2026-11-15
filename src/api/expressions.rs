use super::{Request, Response, SavedApi};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Months, TimeDelta, Utc};
use hmac::{Hmac, Mac};
use jsonpath_rust::JsonPath;
use rand::Rng;
use serde_json::{Value, json};
use sha2::Digest;
use std::collections::BTreeMap;

pub const FUNCTIONS: &[&str] = &[
    "timestamp",
    "uuid",
    "random",
    "randomString",
    "base64",
    "lower",
    "upper",
    "length",
    "substring",
    "jsonPath",
    "xPath",
    "hmac",
    "sha",
    "md5",
    "string",
    "math",
    "addTime",
    "formatDate",
];

#[derive(Clone, Default)]
pub struct Evaluation {
    pub variables: BTreeMap<String, String>,
    pub resources: BTreeMap<Vec<String>, Value>,
    pub ambiguous: std::collections::BTreeSet<Vec<String>>,
}
impl Evaluation {
    pub fn new(api: &SavedApi, responses: &BTreeMap<String, Response>) -> Self {
        let mut result = Self {
            variables: api.environment_values(),
            resources: BTreeMap::new(),
            ambiguous: Default::default(),
        };
        let mut paths = std::collections::BTreeSet::new();
        for request in &api.requests {
            let path = api.path(request);
            if !paths.insert(path.clone()) {
                result.ambiguous.insert(path);
            }
            let response = responses.get(&request.id);
            result.insert(api.path(request), request, response);
        }
        result
    }
    pub fn insert(&mut self, path: Vec<String>, request: &Request, response: Option<&Response>) {
        let headers = request
            .headers
            .iter()
            .filter(|f| f.enabled)
            .map(|f| (f.name.to_ascii_lowercase(), Value::String(f.value.clone())))
            .collect::<serde_json::Map<_, _>>();
        let query = request
            .query
            .iter()
            .filter(|f| f.enabled)
            .map(|f| (f.name.clone(), Value::String(f.value.clone())))
            .collect::<serde_json::Map<_, _>>();
        let mut data = json!({"request":{"method":request.method,"uri":request.url,"headers":headers,"query":query,"body":body_value(&request.body.text)}});
        if let Some(r) = response {
            let headers = r
                .headers
                .iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), Value::String(v.clone())))
                .collect::<serde_json::Map<_, _>>();
            data["request"]["uri"] = r.url.clone().into();
            data["request"]["method"] = r.method.clone().into();
            data["request"]["headers"] = r
                .sent_headers
                .iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), Value::String(v.clone())))
                .collect::<serde_json::Map<_, _>>()
                .into();
            if let Some(body) = &r.sent_body {
                data["request"]["body"] = body_value(body);
            }
            data["response"] = json!({"status":{"code":r.status,"message":r.status_text},"headers":headers,"body":body_value(&r.text())});
        }
        self.resources.insert(path, data);
    }
    pub fn expand(&self, text: &str) -> Result<String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let end = expression_end(after).context("表达式缺少结束符 }")?;
            out.push_str(&display(&self.evaluate(&after[..end])?));
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Ok(out)
    }
    pub fn evaluate(&self, source: &str) -> Result<Value> {
        let mut parser = Parser { source, pos: 0 };
        let first = parser.atom()?;
        let mut path = Vec::new();
        let mut value = match first {
            Atom::Call(name, args) => function(&name, None, &args)?,
            Atom::Value(Value::String(name)) => {
                path.push(name.clone());
                Value::String(name)
            }
            Atom::Value(value) => value,
        };
        let mut resolved = path.is_empty();
        while parser.consume('.') {
            match parser.atom()? {
                Atom::Value(Value::String(key)) if !resolved => path.push(key),
                Atom::Value(Value::String(key)) => value = access(&value, &key)?.clone(),
                Atom::Call(name, args) => {
                    if !resolved {
                        value = self.resolve(&path)?;
                        resolved = true;
                    }
                    value = function(&name, Some(value), &args)?;
                }
                _ => bail!("表达式路径需要名称或函数"),
            }
        }
        parser.space();
        ensure!(parser.pos == source.len(), "表达式包含无法解析的字符");
        if !resolved {
            value = self.resolve(&path)?;
        }
        Ok(value)
    }
    fn resolve(&self, path: &[String]) -> Result<Value> {
        ensure!(!path.is_empty(), "表达式不能为空");
        if let Some(value) = self.variables.get(&path[0]) {
            let mut current = Value::String(value.clone());
            for key in &path[1..] {
                current = access(&body_value(&display(&current)), key)?.clone();
            }
            return Ok(current);
        }
        // Longest exact repository prefix; a short request name is accepted only if unique.
        let mut found: Vec<_> = self
            .resources
            .iter()
            .filter(|(p, _)| path.starts_with(p))
            .collect();
        found.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
        if let Some((prefix, value)) = found.first() {
            ensure!(
                !self.ambiguous.contains(*prefix),
                "请求路径不唯一，请先重命名重名资源"
            );
            let mut current = (*value).clone();
            for key in &path[prefix.len()..] {
                current = access(&current, key)?.clone();
            }
            return Ok(current);
        }
        let candidates: Vec<_> = self
            .resources
            .iter()
            .filter(|(p, _)| p.last() == path.first())
            .collect();
        if candidates.len() == 1 {
            ensure!(
                !self.ambiguous.contains(candidates[0].0),
                "请求名称不唯一，请使用唯一资源路径"
            );
            let mut current = candidates[0].1.clone();
            for key in &path[1..] {
                current = access(&current, key)?.clone();
            }
            return Ok(current);
        }
        ensure!(candidates.len() < 2, "请求名称不唯一，请使用完整目录路径");
        ensure!(path.len() == 1, "引用的请求或响应不存在，请先发送上游请求");
        Ok(Value::String(path[0].clone()))
    }
}
/// Rewrite repository paths without touching literal strings or function arguments.
pub fn rewrite_paths(text: &str, changes: &[(Vec<String>, Vec<String>)]) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start + 2]);
        let after = &rest[start + 2..];
        let Some(end) = expression_end(after) else {
            out.push_str(after);
            return out;
        };
        let body = &after[..end];
        let mut parser = Parser {
            source: body,
            pos: 0,
        };
        let mut path = Vec::new();
        let mut positions = Vec::new();
        loop {
            match parser.atom() {
                Ok(Atom::Value(Value::String(name))) => {
                    path.push(name);
                    positions.push(parser.pos);
                }
                _ => break,
            }
            if !parser.consume('.') {
                break;
            }
        }
        if let Some((old, new)) = changes
            .iter()
            .filter(|(old, _)| path.starts_with(old))
            .max_by_key(|(old, _)| old.len())
        {
            out.push_str(
                &new.iter()
                    .map(|s| serde_json::to_string(s).unwrap())
                    .collect::<Vec<_>>()
                    .join("."),
            );
            out.push_str(&body[positions[old.len() - 1]..]);
        } else {
            out.push_str(body);
        }
        out.push('}');
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}
pub fn body_value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.into()))
}
pub fn display(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        _ => value.to_string(),
    }
}
fn access<'a>(value: &'a Value, key: &str) -> Result<&'a Value> {
    match value {
        Value::Array(items) => items.get(key.parse::<usize>().context("数组索引无效")?),
        Value::Object(items) => items.get(key).or_else(|| {
            items
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v)
        }),
        _ => None,
    }
    .context("引用的字段不存在")
}
fn expression_end(text: &str) -> Option<usize> {
    let mut quote = None;
    let mut escape = false;
    for (i, ch) in text.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if ch == '\\' && quote.is_some() {
            escape = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch == '}' {
            return Some(i);
        }
    }
    None
}
enum Atom {
    Value(Value),
    Call(String, Vec<Value>),
}
struct Parser<'a> {
    source: &'a str,
    pos: usize,
}
impl Parser<'_> {
    fn space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += self.peek().unwrap().len_utf8();
        }
    }
    fn peek(&self) -> Option<char> {
        self.source[self.pos..].chars().next()
    }
    fn consume(&mut self, ch: char) -> bool {
        self.space();
        if self.peek() == Some(ch) {
            self.pos += ch.len_utf8();
            true
        } else {
            false
        }
    }
    fn atom(&mut self) -> Result<Atom> {
        self.space();
        if matches!(self.peek(), Some('"' | '\'')) {
            return Ok(Atom::Value(Value::String(self.string()?)));
        }
        if self.peek().is_some_and(|c| c.is_ascii_digit() || c == '-') {
            let pattern = regex::Regex::new(r"^-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?").unwrap();
            if let Some(m) = pattern.find(&self.source[self.pos..]) {
                self.pos += m.end();
                return Ok(Atom::Value(
                    serde_json::from_str(m.as_str()).context("数值常量无效")?,
                ));
            }
        }
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            self.pos += 1;
        }
        ensure!(self.pos > start, "表达式需要名称、常量或函数");
        let name = self.source[start..self.pos].to_string();
        if self.consume('(') {
            let mut args = Vec::new();
            if !self.consume(')') {
                loop {
                    self.space();
                    let start = self.pos;
                    if matches!(self.peek(), Some('"' | '\'')) {
                        args.push(Value::String(self.string()?));
                    } else {
                        while self.peek().is_some_and(|c| c != ',' && c != ')') {
                            self.pos += self.peek().unwrap().len_utf8();
                        }
                        args.push(
                            serde_json::from_str(self.source[start..self.pos].trim())
                                .context("函数参数需为字符串、数值或布尔值")?,
                        );
                    }
                    if self.consume(')') {
                        break;
                    }
                    ensure!(self.consume(','), "函数参数之间缺少逗号");
                }
            }
            Ok(Atom::Call(name, args))
        } else {
            Ok(Atom::Value(
                serde_json::from_str(&name).unwrap_or(Value::String(name)),
            ))
        }
    }
    fn string(&mut self) -> Result<String> {
        let quote = self.peek().unwrap();
        self.pos += 1;
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            self.pos += ch.len_utf8();
            if ch == quote {
                return Ok(out);
            }
            if ch == '\\' {
                let next = self.peek().context("字符串转义未完成")?;
                self.pos += next.len_utf8();
                if next == 'u' {
                    let mut code = self.unicode()?;
                    if (0xd800..=0xdbff).contains(&code) {
                        ensure!(
                            self.source[self.pos..].starts_with("\\u"),
                            "Unicode 代理对不完整"
                        );
                        self.pos += 2;
                        let low = self.unicode()?;
                        ensure!((0xdc00..=0xdfff).contains(&low), "Unicode 代理对无效");
                        code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                    }
                    out.push(char::from_u32(code).context("Unicode 转义无效")?);
                    continue;
                }
                out.push(match next {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    other => other,
                });
            } else {
                out.push(ch);
            }
        }
        bail!("字符串缺少结束引号")
    }
    fn unicode(&mut self) -> Result<u32> {
        let end = self.pos.checked_add(4).context("Unicode 转义无效")?;
        let digits = self
            .source
            .get(self.pos..end)
            .context("Unicode 转义不完整")?;
        let value = u32::from_str_radix(digits, 16).context("Unicode 转义无效")?;
        self.pos = end;
        Ok(value)
    }
}
fn argument(args: &[Value], index: usize) -> Result<String> {
    args.get(index).map(display).context("函数缺少参数")
}
fn number(value: &Value) -> Result<f64> {
    let number = display(value).parse::<f64>().context("需要数值")?;
    ensure!(number.is_finite(), "需要有限数值");
    Ok(number)
}
fn numeric(value: f64) -> Result<Value> {
    ensure!(value.is_finite(), "数值结果无效");
    serde_json::from_str(ryu_js::Buffer::new().format(value)).context("数值结果无法表示")
}
pub fn select_json(value: &Value, path: &str) -> Result<Vec<Value>> {
    value
        .query(path)
        .map_err(|e| anyhow::anyhow!("JSONPath 无效：{e}"))
        .map(|items| items.into_iter().cloned().collect())
}
pub fn select_xml(text: &str, path: &str) -> Result<Value> {
    let package = sxd_document::parser::parse(text).context("XML 解析失败")?;
    let document = package.as_document();
    let xpath = sxd_xpath::Factory::new()
        .build(path)
        .context("XPath 语法无效")?
        .context("XPath 不能为空")?;
    let mut context = sxd_xpath::Context::new();
    if let Some(root) = document.root().children().iter().find_map(|c| c.element()) {
        for namespace in root.namespaces_in_scope() {
            if !namespace.prefix().is_empty() {
                context.set_namespace(namespace.prefix(), namespace.uri());
            }
        }
    }
    let value = xpath
        .evaluate(&context, document.root())
        .context("XPath 求值失败")?;
    Ok(match value {
        sxd_xpath::Value::Nodeset(nodes) => Value::Array(
            nodes
                .document_order()
                .iter()
                .map(|n| {
                    Value::String(match n {
                        sxd_xpath::nodeset::Node::Element(element) => xml_element(*element),
                        _ => n.string_value(),
                    })
                })
                .collect(),
        ),
        sxd_xpath::Value::Boolean(v) => json!(v),
        sxd_xpath::Value::Number(v) => numeric(v)?,
        sxd_xpath::Value::String(v) => v.into(),
    })
}
fn xml_element(element: sxd_document::dom::Element<'_>) -> String {
    fn escape(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }
    let name = element
        .preferred_prefix()
        .filter(|p| !p.is_empty())
        .map(|p| format!("{p}:{}", element.name().local_part()))
        .unwrap_or_else(|| element.name().local_part().into());
    let mut attrs: Vec<_> = element
        .attributes()
        .iter()
        .map(|a| {
            let name = a
                .preferred_prefix()
                .filter(|p| !p.is_empty())
                .map(|p| format!("{p}:{}", a.name().local_part()))
                .unwrap_or_else(|| a.name().local_part().into());
            (name, a.value().to_string())
        })
        .collect();
    for ns in element.namespaces_in_scope() {
        if ns.prefix() != "xml" {
            attrs.push((
                if ns.prefix().is_empty() {
                    "xmlns".into()
                } else {
                    format!("xmlns:{}", ns.prefix())
                },
                ns.uri().into(),
            ));
        }
    }
    attrs.sort();
    let mut out = format!("<{name}");
    for (name, value) in attrs {
        out.push_str(&format!(" {name}=\"{}\"", escape(&value)));
    }
    let children = element.children();
    if children.is_empty() {
        out.push_str("/>");
        return out;
    }
    out.push('>');
    let has_elements = children.iter().any(|c| c.element().is_some());
    for child in children {
        if let Some(e) = child.element() {
            out.push_str(&xml_element(e));
        } else if let Some(text) = child.text() {
            if !has_elements || !text.text().trim().is_empty() {
                out.push_str(&escape(text.text()));
            }
        }
    }
    out.push_str(&format!("</{name}>"));
    out
}
pub fn xml_expected(text: &str) -> Result<String> {
    let trimmed = text.trim();
    if trimmed.starts_with('<')
        || trimmed.starts_with('[') && trimmed.contains('<') && !trimmed.starts_with("[\"")
    {
        let body = if trimmed.starts_with('[') {
            trimmed
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .context("XML 节点列表缺少结束括号")?
        } else {
            trimmed
        };
        return Ok(select_xml(&format!("<__devkit>{body}</__devkit>"), "/__devkit/*")?.to_string());
    }
    if let Ok(Value::Array(values)) = serde_json::from_str::<Value>(trimmed) {
        return Ok(Value::Array(
            values
                .into_iter()
                .map(|value| {
                    if let Some(s) = value.as_str().filter(|s| s.starts_with('<')) {
                        select_xml(s, "/*")
                            .ok()
                            .and_then(|v| v.as_array().and_then(|a| a.first()).cloned())
                            .unwrap_or(value)
                    } else {
                        value
                    }
                })
                .collect(),
        )
        .to_string());
    }
    Ok(json!([text]).to_string())
}
fn function(name: &str, input: Option<Value>, args: &[Value]) -> Result<Value> {
    let value = input.unwrap_or(Value::Null);
    let text = display(&value);
    let result = match name {
        "timestamp" => json!(Utc::now().timestamp_millis()),
        "uuid" => uuid::Uuid::new_v4().to_string().into(),
        "random" => {
            let max = args
                .first()
                .map(number)
                .transpose()?
                .unwrap_or(1_000_000_000.0);
            ensure!(max >= 1.0 && max <= u64::MAX as f64, "随机数上限无效");
            json!(rand::thread_rng().gen_range(0..max as u64))
        }
        "randomString" => {
            let length = args.first().map(number).transpose()?.unwrap_or(10.) as usize;
            ensure!(length <= 65536, "随机字符串过长");
            let mut chars = String::new();
            for (i, alphabet) in [
                "abcdefghijklmnopqrstuvwxyz",
                "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
                "0123456789",
            ]
            .iter()
            .enumerate()
            {
                if args.get(i + 1).and_then(Value::as_bool).unwrap_or(true) {
                    chars.push_str(alphabet);
                }
            }
            ensure!(!chars.is_empty(), "请选择随机字符范围");
            let bytes = chars.as_bytes();
            Value::String(
                (0..length)
                    .map(|_| bytes[rand::thread_rng().gen_range(0..bytes.len())] as char)
                    .collect(),
            )
        }
        "base64" => STANDARD.encode(text).into(),
        "lower" => text.to_lowercase().into(),
        "upper" => text.to_uppercase().into(),
        "length" => json!(match &value {
            Value::String(s) => s.encode_utf16().count(),
            Value::Array(a) => a.len(),
            Value::Object(o) => o.len(),
            _ => bail!("此值不支持 length"),
        }),
        "substring" => {
            let chars: Vec<_> = text.encode_utf16().collect();
            let start = args.first().map(number).transpose()?.unwrap_or(0.).max(0.) as usize;
            let end = args
                .get(1)
                .map(number)
                .transpose()?
                .unwrap_or(chars.len() as f64)
                .max(0.) as usize;
            let (a, b) = (
                start.min(end).min(chars.len()),
                start.max(end).min(chars.len()),
            );
            String::from_utf16_lossy(&chars[a..b]).into()
        }
        "jsonPath" => {
            let parsed = body_value(&text);
            let mut matches = select_json(&parsed, &argument(args, 0)?)?;
            if matches.len() == 1 {
                matches.remove(0)
            } else {
                matches.into()
            }
        }
        "xPath" => select_xml(&text, &argument(args, 0)?)?,
        "md5" => hex::encode(md5::Md5::digest(text.as_bytes())).into(),
        "sha" | "hmac" => {
            let algorithm = argument(args, 0)?.to_ascii_lowercase();
            let output = argument(args, if name == "sha" { 1 } else { 2 })?;
            macro_rules! hash {
                ($ty:ty) => {{
                    if name == "sha" {
                        <$ty>::digest(text.as_bytes()).to_vec()
                    } else {
                        let secret = argument(args, 1)?;
                        let mut mac = <Hmac<$ty> as Mac>::new_from_slice(secret.as_bytes())
                            .context("HMAC 密钥无效")?;
                        mac.update(text.as_bytes());
                        mac.finalize().into_bytes().to_vec()
                    }
                }};
            }
            let bytes = match algorithm.as_str() {
                "sha1" => hash!(sha1::Sha1),
                "sha224" => hash!(sha2::Sha224),
                "sha256" => hash!(sha2::Sha256),
                "sha384" => hash!(sha2::Sha384),
                "sha512" => hash!(sha2::Sha512),
                _ => bail!("不支持的哈希算法"),
            };
            if output.eq_ignore_ascii_case("base64") {
                STANDARD.encode(bytes).into()
            } else {
                ensure!(
                    output.eq_ignore_ascii_case("hex"),
                    "哈希输出应为 Base64 或 Hex"
                );
                hex::encode(bytes).into()
            }
        }
        "string" => {
            let quote = args.first().map(display).unwrap_or_else(|| "\"".into());
            ensure!(quote == "\"" || quote == "'", "引号参数无效");
            let escaped = text
                .replace('\\', "\\\\")
                .replace(&quote, &format!("\\{quote}"));
            format!("{quote}{escaped}{quote}").into()
        }
        "math" => {
            let lhs = number(&value)?;
            let rhs = number(args.get(1).context("缺少运算数")?)?;
            numeric(match argument(args, 0)?.as_str() {
                "ADD" => lhs + rhs,
                "SUBTRACT" => lhs - rhs,
                "MULTIPLY" => lhs * rhs,
                "DIVIDE" => {
                    ensure!(rhs != 0., "不能除以零");
                    lhs / rhs
                }
                _ => bail!("数学运算无效"),
            })?
        }
        "addTime" => {
            let date =
                DateTime::from_timestamp_millis(number(&value)? as i64).context("时间戳无效")?;
            let count = number(args.get(1).context("缺少时间增量")?)? as i64;
            let date = match argument(args, 0)?.as_str() {
                "YEAR" | "MONTH" => {
                    let unit = if argument(args, 0)? == "YEAR" { 12 } else { 1 };
                    let count = count.checked_mul(unit).context("日期增量过大")?;
                    let months =
                        Months::new(u32::try_from(count.unsigned_abs()).context("日期增量过大")?);
                    if count >= 0 {
                        date.checked_add_months(months)
                    } else {
                        date.checked_sub_months(months)
                    }
                    .context("日期超出范围")?
                }
                unit => {
                    let factor = match unit {
                        "WEEK" => 604800,
                        "DAY" => 86400,
                        "HOUR" => 3600,
                        "MINUTE" => 60,
                        "SECOND" => 1,
                        _ => bail!("时间单位无效"),
                    };
                    date.checked_add_signed(
                        TimeDelta::try_seconds(count.checked_mul(factor).context("时间增量过大")?)
                            .context("时间增量过大")?,
                    )
                    .context("日期超出范围")?
                }
            };
            json!(date.timestamp_millis())
        }
        "formatDate" => {
            let date = match argument(args, 0)?.as_str() {
                "TIMESTAMP" => {
                    DateTime::from_timestamp_millis(number(&value)? as i64).context("时间戳无效")?
                }
                "ISO_8601" => DateTime::parse_from_rfc3339(&text)
                    .context("ISO 日期无效")?
                    .with_timezone(&Utc),
                _ => bail!("输入日期格式无效"),
            };
            match argument(args, 1)?.as_str() {
                "TIMESTAMP" => json!(date.timestamp_millis()),
                "ISO_8601" => date
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                    .into(),
                _ => bail!("输出日期格式无效"),
            }
        }
        _ => bail!("不支持的表达式函数：{name}"),
    };
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expression_grammar_and_functions() {
        let mut eval = Evaluation::default();
        eval.variables.insert("host".into(), "example.test".into());
        assert_eq!(
            eval.expand("https://${\"host\"}/${\"a}b\".upper()}")
                .unwrap(),
            "https://example.test/A}B"
        );
        for (expression, expected) in [
            (
                "\"username:password\".base64()",
                json!("dXNlcm5hbWU6cGFzc3dvcmQ="),
            ),
            ("\"0123456\".substring(1,2)", json!("1")),
            ("\"7\".math(\"MULTIPLY\",\"6\")", json!(42)),
            ("\"toto\".md5()", json!("f71dbe52628a3f83a77ab494817525c6")),
            (
                "\"0\".formatDate(\"TIMESTAMP\",\"ISO_8601\")",
                json!("1970-01-01T00:00:00.000Z"),
            ),
        ] {
            assert_eq!(eval.evaluate(expression).unwrap(), expected, "{expression}");
        }
        assert!(eval.evaluate("\"1\".math(\"DIVIDE\",0)").is_err());
        assert_eq!(
            select_json(&json!({"a":[1,2,3]}), "$.a[?(@>1)]").unwrap(),
            vec![json!(2), json!(3)]
        );
        assert_eq!(
            select_xml("<r><x a=\"1\">hi</x><x>bye</x></r>", "//x/text()").unwrap(),
            json!(["hi", "bye"])
        );
    }
    #[test]
    fn request_response_references() {
        let mut eval = Evaluation::default();
        let request = Request::default();
        let response = Response {
            status: 201,
            body: br#"{"id":42}"#.to_vec(),
            ..Response::default()
        };
        eval.insert(
            vec!["Project".into(), "Create".into()],
            &request,
            Some(&response),
        );
        assert_eq!(
            eval.expand("/items/${\"Project\".\"Create\".\"response\".\"body\".\"id\"}")
                .unwrap(),
            "/items/42"
        );
        assert!(
            eval.evaluate("\"Create\".\"response\".\"body\".\"missing\"")
                .is_err()
        );
    }
    #[test]
    fn complete_function_families_and_unicode() {
        let eval = Evaluation::default();
        for (expression, expected) in [
            (
                r#""test".hmac("sha256","secret","Base64")"#,
                json!("Aymga2LNFrM+tnkr6MYLFY2Jou46h2/Omogeu0iMCRQ="),
            ),
            (
                r#""toto".sha("SHA1","Hex")"#,
                json!("0b9c2625dc21ef05f6ad4ddf47c5f203837aa32c"),
            ),
            (r#""\u4e2d\u6587\ud83d\ude00".length()"#, json!(4)),
            (r#""AbC".upper()"#, json!("ABC")),
            (r#""AbC".lower()"#, json!("abc")),
            (
                r#""2020-05-06T13:43:22.248Z".formatDate("ISO_8601","TIMESTAMP")"#,
                json!(1588772602248_i64),
            ),
            (r#"0.addTime("DAY",1)"#, json!(86400000)),
            (r#""x".string("'")"#, json!("'x'")),
            (r#""{\"x\":[1,2]}".jsonPath("$.x[0]")"#, json!(1)),
        ] {
            assert_eq!(eval.evaluate(expression).unwrap(), expected, "{expression}");
        }
        assert_eq!(eval.expand("${1.5.math(\"MULTIPLY\",2)}").unwrap(), "3");
        assert!(uuid::Uuid::parse_str(&display(&eval.evaluate("uuid()").unwrap())).is_ok());
        assert!(eval.evaluate("timestamp()").unwrap().as_i64().unwrap() > 0);
        assert!(eval.evaluate("random(1)").unwrap() == json!(0));
        assert!(eval.evaluate("random(0.5)").is_err());
        assert_eq!(
            display(&eval.evaluate("randomString(8,false,false,true)").unwrap()).len(),
            8
        );
        assert!(eval.evaluate("unknown()").is_err());
        assert!(eval.expand("${missing.path}").is_err());
    }
    #[test]
    fn duplicate_repository_paths_cannot_silently_select_a_request() {
        let api = SavedApi {
            requests: vec![Request::default(), Request::default()],
            ..SavedApi::default()
        };
        let evaluation = Evaluation::new(&api, &BTreeMap::new());
        assert!(
            evaluation
                .evaluate(r#""新建请求"."request"."uri""#)
                .is_err()
        );
    }
}
