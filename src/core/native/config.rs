use super::json::{self, stringify};
use crate::engine::{Output, Request};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};

const UNSAFE: [&str; 3] = ["__proto__", "prototype", "constructor"];
pub fn execute(r: &Request) -> Result<Output> {
    ensure!(!r.input.trim().is_empty(), "请先输入需要转换的内容");
    let value = match r.option("from") {
        "json" => json::parse(&r.input).context("JSON 格式无效")?,
        "yaml" | "" => {
            let y: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(&r.input).context("YAML 格式无效")?;
            from_yaml(y)?
        }
        "toml" => {
            let v: toml::Value = toml::from_str(&r.input).context("TOML 格式无效")?;
            from_toml(v, "根节点")?
        }
        "xml" => from_xml(&r.input)?,
        "properties" => from_properties(&r.input)?,
        f => bail!("不支持的配置格式：{f}"),
    };
    let width = r.option("indent").parse::<usize>().unwrap_or(2).min(10);
    let text = match r.option("to") {
        "json" | "" => stringify(&value, &" ".repeat(width)),
        "yaml" => to_yaml(&value, width.max(1))?,
        "toml" => {
            ensure!(
                value.is_object(),
                "TOML 根节点必须是键值对象，不能是数组、标量或 null"
            );
            validate_toml(&value, "")?;
            toml::to_string_pretty(&value)
                .context("无法生成 TOML")?
                .trim_end()
                .into()
        }
        "xml" => to_xml(&value, width)?,
        "properties" => to_properties(&value)?,
        f => bail!("不支持的配置格式：{f}"),
    };
    Ok(Output::text(text))
}
fn from_yaml(v: serde_yaml_ng::Value) -> Result<Value> {
    use serde_yaml_ng::Value as Y;
    Ok(match v {
        Y::Sequence(a) => Value::Array(a.into_iter().map(from_yaml).collect::<Result<_>>()?),
        Y::Mapping(m) => {
            let mut o = Map::new();
            for (k, v) in m {
                let key = match k {
                    Y::String(s) => s,
                    _ => json::js_string(&from_yaml(k)?),
                };
                if key == "<<" {
                    let merged = from_yaml(v)?;
                    let maps = if let Some(a) = merged.as_array() {
                        a.clone()
                    } else {
                        vec![merged]
                    };
                    for map in maps {
                        let map = map.as_object().context("YAML 合并来源必须是映射")?;
                        for (k, v) in map {
                            o.entry(k.clone()).or_insert_with(|| v.clone());
                        }
                    }
                } else {
                    o.insert(key, from_yaml(v)?);
                }
            }
            Value::Object(o)
        }
        Y::Tagged(v) => from_yaml(v.value)?,
        _ => serde_json::to_value(v).context("YAML 含有无法转换的值")?,
    })
}
fn to_yaml(v: &Value, width: usize) -> Result<String> {
    fn scalar(v: &Value) -> Result<String> {
        if v.is_string() {
            Ok(serde_yaml_ng::to_string(v)?.trim_end().into())
        } else {
            Ok(stringify(v, ""))
        }
    }
    fn lines(v: &Value, width: usize) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let padding = " ".repeat(width);
        match v {
            Value::Object(o) if !o.is_empty() => {
                for (k, v) in o {
                    let key = if k.contains(['\n', '\r']) {
                        serde_json::to_string(k)?
                    } else {
                        scalar(&Value::String(k.clone()))?
                    };
                    if v.as_object().is_some_and(|v| !v.is_empty())
                        || v.as_array().is_some_and(|v| !v.is_empty())
                    {
                        out.push(format!("{key}:"));
                        out.extend(
                            lines(v, width)?
                                .into_iter()
                                .map(|line| format!("{padding}{line}")),
                        );
                    } else {
                        let s = scalar(v)?;
                        let mut ls = s.lines();
                        out.push(format!("{key}: {}", ls.next().unwrap_or("")));
                        out.extend(ls.map(|s| format!("{padding}{s}")));
                    }
                }
            }
            Value::Array(a) if !a.is_empty() => {
                for v in a {
                    let children = lines(v, width)?;
                    let mut children = children.into_iter();
                    out.push(format!("- {}", children.next().unwrap_or_default()));
                    out.extend(children.map(|s| format!("  {s}")));
                }
            }
            _ => out.extend(scalar(v)?.lines().map(str::to_string)),
        }
        Ok(out)
    }
    Ok(lines(v, width)?.join("\n"))
}
fn from_toml(v: toml::Value, path: &str) -> Result<Value> {
    Ok(match v {
        toml::Value::String(s) => s.into(),
        toml::Value::Boolean(b) => b.into(),
        toml::Value::Integer(n) => {
            ensure!(
                n.unsigned_abs() <= 9007199254740991,
                "{path} 的整数超出 JavaScript 安全范围"
            );
            n.into()
        }
        toml::Value::Float(f) => {
            ensure!(f.is_finite(), "{path} 的非有限浮点数无法安全转换");
            json::parse(ryu_js::Buffer::new().format(f))?
        }
        toml::Value::Datetime(d) => {
            let mut s = d.date.map(|d| d.to_string()).unwrap_or_default();
            if let Some(t) = d.time {
                if d.date.is_some() {
                    s.push('T');
                }
                s.push_str(&format!(
                    "{:02}:{:02}:{:02}.{:03}",
                    t.hour,
                    t.minute,
                    t.second.unwrap_or(0),
                    t.nanosecond.unwrap_or(0) / 1_000_000
                ));
            }
            if let Some(offset) = d.offset {
                s.push_str(&offset.to_string());
            }
            s.into()
        }
        toml::Value::Array(a) => Value::Array(
            a.into_iter()
                .enumerate()
                .map(|(i, v)| from_toml(v, &format!("{path}[{i}]")))
                .collect::<Result<_>>()?,
        ),
        toml::Value::Table(t) => {
            let mut o = Map::new();
            for (k, v) in t {
                ensure!(!UNSAFE.contains(&k.as_str()), "{path} 包含不安全字段：{k}");
                let next = if path == "根节点" {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                o.insert(k, from_toml(v, &next)?);
            }
            Value::Object(o)
        }
    })
}
fn validate_toml(v: &Value, path: &str) -> Result<()> {
    match v {
        Value::Null => bail!("TOML 不支持 null：{path}"),
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                validate_toml(v, &format!("{path}[{i}]"))?
            }
        }
        Value::Object(o) => {
            for (k, v) in o {
                ensure!(!UNSAFE.contains(&k.as_str()), "对象包含不安全字段：{k}");
                validate_toml(
                    v,
                    &if path.is_empty() {
                        k.clone()
                    } else {
                        format!("{path}.{k}")
                    },
                )?
            }
        }
        _ => {}
    }
    Ok(())
}
fn unescape(s: &str) -> Result<String> {
    let chars: Vec<_> = s.encode_utf16().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c != 92 {
            out.push(c);
            continue;
        }
        if i == chars.len() {
            out.push(92);
            break;
        }
        let c = chars[i];
        i += 1;
        out.push(match c {
            116 => 9,
            110 => 10,
            114 => 13,
            102 => 12,
            117 => {
                ensure!(i + 4 <= chars.len(), "Properties Unicode 转义无效");
                let hex = String::from_utf16_lossy(&chars[i..i + 4]);
                let n = u16::from_str_radix(&hex, 16).context("Properties Unicode 转义无效")?;
                i += 4;
                n
            }
            _ => c,
        });
    }
    String::from_utf16(&out).context("Properties Unicode 转义不是有效文本")
}
fn property_value(s: &str) -> Result<Value> {
    if s.starts_with('"') && s.ends_with('"') {
        if let Ok(v) = json::parse(s) {
            if v.is_string() {
                return Ok(v);
            }
        }
    }
    let v = unescape(s)?;
    match v.as_str() {
        "true" => Ok(true.into()),
        "false" => Ok(false.into()),
        "null" => Ok(Value::Null),
        "[]" => Ok(Value::Array(vec![])),
        "{}" => Ok(Value::Object(Map::new())),
        _ => {
            if regex::Regex::new(r"^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?$")
                .unwrap()
                .is_match(&v)
            {
                json::parse(&v)
            } else {
                Ok(v.into())
            }
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Segment {
    Key(String),
    Index(usize),
}
fn property_path(s: &str) -> Result<Vec<Segment>> {
    let mut parts = Vec::new();
    let mut key = String::new();
    let mut chars = s.chars().peekable();
    fn push(parts: &mut Vec<Segment>, key: &mut String) -> Result<()> {
        ensure!(!key.is_empty(), "Properties 层级路径无效");
        ensure!(
            !UNSAFE.contains(&key.as_str()),
            "Properties 路径包含不安全字段：{key}"
        );
        parts.push(Segment::Key(std::mem::take(key)));
        Ok(())
    }
    while let Some(c) = chars.next() {
        match c {
            '.' => push(&mut parts, &mut key)?,
            '[' => {
                if !key.is_empty() {
                    push(&mut parts, &mut key)?;
                }
                let mut n = String::new();
                let mut closed = false;
                for c in chars.by_ref() {
                    if c == ']' {
                        closed = true;
                        break;
                    }
                    n.push(c);
                }
                ensure!(closed, "Properties 数组路径缺少 ]：{s}");
                ensure!(
                    !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()),
                    "Properties 数组下标无效：{s}"
                );
                let n = n.parse::<usize>().context("Properties 数组下标过大")?;
                ensure!(n <= 1_000_000, "Properties 数组下标过大");
                parts.push(Segment::Index(n));
                if chars.peek() == Some(&'.') {
                    chars.next();
                }
            }
            _ => key.push(c),
        }
    }
    if !key.is_empty() {
        push(&mut parts, &mut key)?;
    }
    ensure!(!parts.is_empty(), "Properties 键不能为空");
    Ok(parts)
}
fn container(next: &Segment) -> Value {
    match next {
        Segment::Key(_) => Value::Object(Map::new()),
        Segment::Index(_) => Value::Array(vec![]),
    }
}
fn set_path(root: &mut Value, path: &[Segment], value: Value, key: &str) -> Result<()> {
    let Some((first, rest)) = path.split_first() else {
        return Ok(());
    };
    match first {
        Segment::Key(k) => {
            let o = root
                .as_object_mut()
                .with_context(|| format!("Properties 路径类型冲突：{key}"))?;
            if rest.is_empty() {
                ensure!(!o.contains_key(k), "Properties 键重复：{key}");
                o.insert(k.clone(), value);
            } else {
                let v = o.entry(k.clone()).or_insert_with(|| container(&rest[0]));
                set_path(v, rest, value, key)?;
            }
        }
        Segment::Index(i) => {
            let a = root
                .as_array_mut()
                .with_context(|| format!("Properties 路径类型冲突：{key}"))?;
            if a.len() <= *i {
                a.resize(i + 1, Value::Null);
            }
            if rest.is_empty() {
                ensure!(a[*i].is_null(), "Properties 键重复：{key}");
                a[*i] = value;
            } else {
                if a[*i].is_null() {
                    a[*i] = container(&rest[0]);
                }
                set_path(&mut a[*i], rest, value, key)?;
            }
        }
    }
    Ok(())
}
fn from_properties(source: &str) -> Result<Value> {
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let mut logical = Vec::new();
    let mut current = String::new();
    for line in normalized.split('\n') {
        current.push_str(if current.is_empty() {
            line
        } else {
            line.trim_start()
        });
        if current.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1 {
            current.pop();
        } else {
            logical.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        logical.push(current);
    }
    let mut root = None;
    let mut assigned = std::collections::HashSet::new();
    let mut nulls = Vec::<Vec<Segment>>::new();
    for line in logical {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with(['#', '!']) {
            continue;
        }
        let mut escaped = false;
        let mut separator = None;
        for (i, c) in line.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if c == '\\' {
                escaped = true;
                continue;
            }
            if c == '=' || c == ':' || c.is_whitespace() {
                separator = Some((i, c));
                break;
            }
        }
        let (k, raw) = if let Some((i, c)) = separator {
            let mut rest = &line[i + c.len_utf8()..];
            if c.is_whitespace() {
                rest = rest.trim_start();
                rest = rest.strip_prefix(['=', ':']).unwrap_or(rest);
            }
            (&line[..i], rest.trim_start())
        } else {
            (line, "")
        };
        let key = unescape(k)?;
        let path = property_path(&key)?;
        let value = property_value(raw)?;
        ensure!(assigned.insert(path.clone()), "Properties 键重复：{key}");
        ensure!(
            !nulls.iter().any(|p| path.starts_with(p)),
            "Properties 路径类型冲突：{key}"
        );
        if value.is_null() {
            nulls.push(path.clone());
        }
        let root = root.get_or_insert_with(|| container(&path[0]));
        set_path(root, &path, value, &key)?;
    }
    Ok(root.unwrap_or_else(|| Value::Object(Map::new())))
}
fn escape_key(k: &str) -> String {
    let mut s = k
        .replace('\\', "\\\\")
        .replace(' ', "\\ ")
        .replace('=', "\\=")
        .replace(':', "\\:");
    if s.starts_with(['#', '!']) {
        s.insert(0, '\\');
    }
    s
}
fn to_properties(value: &Value) -> Result<String> {
    fn walk(v: &Value, path: String, out: &mut Vec<(String, Value)>) -> Result<()> {
        match v {
            Value::Array(a) if !a.is_empty() => {
                for (i, v) in a.iter().enumerate() {
                    walk(v, format!("{path}[{i}]"), out)?
                }
            }
            Value::Object(o) if !o.is_empty() => {
                for (k, v) in o {
                    ensure!(!UNSAFE.contains(&k.as_str()), "对象包含不安全字段：{k}");
                    walk(
                        v,
                        if path.is_empty() {
                            escape_key(k)
                        } else {
                            format!("{path}.{}", escape_key(k))
                        },
                        out,
                    )?
                }
            }
            _ => out.push((
                if path.is_empty() {
                    "value".into()
                } else {
                    path
                },
                v.clone(),
            )),
        }
        Ok(())
    }
    let mut entries = Vec::new();
    walk(value, String::new(), &mut entries)?;
    Ok(entries
        .into_iter()
        .map(|(k, v)| {
            let text = match &v {
                Value::String(s) => {
                    let typed = json::parse(s).is_ok();
                    if s.is_empty()
                        || s.trim() != s
                        || typed
                        || s.contains(['\t', '\n', '\r', '\u{c}'])
                        || s.starts_with('"')
                    {
                        stringify(&v, "")
                    } else {
                        s.replace('\\', "\\\\")
                            .replace('\t', "\\t")
                            .replace('\n', "\\n")
                            .replace('\r', "\\r")
                            .replace('\u{c}', "\\f")
                    }
                }
                Value::Array(_) => "[]".into(),
                Value::Object(_) => "{}".into(),
                _ => json::js_string(&v),
            };
            format!("{k} = {text}")
        })
        .collect::<Vec<_>>()
        .join("\n"))
}
fn encode_name(s: &str) -> String {
    let escaped = regex::Regex::new(r"_x([\da-fA-F]{4,6}_)")
        .unwrap()
        .replace_all(s, "_x005F_x$1");
    escaped
        .chars()
        .enumerate()
        .map(|(i, c)| {
            if c.is_ascii_alphabetic()
                || c == '_'
                || (i > 0 && (c.is_ascii_digit() || ".-".contains(c)))
            {
                c.to_string()
            } else {
                format!("_x{:04X}_", c as u32)
            }
        })
        .collect()
}
fn decode_name(s: &str) -> String {
    regex::Regex::new(r"_x([\da-fA-F]{4,6})_")
        .unwrap()
        .replace_all(s, |c: &regex::Captures| {
            u32::from_str_radix(&c[1], 16)
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_else(|| c[0].into())
        })
        .into_owned()
}
fn escape_xml(s: &str, attr: bool) -> String {
    let s = s
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    if attr {
        s.replace('"', "&quot;")
            .replace('\t', "&#9;")
            .replace('\n', "&#10;")
            .replace('\r', "&#13;")
    } else {
        s
    }
}
const MARKER: &str = "data-devkit-name-encoding";
fn to_xml(v: &Value, indent: usize) -> Result<String> {
    fn element(name: &str, v: &Value, encoded: &mut bool, root: bool) -> Result<String> {
        ensure!(
            !name.is_empty() && !name.starts_with(['@', '#']),
            "XML 节点名称无效：{name}"
        );
        let name_out = encode_name(name);
        *encoded |= name != name_out;
        let mut attrs = String::new();
        let mut body = String::new();
        if let Some(o) = v.as_object() {
            for (k, v) in o {
                if let Some(k) = k.strip_prefix('@') {
                    ensure!(
                        !k.is_empty() && !v.is_object() && !v.is_array(),
                        "XML 属性 @{k} 必须是标量值"
                    );
                    let mut n = encode_name(k);
                    if n == MARKER || n.eq_ignore_ascii_case("xmlns") {
                        n = format!("_x{:04X}_{}", n.as_bytes()[0], &n[1..]);
                    }
                    *encoded |= n != k;
                    attrs.push_str(&format!(
                        " {n}=\"{}\"",
                        escape_xml(
                            &if v.is_null() {
                                String::new()
                            } else {
                                json::js_string(v)
                            },
                            true
                        )
                    ));
                }
            }
            for (k, v) in o {
                if k.starts_with('@') {
                    continue;
                }
                if k == "#text" {
                    ensure!(!v.is_object() && !v.is_array(), "XML 的 #text 必须是标量值");
                    if !v.is_null() {
                        body.push_str(&escape_xml(&json::js_string(v), false));
                    }
                } else {
                    append(k, v, encoded, &mut body)?;
                }
            }
        } else if let Some(a) = v.as_array() {
            for v in a {
                append("item", v, encoded, &mut body)?;
            }
        } else if !v.is_null() {
            body = escape_xml(&json::js_string(v), false);
        }
        if root && *encoded {
            attrs.push_str(&format!(" {MARKER}=\"xhex-v1\""));
        }
        Ok(if body.is_empty() {
            format!("<{name_out}{attrs}/>")
        } else {
            format!("<{name_out}{attrs}>{body}</{name_out}>")
        })
    }
    fn append(k: &str, v: &Value, encoded: &mut bool, out: &mut String) -> Result<()> {
        if let Some(a) = v.as_array() {
            for v in a {
                append(k, v, encoded, out)?;
            }
        } else {
            out.push_str(&element(k, v, encoded, false)?);
        }
        Ok(())
    }
    let named = v
        .as_object()
        .filter(|o| o.len() == 1)
        .and_then(|o| o.iter().next())
        .filter(|(k, _)| !k.starts_with(['@', '#']));
    let (name, root) = named.map(|(k, v)| (k.as_str(), v)).unwrap_or(("root", v));
    let compact = element(name, root, &mut false, true)?;
    let separated = regex::Regex::new(r">\s*<")
        .unwrap()
        .replace_all(&compact, "><")
        .replace("><", ">\n<");
    let mut depth = 0usize;
    Ok(separated
        .lines()
        .map(|line| {
            if line.starts_with("</") {
                depth = depth.saturating_sub(1);
            }
            let s = format!("{}{line}", " ".repeat(depth * indent));
            if line.starts_with('<')
                && !["</", "<!", "<?"].iter().any(|s| line.starts_with(s))
                && line.ends_with('>')
                && !line.ends_with("/>")
                && !line.contains("</")
            {
                depth += 1;
            }
            s
        })
        .collect::<Vec<_>>()
        .join("\n"))
}
fn from_xml(source: &str) -> Result<Value> {
    let document = roxmltree::Document::parse(source).context("XML 格式无效")?;
    let root = document.root_element();
    let decode = root.attribute(MARKER) == Some("xhex-v1");
    fn raw_name<'a, 'input>(n: roxmltree::Node<'a, 'input>) -> &'input str {
        n.document().input_text()[n.range()]
            .trim_start_matches('<')
            .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .next()
            .unwrap_or(n.tag_name().name())
    }
    fn node(n: roxmltree::Node, decode: bool, root: bool) -> Value {
        let mut o = Map::new();
        let source = n.document().input_text();
        let raw = &source[n.range()];
        let mut quote = None;
        let mut end = raw.len();
        for (i, c) in raw.char_indices() {
            if let Some(q) = quote {
                if c == q {
                    quote = None;
                }
            } else if c == '\'' || c == '"' {
                quote = Some(c);
            } else if c == '>' {
                end = i;
                break;
            }
        }
        static ATTR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r#"([^\s=<>/'"]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap()
        });
        for cap in ATTR.captures_iter(&raw[..end]) {
            let raw_name = &cap[1];
            if root && raw_name == MARKER {
                continue;
            }
            let value = if raw_name == "xmlns" {
                n.lookup_namespace_uri(None).unwrap_or("")
            } else if let Some(prefix) = raw_name.strip_prefix("xmlns:") {
                n.lookup_namespace_uri(Some(prefix)).unwrap_or("")
            } else {
                n.attributes()
                    .find(|a| &source[a.range_qname()] == raw_name)
                    .map(|a| a.value())
                    .unwrap_or("")
            };
            let name = if decode {
                decode_name(raw_name)
            } else {
                raw_name.into()
            };
            o.insert(format!("@{name}"), value.into());
        }
        for c in n.children().filter(|n| n.is_element()) {
            let name = if decode {
                decode_name(raw_name(c))
            } else {
                raw_name(c).into()
            };
            let value = node(c, decode, false);
            if let Some(old) = o.get_mut(&name) {
                if let Some(a) = old.as_array_mut() {
                    a.push(value);
                } else {
                    *old = Value::Array(vec![old.clone(), value]);
                }
            } else {
                o.insert(name, value);
            }
        }
        let text = n
            .children()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
            .collect::<String>()
            .trim()
            .to_string();
        if o.is_empty() {
            Value::String(text)
        } else {
            if !text.is_empty() {
                o.insert("#text".into(), text.into());
            }
            Value::Object(o)
        }
    }
    let name = if decode {
        decode_name(raw_name(root))
    } else {
        raw_name(root).into()
    };
    Ok(Value::Object(Map::from_iter([(
        name,
        node(root, decode, true),
    )])))
}
