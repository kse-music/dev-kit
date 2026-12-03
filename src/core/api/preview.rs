use super::{Body, BodyKind, Field, Request, Response};
use anyhow::{Context, Result};
use scraper::{Html, Selector};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    Image,
    Html,
}

impl PreviewKind {
    pub fn detect(response: &Response) -> Option<Self> {
        let media_type = response.media_type();
        if media_type.split_once('/').is_some_and(|(kind, subtype)| {
            kind.eq_ignore_ascii_case("image") && !subtype.is_empty()
        }) {
            Some(Self::Image)
        } else if media_type.eq_ignore_ascii_case("text/html")
            || media_type.eq_ignore_ascii_case("application/xhtml+xml")
        {
            Some(Self::Html)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug)]
pub struct Form {
    pub label: String,
    pub request: Request,
}
#[derive(Clone, Debug, Default)]
pub struct HtmlPreview {
    pub html: String,
    pub forms: Vec<Form>,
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
    fn pretty_preserves_html_source() {
        let source = "<main><p>示例</p><p>  两个空格</p></main>";
        let response = Response {
            headers: vec![("Content-Type".into(), "text/html; charset=utf-8".into())],
            body: source.as_bytes().into(),
            ..Response::default()
        };
        assert_eq!(pretty(&response), source);
        assert!(PreviewKind::detect(&response) == Some(PreviewKind::Html));
    }

    #[test]
    fn safe_html_links_and_form_conversion() {
        let response=Response {url:"https://example.test/base/page".into(),body:br#"<script>bad()</script><a href="../next">Next</a><a href="javascript:bad()">Bad</a><form action="/login" method="POST"><input name="user" value="demo"><input type="password" name="password" value="secret"><input name="off" disabled><input name="check" type="checkbox" checked></form>"#.as_slice().into(),..Response::default()};
        let result = html(&response).unwrap();
        assert!(!result.html.contains("bad()"));
        assert!(result.html.contains("https://example.test/next"));
        assert_eq!(result.forms[0].request.body.fields.len(), 3);
        assert!(result.forms[0].request.body.fields[1].secret);
        assert_eq!(
            hex(&[0, 65, 255]),
            "00000000  00 41 ff                                         .A."
        );
    }
}
