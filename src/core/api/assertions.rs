use super::{Field, Response, expand_variables};
use anyhow::{Context, Result, bail, ensure};
use jsonpath_rust::JsonPath;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::OnceCell;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    #[default]
    Status,
    StatusText,
    Header,
    Body,
    BodyLength,
    Duration,
    JsonPath,
    XPath,
}
impl Target {
    pub const ALL: [Self; 8] = [
        Self::Status,
        Self::StatusText,
        Self::Header,
        Self::Body,
        Self::BodyLength,
        Self::Duration,
        Self::JsonPath,
        Self::XPath,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Status => "状态码",
            Self::StatusText => "状态文本",
            Self::Header => "响应头",
            Self::Body => "正文",
            Self::BodyLength => "正文长度",
            Self::Duration => "耗时 (ms)",
            Self::JsonPath => "JSONPath",
            Self::XPath => "XPath",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operator {
    #[default]
    Equal,
    NotEqual,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
    Exists,
    NotExists,
    LengthEqual,
    LengthGreaterEqual,
    LengthLessEqual,
    Contains,
    NotContains,
    Matches,
}
impl Operator {
    pub fn talend(self) -> &'static str {
        match self {
            Self::Equal => "Equals",
            Self::NotEqual => "DoesNotEqual",
            Self::Greater => "Greater",
            Self::GreaterEqual => "GreateOrEqual",
            Self::Less => "Less",
            Self::LessEqual => "LessOrEqual",
            Self::Exists => "Exists",
            Self::NotExists => "DoesNotExist",
            Self::LengthEqual => "LengthEqual",
            Self::LengthGreaterEqual => "LengthGreaterThanOrEqual",
            Self::LengthLessEqual => "LengthLessThanOrEqual",
            Self::Contains => "Contains",
            Self::NotContains => "DoesNotContain",
            Self::Matches => "Matches",
        }
    }
    pub const ALL: [Self; 14] = [
        Self::Equal,
        Self::NotEqual,
        Self::Greater,
        Self::GreaterEqual,
        Self::Less,
        Self::LessEqual,
        Self::Exists,
        Self::NotExists,
        Self::LengthEqual,
        Self::LengthGreaterEqual,
        Self::LengthLessEqual,
        Self::Contains,
        Self::NotContains,
        Self::Matches,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Equal => "等于",
            Self::NotEqual => "不等于",
            Self::Greater => "大于",
            Self::GreaterEqual => "大于等于",
            Self::Less => "小于",
            Self::LessEqual => "小于等于",
            Self::Exists => "存在",
            Self::NotExists => "不存在",
            Self::LengthEqual => "长度等于",
            Self::LengthGreaterEqual => "长度大于等于",
            Self::LengthLessEqual => "长度小于等于",
            Self::Contains => "包含",
            Self::NotContains => "不包含",
            Self::Matches => "正则匹配",
        }
    }
}
pub fn from_talend(value: &Value) -> Result<Assertion> {
    let subject = value["subject"].as_str().context("断言缺少 subject")?;
    let path = value["path"].as_str().unwrap_or_default();
    let (target, selector) = match subject {
        "ResponseStatus" => (
            if path == "message" {
                Target::StatusText
            } else {
                ensure!(path == "code", "未知状态断言路径");
                Target::Status
            },
            String::new(),
        ),
        "ResponseHeader" => (Target::Header, path.into()),
        "ResponseJsonBody" => (Target::JsonPath, path.into()),
        "ResponseXmlBody" => (Target::XPath, path.into()),
        "ResponseBody" => (
            match path {
                "length" => Target::BodyLength,
                "content" => Target::Body,
                _ => bail!("未知正文断言路径"),
            },
            String::new(),
        ),
        "Response" => {
            ensure!(path == "latency", "未知响应断言路径");
            (Target::Duration, String::new())
        }
        _ => bail!("未知 Talend 断言目标"),
    };
    let comparison = value["comparison"]
        .as_str()
        .context("断言缺少 comparison")?;
    let operator = Operator::ALL
        .into_iter()
        .find(|op| op.talend() == comparison)
        .context("未知 Talend 断言运算符")?;
    Ok(Assertion {
        target,
        selector,
        operator,
        expected: value["value"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| value["value"].to_string()),
        enabled: value["enabled"].as_bool().unwrap_or(true),
    })
}
pub fn to_talend(value: &Assertion) -> Value {
    let (subject, path) = match value.target {
        Target::Status => ("ResponseStatus", "code"),
        Target::StatusText => ("ResponseStatus", "message"),
        Target::Header => ("ResponseHeader", value.selector.as_str()),
        Target::JsonPath => ("ResponseJsonBody", value.selector.as_str()),
        Target::XPath => ("ResponseXmlBody", value.selector.as_str()),
        Target::Body => ("ResponseBody", "content"),
        Target::BodyLength => ("ResponseBody", "length"),
        Target::Duration => ("Response", "latency"),
    };
    json!({"subject":subject,"path":path,"comparison":value.operator.talend(),"value":value.expected,"enabled":value.enabled})
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assertion {
    pub target: Target,
    pub selector: String,
    pub operator: Operator,
    pub expected: String,
    pub enabled: bool,
}
impl Default for Assertion {
    fn default() -> Self {
        Self {
            target: Target::Status,
            selector: String::new(),
            operator: Operator::Equal,
            expected: "200".into(),
            enabled: true,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub passed: bool,
    pub actual: Value,
    pub expected: String,
    pub message: String,
}
pub fn evaluate(assertion: &Assertion, response: &Response, variables: &[Field]) -> Verdict {
    evaluate_with(assertion, &ResponseValues::new(response), variables)
}

struct ResponseValues<'a> {
    response: &'a Response,
    text: OnceCell<String>,
    json: OnceCell<Result<Value>>,
    xml: OnceCell<Result<sxd_document::Package>>,
}

impl<'a> ResponseValues<'a> {
    fn new(response: &'a Response) -> Self {
        Self {
            response,
            text: OnceCell::new(),
            json: OnceCell::new(),
            xml: OnceCell::new(),
        }
    }

    fn text(&self) -> &str {
        self.text.get_or_init(|| self.response.text())
    }

    fn json(&self) -> Result<&Value> {
        self.json
            .get_or_init(|| serde_json::from_str(self.text()).context("响应不是合法 JSON"))
            .as_ref()
            .map_err(|error| anyhow::anyhow!("{error:#}"))
    }

    fn xml(&self) -> Result<&sxd_document::Package> {
        self.xml
            .get_or_init(|| parse_xml(self.text()))
            .as_ref()
            .map_err(|error| anyhow::anyhow!("{error:#}"))
    }
}

fn evaluate_with(
    assertion: &Assertion,
    values: &ResponseValues<'_>,
    variables: &[Field],
) -> Verdict {
    let response = values.response;
    let result = (|| -> Result<(bool, Value, String)> {
        let expected = expand_variables(&assertion.expected, variables)?;
        let value = match assertion.target {
            Target::Status => Some(json!(response.status)),
            Target::StatusText => Some(response.status_text.clone().into()),
            Target::Body => Some(values.text().into()),
            Target::BodyLength => Some(json!(response.body.len())),
            Target::Duration => Some(json!(response.duration_ms)),
            Target::Header => {
                let values: Vec<_> = response
                    .headers
                    .iter()
                    .filter(|(k, _)| k.eq_ignore_ascii_case(&assertion.selector))
                    .map(|(_, v)| Value::String(v.clone()))
                    .collect();
                if matches!(
                    assertion.operator,
                    Operator::LengthEqual
                        | Operator::LengthGreaterEqual
                        | Operator::LengthLessEqual
                ) && !values.is_empty()
                {
                    Some(Value::Array(
                        values
                            .iter()
                            .flat_map(|v| {
                                v.as_str()
                                    .unwrap_or_default()
                                    .split(',')
                                    .map(|s| Value::String(s.trim().into()))
                            })
                            .collect(),
                    ))
                } else {
                    match values.len() {
                        0 => None,
                        1 => values.first().cloned(),
                        _ => Some(values.into()),
                    }
                }
            }
            Target::JsonPath => {
                let mut values = select_json(values.json()?, &assertion.selector)?;
                match values.len() {
                    0 => None,
                    1 => Some(values.remove(0)),
                    _ => Some(values.into()),
                }
            }
            Target::XPath => {
                let value = select_xml(values.xml()?, &assertion.selector)?;
                if value.as_array().is_some_and(Vec::is_empty) {
                    None
                } else {
                    Some(value)
                }
            }
        };
        let comparison_expected = if assertion.target == Target::XPath
            && value.as_ref().is_some_and(Value::is_array)
            && !matches!(
                assertion.operator,
                Operator::LengthEqual
                    | Operator::LengthGreaterEqual
                    | Operator::LengthLessEqual
                    | Operator::Exists
                    | Operator::NotExists
                    | Operator::Matches
            ) {
            xml_expected(&expected)?
        } else {
            expected.clone()
        };
        let passed = compare(value.as_ref(), assertion.operator, &comparison_expected)?;
        Ok((passed, value.unwrap_or(Value::Null), expected))
    })();
    match result {
        Ok((passed, actual, expected)) => Verdict {
            passed,
            actual,
            expected,
            message: if passed {
                "通过".into()
            } else {
                "实际值与预期不符".into()
            },
        },
        Err(error) => Verdict {
            passed: false,
            actual: Value::Null,
            expected: assertion.expected.clone(),
            message: format!("{error:#}"),
        },
    }
}
pub fn evaluate_all(
    assertions: &[Assertion],
    response: &Response,
    variables: &[Field],
) -> Vec<Verdict> {
    evaluate_all_while(assertions, response, variables, || true).expect("评估未取消")
}

pub fn evaluate_all_while(
    assertions: &[Assertion],
    response: &Response,
    variables: &[Field],
    mut active: impl FnMut() -> bool,
) -> Option<Vec<Verdict>> {
    let values = ResponseValues::new(response);
    let mut verdicts = Vec::new();
    for assertion in assertions.iter().filter(|assertion| assertion.enabled) {
        if !active() {
            return None;
        }
        verdicts.push(evaluate_with(assertion, &values, variables));
    }
    active().then_some(verdicts)
}
fn len(value: &Value) -> Result<usize> {
    match value {
        Value::String(s) => Ok(s.encode_utf16().count()),
        Value::Array(a) => Ok(a.len()),
        Value::Object(o) => Ok(o.len()),
        _ => bail!("此类型不支持长度运算"),
    }
}
fn compare_numbers(a: &serde_json::Number, b: &serde_json::Number) -> Result<std::cmp::Ordering> {
    fn parts(number: &serde_json::Number) -> Result<(bool, String, i64)> {
        let source = number.to_string();
        let negative = source.starts_with('-');
        let source = source.trim_start_matches('-');
        let (mantissa, exponent) = source.split_once(['e', 'E']).unwrap_or((source, "0"));
        let exponent = exponent.parse::<i64>().context("数值指数超出可比较范围")?;
        let fraction = mantissa
            .split_once('.')
            .map(|(_, fraction)| fraction.len())
            .unwrap_or(0);
        let digits = mantissa
            .replace('.', "")
            .trim_start_matches('0')
            .to_string();
        let scale = exponent
            .checked_sub(fraction as i64)
            .context("数值指数超出可比较范围")?;
        Ok((negative && !digits.is_empty(), digits, scale))
    }
    let (an, ad, ae) = parts(a)?;
    let (bn, bd, be) = parts(b)?;
    use std::cmp::Ordering::*;
    if ad.is_empty() {
        return Ok(if bd.is_empty() {
            Equal
        } else if bn {
            Greater
        } else {
            Less
        });
    }
    if bd.is_empty() {
        return Ok(if an { Less } else { Greater });
    }
    if an != bn {
        return Ok(if an { Less } else { Greater });
    }
    let ao = ae
        .checked_add(ad.len() as i64)
        .context("数值指数超出可比较范围")?;
    let bo = be
        .checked_add(bd.len() as i64)
        .context("数值指数超出可比较范围")?;
    let mut order = ao.cmp(&bo);
    if order == Equal {
        let length = ad.len().max(bd.len());
        order = ad
            .bytes()
            .chain(std::iter::repeat(b'0'))
            .take(length)
            .cmp(bd.bytes().chain(std::iter::repeat(b'0')).take(length));
    }
    Ok(if an { order.reverse() } else { order })
}
fn equal(a: &Value, b: &Value) -> Result<bool> {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => Ok(compare_numbers(a, b)?.is_eq()),
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Ok(false);
            }
            for (a, b) in a.iter().zip(b) {
                if !equal(a, b)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Value::Object(a), Value::Object(b)) => {
            if a.len() != b.len() {
                return Ok(false);
            }
            for (key, a) in a {
                let Some(b) = b.get(key) else {
                    return Ok(false);
                };
                if !equal(a, b)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(a == b),
    }
}
pub fn compare(value: Option<&Value>, op: Operator, expected: &str) -> Result<bool> {
    if op == Operator::Exists {
        return Ok(value.is_some());
    }
    if op == Operator::NotExists {
        return Ok(value.is_none());
    }
    let value = value.context("目标不存在")?;
    let parsed = serde_json::from_str(expected).unwrap_or_else(|_| Value::String(expected.into()));
    let expected_value = if value.is_string() {
        Value::String(expected.into())
    } else {
        parsed
    };
    let result = match op {
        Operator::Equal => equal(value, &expected_value)?,
        Operator::NotEqual => !equal(value, &expected_value)?,
        Operator::Greater | Operator::GreaterEqual | Operator::Less | Operator::LessEqual => {
            let ordering = match (value, &expected_value) {
                (Value::Number(a), Value::Number(b)) => Some(compare_numbers(a, b)?),
                (Value::String(a), Value::String(b)) => Some(
                    if chrono::DateTime::parse_from_rfc3339(a).is_ok()
                        && chrono::DateTime::parse_from_rfc3339(b).is_ok()
                    {
                        a.cmp(b)
                    } else {
                        a.encode_utf16().count().cmp(&b.encode_utf16().count())
                    },
                ),
                (Value::Null, _) | (_, Value::Null) => bail!("null 不支持比较"),
                _ => Some(value.to_string().cmp(&expected_value.to_string())),
            }
            .context("数值无法比较")?;
            match op {
                Operator::Greater => ordering.is_gt(),
                Operator::GreaterEqual => !ordering.is_lt(),
                Operator::Less => ordering.is_lt(),
                _ => !ordering.is_gt(),
            }
        }
        Operator::LengthEqual | Operator::LengthGreaterEqual | Operator::LengthLessEqual => {
            let actual = len(value)?;
            let expected = expected.parse::<usize>().context("预期长度应为非负整数")?;
            match op {
                Operator::LengthEqual => actual == expected,
                Operator::LengthGreaterEqual => actual >= expected,
                _ => actual <= expected,
            }
        }
        Operator::Contains | Operator::NotContains => {
            let contains = match value {
                Value::String(text) => text.contains(expected),
                Value::Array(values) => {
                    let items = serde_json::from_str::<Vec<Value>>(expected)
                        .or_else(|_| serde_json::from_str(&format!("[{expected}]")))
                        .context("预期内容应为 JSON 数组或逗号分隔的 JSON 值")?;
                    let mut all = true;
                    for expected in items {
                        let mut found = false;
                        for value in values {
                            if equal(&expected, value)? {
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            all = false;
                            break;
                        }
                    }
                    all
                }
                Value::Object(map) => {
                    let items = serde_json::from_str::<Vec<String>>(expected)
                        .or_else(|_| serde_json::from_str(&format!("[{expected}]")))
                        .context("预期内容应为键名数组")?;
                    items.iter().all(|key| map.contains_key(key))
                }
                _ => bail!("此类型不支持包含运算"),
            };
            if op == Operator::Contains {
                contains
            } else {
                !contains
            }
        }
        Operator::Matches => {
            let (pattern, flags) = if expected.starts_with('/') {
                let end = expected
                    .rfind('/')
                    .filter(|&i| i > 0)
                    .context("正则缺少结束斜杠")?;
                (&expected[1..end], &expected[end + 1..])
            } else {
                (expected, "")
            };
            ensure!(
                flags.chars().all(|c| "gimsuy".contains(c)),
                "正则包含不支持的标志"
            );
            regress::Regex::with_flags(pattern, flags)
                .context("正则语法无效")?
                .find(&display(value))
                .is_some()
        }
        Operator::Exists | Operator::NotExists => unreachable!(),
    };
    Ok(result)
}

pub fn display(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        _ => value.to_string(),
    }
}
fn select_json(value: &Value, path: &str) -> Result<Vec<Value>> {
    value
        .query(path)
        .map_err(|e| anyhow::anyhow!("JSONPath 无效：{e}"))
        .map(|items| items.into_iter().cloned().collect())
}
fn parse_xml(text: &str) -> Result<sxd_document::Package> {
    sxd_document::parser::parse(text).context("XML 解析失败")
}

fn select_xml(package: &sxd_document::Package, path: &str) -> Result<Value> {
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
        sxd_xpath::Value::Number(v) => {
            ensure!(v.is_finite(), "XPath 数值结果无效");
            serde_json::from_str(ryu_js::Buffer::new().format(v))
                .context("XPath 数值结果无法表示")?
        }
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
fn xml_expected(text: &str) -> Result<String> {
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
        let package = parse_xml(&format!("<__devkit>{body}</__devkit>"))?;
        return Ok(select_xml(&package, "/__devkit/*")?.to_string());
    }
    if let Ok(Value::Array(values)) = serde_json::from_str::<Value>(trimmed) {
        return Ok(Value::Array(
            values
                .into_iter()
                .map(|value| {
                    if let Some(s) = value.as_str().filter(|s| s.starts_with('<')) {
                        parse_xml(s)
                            .and_then(|package| select_xml(&package, "/*"))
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_assertions_match_single_results_for_namespaces_errors_and_cancellation() {
        let response = Response {
            body: br#"<p:items xmlns:p="urn:test"><p:id>42</p:id></p:items>"#
                .as_slice()
                .into(),
            ..Response::default()
        };
        let rules = [
            Assertion {
                target: Target::XPath,
                selector: "string(/p:items/p:id)".into(),
                expected: "42".into(),
                ..Assertion::default()
            },
            Assertion {
                target: Target::XPath,
                selector: "count(/p:items/p:id)".into(),
                expected: "1".into(),
                ..Assertion::default()
            },
            Assertion {
                target: Target::JsonPath,
                selector: "$.id".into(),
                ..Assertion::default()
            },
        ];
        let verdicts = evaluate_all(&rules, &response, &[]);
        assert_eq!(
            verdicts,
            rules
                .iter()
                .map(|rule| evaluate(rule, &response, &[]))
                .collect::<Vec<_>>()
        );
        assert!(verdicts[..2].iter().all(|verdict| verdict.passed));
        assert!(verdicts[2].message.contains("响应不是合法 JSON"));
        let mut checks = 0;
        assert!(
            evaluate_all_while(&rules, &response, &[], || {
                checks += 1;
                checks < 2
            })
            .is_none()
        );
        assert_eq!(checks, 2);
    }
    #[test]
    fn operators_and_target_errors_are_not_success() {
        assert!(compare(Some(&json!([1, 2, 3])), Operator::Contains, "[1,3]").unwrap());
        assert!(compare(Some(&json!({"a":1})), Operator::Contains, "\"a\"").unwrap());
        assert!(compare(Some(&json!("Abba")), Operator::Matches, "/^(a)(b)\\2\\1$/i").unwrap());
        assert!(compare(Some(&json!("你好")), Operator::LengthEqual, "2").unwrap());
        assert!(compare(None, Operator::NotExists, "").unwrap());
        assert!(compare(None, Operator::Equal, "null").is_err());
        let response = Response {
            status: 200,
            body: br#"{"items":[{"id":1},{"id":2}]}"#.as_slice().into(),
            ..Response::default()
        };
        let mut a = Assertion {
            target: Target::JsonPath,
            selector: "$.items[*].id".into(),
            expected: "[1,2]".into(),
            ..Assertion::default()
        };
        assert!(evaluate(&a, &response, &[]).passed);
        a.selector = "invalid[".into();
        assert!(!evaluate(&a, &response, &[]).passed);
        a.target = Target::XPath;
        assert!(!evaluate(&a, &response, &[]).passed);
    }
    #[test]
    fn talend_wire_values_and_xml_nodes() {
        for target in Target::ALL {
            for operator in Operator::ALL {
                let a = Assertion {
                    target,
                    operator,
                    selector: "//x".into(),
                    ..Assertion::default()
                };
                let b = from_talend(&to_talend(&a)).unwrap();
                assert_eq!(a.target, b.target);
                assert_eq!(a.operator, b.operator);
            }
        }
        let response = Response {
            status: 200,
            headers: vec![("X-Values".into(), "a, b".into())],
            body: br#"<r><x a="1">one</x><x a="2">two</x></r>"#.as_slice().into(),
            ..Response::default()
        };
        let mut a = Assertion {
            target: Target::XPath,
            selector: "//x".into(),
            operator: Operator::Contains,
            expected: "[<x a=\"2\">two</x>]".into(),
            ..Assertion::default()
        };
        assert!(evaluate(&a, &response, &[]).passed);
        a.expected = "[<x a=\"3\">two</x>]".into();
        assert!(!evaluate(&a, &response, &[]).passed);
        a.target = Target::Header;
        a.selector = "x-values".into();
        a.operator = Operator::LengthEqual;
        a.expected = "2".into();
        assert!(evaluate(&a, &response, &[]).passed);
    }
    #[test]
    fn numeric_assertions_keep_large_values_distinct() {
        let value: Value = serde_json::from_str("9007199254740993").unwrap();
        assert!(compare(Some(&value), Operator::Greater, "9007199254740992").unwrap());
        assert!(!compare(Some(&value), Operator::Equal, "9007199254740992").unwrap());
        for (a, b) in [("1.00", "1e0"), ("0", "-0.0"), ("[1,2.0]", "[1.0,2]")] {
            let actual = serde_json::from_str(a).unwrap();
            assert!(compare(Some(&actual), Operator::Equal, b).unwrap());
        }
        let negative: Value = serde_json::from_str("-1e400").unwrap();
        assert!(compare(Some(&negative), Operator::Less, "-2e399").unwrap());
        assert!(compare(Some(&serde_json::json!(0)), Operator::Less, "0.1").unwrap());
    }
}
