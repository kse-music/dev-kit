use super::{Body, BodyKind, Field, Request, Response};
use anyhow::{Context, Result};
use scraper::{Html, Selector};

#[derive(Clone, Debug)]
pub struct Link {
    pub label: String,
    pub url: String,
}
#[derive(Clone, Debug)]
pub struct Form {
    pub label: String,
    pub request: Request,
}
#[derive(Clone, Debug, Default)]
pub struct HtmlPreview {
    pub html: String,
    pub links: Vec<Link>,
    pub forms: Vec<Form>,
}
pub fn links(response: &Response) -> Vec<Link> {
    let Ok(base) = url::Url::parse(&response.url) else {
        return vec![];
    };
    let mut candidates = Vec::new();
    fn json_links(value: &serde_json::Value, candidates: &mut Vec<(String, String)>, label: &str) {
        match value {
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    json_links(v, candidates, k)
                }
            }
            serde_json::Value::Array(items) => {
                for v in items {
                    json_links(v, candidates, label)
                }
            }
            serde_json::Value::String(s)
                if s.starts_with("http://")
                    || s.starts_with("https://")
                    || s.starts_with('/')
                    || s.starts_with("./")
                    || s.starts_with("../") =>
            {
                candidates.push((label.into(), s.clone()))
            }
            _ => (),
        }
    }
    let source = response.text();
    if let Ok(value) = serde_json::from_str(&source) {
        json_links(&value, &mut candidates, "");
    }
    if let Ok(doc) = roxmltree::Document::parse(&source) {
        for node in doc.descendants().filter(|n| n.is_element()) {
            for a in node.attributes() {
                if matches!(a.name(), "href" | "src" | "url" | "uri") {
                    candidates.push((a.name().into(), a.value().into()));
                }
            }
        }
    }
    if response.header("content-type").contains("html") {
        if let Ok(preview) = html(response) {
            candidates.extend(preview.links.into_iter().map(|l| (l.label, l.url)));
        }
    }
    for (name, value) in &response.headers {
        if name.eq_ignore_ascii_case("location") || name.eq_ignore_ascii_case("content-location") {
            candidates.push((name.clone(), value.clone()));
        } else if name.eq_ignore_ascii_case("link") {
            for caps in regex::Regex::new(r"<([^>]+)>")
                .unwrap()
                .captures_iter(value)
            {
                candidates.push(("Link".into(), caps[1].into()));
            }
        }
    }
    let matcher = regex::Regex::new(r#"https?://[^\s\"<>]+"#).unwrap();
    for m in matcher.find_iter(&source) {
        candidates.push(("URL".into(), m.as_str().trim_end_matches([',', ')']).into()));
    }
    let mut seen = std::collections::BTreeSet::new();
    candidates
        .into_iter()
        .filter_map(|(label, value)| {
            base.join(&value)
                .ok()
                .filter(|url| matches!(url.scheme(), "http" | "https"))
                .map(|url| Link {
                    label,
                    url: url.into(),
                })
        })
        .filter(|l| seen.insert(l.url.clone()))
        .collect()
}
fn selector(value: &str) -> Selector {
    Selector::parse(value).expect("静态 HTML 选择器无效")
}
pub fn html(response: &Response) -> Result<HtmlPreview> {
    let source = response.text();
    let document = Html::parse_document(&source);
    let base = url::Url::parse(&response.url).context("响应地址无效")?;
    let mut result = HtmlPreview {
        html: ammonia::Builder::default()
            .url_relative(ammonia::UrlRelative::RewriteWithBase(base.clone()))
            .clean(&source)
            .to_string(),
        ..HtmlPreview::default()
    };
    for a in document.select(&selector("a[href], area[href]")) {
        if let Some(href) = a.value().attr("href") {
            if let Ok(url) = base.join(href) {
                if matches!(url.scheme(), "http" | "https") {
                    result.links.push(Link {
                        label: a.text().collect::<String>(),
                        url: url.into(),
                    });
                }
            }
        }
    }
    for (index, form) in document.select(&selector("form")).enumerate() {
        let action = base
            .join(form.value().attr("action").unwrap_or(""))
            .context("HTML 表单地址无效")?;
        if !matches!(action.scheme(), "http" | "https") {
            continue;
        }
        let method = if form
            .value()
            .attr("method")
            .unwrap_or("get")
            .eq_ignore_ascii_case("post")
        {
            "POST"
        } else {
            "GET"
        };
        let mut fields = Vec::new();
        for input in form.select(&selector(
            "input[name], textarea[name], select[name], button[name]",
        )) {
            if input.value().attr("disabled").is_some() {
                continue;
            }
            let name = input.value().attr("name").unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let kind = input.value().attr("type").unwrap_or("text");
            if matches!(kind, "reset" | "button" | "submit" | "image") {
                continue;
            }
            if matches!(kind, "checkbox" | "radio") && input.value().attr("checked").is_none() {
                continue;
            }
            if input.value().name() == "select" {
                let options: Vec<_> = input.select(&selector("option")).collect();
                let selected: Vec<_> = options
                    .iter()
                    .filter(|o| o.value().attr("selected").is_some())
                    .collect();
                let selected = if selected.is_empty() {
                    options.first().into_iter().collect()
                } else {
                    selected
                };
                for option in selected {
                    fields.push(Field::new(
                        name,
                        option
                            .value()
                            .attr("value")
                            .map(str::to_string)
                            .unwrap_or_else(|| option.text().collect()),
                    ));
                }
            } else {
                let value: String = if input.value().name() == "textarea" {
                    input.text().collect()
                } else {
                    input
                        .value()
                        .attr("value")
                        .unwrap_or(if matches!(kind, "checkbox" | "radio") {
                            "on"
                        } else {
                            ""
                        })
                        .into()
                };
                let mut field = Field::new(name, value);
                field.secret = kind == "password";
                field.file = kind == "file";
                fields.push(field);
            }
        }
        let mut request = Request {
            name: format!("表单 {}", index + 1),
            method: method.into(),
            ..Request::default()
        };
        request.set_url(action.as_str());
        if method == "GET" {
            request.query.extend(fields);
        } else {
            request.body = Body {
                kind: if form.value().attr("enctype") == Some("multipart/form-data") {
                    BodyKind::Multipart
                } else {
                    BodyKind::Urlencoded
                },
                fields,
                ..Body::default()
            };
        }
        result.forms.push(Form {
            label: format!("表单 {} · {}", index + 1, method),
            request,
        });
    }
    Ok(result)
}
pub fn pretty(response: &Response) -> String {
    let text = response.text();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
        return serde_json::to_string_pretty(&value).unwrap_or(text);
    }
    let content_type = response.header("content-type");
    if content_type.contains("xml") {
        if let Ok(formatted) = format_xml(&text) {
            return formatted;
        }
        return text;
    }
    if content_type.contains("html") {
        let mut draft = crate::workspace::Draft::new(crate::catalog::Tool::Html);
        draft.input = text.clone();
        let request = crate::engine::Request::from_draft(&draft, "format");
        if let Ok(output) = crate::native::execute(
            &request,
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        ) {
            return output.text;
        }
    }
    text
}
pub fn hex(bytes: &[u8]) -> String {
    bytes
        .chunks(16)
        .enumerate()
        .map(|(i, row)| {
            format!(
                "{:08x}  {:47}  {}",
                i * 16,
                row.iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                row.iter()
                    .map(|&b| if b.is_ascii_graphic() || b == b' ' {
                        b as char
                    } else {
                        '.'
                    })
                    .collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
pub fn format_xml(source: &str) -> Result<String> {
    let document = roxmltree::Document::parse(source).context("XML 解析失败")?;
    fn node(n: roxmltree::Node<'_, '_>, source: &str, depth: usize) -> String {
        let raw = &source[n.range()];
        if !n.is_element()
            || n.children()
                .any(|child| child.is_text() && !child.text().unwrap_or_default().trim().is_empty())
            || !n.children().any(|child| child.is_element())
        {
            return format!("{}{raw}", "  ".repeat(depth));
        }
        let significant: Vec<_> = n.children().filter(|child| !child.is_text()).collect();
        let first = significant.first().unwrap().range().start - n.range().start;
        let closing = raw.rfind("</").unwrap_or(raw.len());
        let children = significant
            .into_iter()
            .map(|child| node(child, source, depth + 1))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "{}{}\n{}\n{}{}",
            "  ".repeat(depth),
            raw[..first].trim_end(),
            children,
            "  ".repeat(depth),
            &raw[closing..]
        )
    }
    let root = document.root_element();
    let prefix = source[..root.range().start].trim_end();
    let suffix = source[root.range().end..].trim();
    let mut out = String::new();
    if !prefix.is_empty() {
        out.push_str(prefix);
        out.push('\n');
    }
    out.push_str(&node(root, source, 0));
    if !suffix.is_empty() {
        out.push('\n');
        out.push_str(suffix);
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_html_links_and_form_conversion() {
        let response=Response {url:"https://example.test/base/page".into(),body:br#"<script>bad()</script><a href="../next">Next</a><a href="javascript:bad()">Bad</a><form action="/login" method="POST"><input name="user" value="demo"><input type="password" name="password" value="secret"><input name="off" disabled><input name="check" type="checkbox" checked></form>"#.to_vec(),..Response::default()};
        let result = html(&response).unwrap();
        assert!(!result.html.contains("bad()"));
        assert_eq!(result.links.len(), 1);
        assert_eq!(result.links[0].url, "https://example.test/next");
        assert_eq!(result.forms[0].request.body.fields.len(), 3);
        assert!(result.forms[0].request.body.fields[1].secret);
        assert_eq!(
            hex(&[0, 65, 255]),
            "00000000  00 41 ff                                         .A."
        );
    }
}
