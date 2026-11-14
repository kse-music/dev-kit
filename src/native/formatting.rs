use crate::engine::{Output, Request};
use anyhow::{Result, ensure};
use std::{borrow::Cow, path::Path};
pub fn html(r: &Request) -> Result<Output> {
    ensure!(!r.input.trim().is_empty(), "请先输入 HTML");
    let width = r.option("printWidth").parse::<usize>().unwrap_or(100);
    let indent = if r.option("indent") == "4" { 4 } else { 2 };
    let tabs = r.option("indent") == "tab";
    let mut options = markup_fmt::config::FormatOptions::default();
    options.layout.print_width = width;
    options.layout.indent_width = indent;
    options.layout.use_tabs = tabs;
    options.language.script_indent = true;
    options.language.style_indent = true;
    options.language.html_void_self_closing = Some(true);
    options.language.doctype_keyword_case = markup_fmt::config::DoctypeKeywordCase::Lower;
    options.language.ignore_comment_directive = "prettier-ignore".into();
    options.language.prefer_attrs_single_line = true;
    let source = close_optional_tags(&r.input);
    let text = markup_fmt::format_text(
        &source,
        markup_fmt::Language::Html,
        &options,
        |source, hints| {
            if matches!(hints.ext, "css" | "scss" | "less" | "sass") {
                let mut opts = malva::config::FormatOptions::default();
                opts.layout.print_width = hints.print_width;
                opts.layout.indent_width = indent;
                opts.layout.use_tabs = tabs;
                opts.language.selectors_prefer_single_line = Some(false);
                opts.language.block_selector_linebreak =
                    malva::config::BlockSelectorLineBreak::Always;
                let syntax = match hints.ext {
                    "scss" => malva::Syntax::Scss,
                    "less" => malva::Syntax::Less,
                    "sass" => malva::Syntax::Sass,
                    _ => malva::Syntax::Css,
                };
                return Ok(malva::format_text(source, syntax, &opts)
                    .map(Cow::Owned)
                    .unwrap_or_else(|_| Cow::Borrowed(source)));
            }
            if hints.ext == "json" {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(source) {
                    return Ok(Cow::Owned(format_json_inline(
                        &value,
                        width.saturating_sub(hints.indent_level as usize * indent),
                        if tabs {
                            "\t"
                        } else if indent == 4 {
                            "    "
                        } else {
                            "  "
                        },
                    )));
                }
                return Ok(Cow::Borrowed(source));
            }
            if matches!(hints.ext, "js" | "mjs" | "ts" | "mts" | "jsx" | "tsx") {
                let config = dprint_plugin_typescript::configuration::ConfigurationBuilder::new()
                    .line_width(hints.print_width as u32)
                    .indent_width(indent as u8)
                    .use_tabs(tabs)
                    .build();
                let text = dprint_plugin_typescript::format_text(
                    dprint_plugin_typescript::FormatTextOptions {
                        path: Path::new("embedded.js"),
                        // The original HTML formatter uses Babel for script tags,
                        // including lang=ts: unsupported syntax remains unchanged.
                        extension: Some("js"),
                        text: source.into(),
                        config: &config,
                        external_formatter: None,
                        arena_pool: None,
                    },
                )
                .ok()
                .flatten();
                return Ok(text
                    .map(Cow::Owned)
                    .unwrap_or_else(|| Cow::Borrowed(source)));
            }
            Ok(Cow::Borrowed(source))
        },
    )
    .map_err(|e| anyhow::anyhow!("HTML 格式化失败：{e}"))?;
    Ok(Output::text(text))
}
fn close_optional_tags(source: &str) -> String {
    // Only insert HTML's optional closing tags. Do not repair invalid required
    // end tags: those must continue to report an error like the original tool.
    static TAGS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?is)<!--.*?-->|<(?:script|style|textarea|title)\b(?:"[^"]*"|'[^']*'|[^'">])*?>.*?</(?:script|style|textarea|title)\s*>|<![^>]*>|</?([A-Za-z][A-Za-z0-9:-]*)\b(?:"[^"]*"|'[^']*'|[^'">])*?>"#).unwrap()
    });
    let optional = |s: &str| {
        matches!(
            s,
            "li" | "p"
                | "dt"
                | "dd"
                | "rt"
                | "rp"
                | "option"
                | "optgroup"
                | "thead"
                | "tbody"
                | "tfoot"
                | "tr"
                | "td"
                | "th"
                | "colgroup"
                | "head"
                | "body"
                | "html"
        )
    };
    let block = |s: &str| {
        matches!(
            s,
            "address"
                | "article"
                | "aside"
                | "blockquote"
                | "div"
                | "dl"
                | "fieldset"
                | "footer"
                | "form"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "header"
                | "hr"
                | "main"
                | "nav"
                | "ol"
                | "p"
                | "pre"
                | "section"
                | "table"
                | "ul"
        )
    };
    let mut out = String::new();
    let mut stack = Vec::<String>::new();
    let mut last = 0;
    for cap in TAGS.captures_iter(source) {
        let m = cap.get(0).unwrap();
        out.push_str(&source[last..m.start()]);
        last = m.end();
        let Some(name) = cap.get(1).map(|m| m.as_str().to_ascii_lowercase()) else {
            out.push_str(m.as_str());
            continue;
        };
        let close = m.as_str().starts_with("</");
        if close {
            while let Some(top) = stack.last() {
                if top == &name {
                    stack.pop();
                    break;
                }
                if optional(top) {
                    out.push_str(&format!("</{}>", stack.pop().unwrap()));
                } else {
                    break;
                }
            }
        } else {
            while stack.last().is_some_and(|top| match top.as_str() {
                "p" => block(&name),
                "li" => name == "li",
                "dt" | "dd" => matches!(name.as_str(), "dt" | "dd"),
                "td" | "th" => matches!(name.as_str(), "td" | "th" | "tr"),
                "tr" => name == "tr",
                "option" => matches!(name.as_str(), "option" | "optgroup"),
                "head" => name == "body",
                _ => false,
            }) {
                out.push_str(&format!("</{}>", stack.pop().unwrap()));
            }
            if !m.as_str().ends_with("/>")
                && !matches!(
                    name.as_str(),
                    "area"
                        | "base"
                        | "br"
                        | "col"
                        | "embed"
                        | "hr"
                        | "img"
                        | "input"
                        | "link"
                        | "meta"
                        | "param"
                        | "source"
                        | "track"
                        | "wbr"
                )
            {
                stack.push(name);
            }
        }
        out.push_str(m.as_str());
    }
    out.push_str(&source[last..]);
    while stack.last().is_some_and(|s| optional(s)) {
        out.push_str(&format!("</{}>", stack.pop().unwrap()));
    }
    out
}
fn format_json_inline(v: &serde_json::Value, width: usize, indent: &str) -> String {
    fn format(v: &serde_json::Value, width: usize, indent: &str, depth: usize) -> String {
        let flat = match v {
            serde_json::Value::Object(o) if o.is_empty() => "{}".into(),
            serde_json::Value::Array(a) => format!(
                "[{}]",
                a.iter()
                    .map(|v| format(v, usize::MAX, indent, 0))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            serde_json::Value::Object(o) => format!(
                "{{ {} }}",
                o.iter()
                    .map(|(k, v)| format!(
                        "{}: {}",
                        serde_json::to_string(k).unwrap(),
                        format(v, usize::MAX, indent, 0)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            _ => serde_json::to_string(v).unwrap(),
        };
        if flat.chars().count() + depth * indent.len() <= width {
            return flat;
        }
        match v {
            serde_json::Value::Array(a) => format!(
                "[\n{}\n{}]",
                a.iter()
                    .map(|v| format!(
                        "{}{}",
                        indent.repeat(depth + 1),
                        format(v, width, indent, depth + 1)
                    ))
                    .collect::<Vec<_>>()
                    .join(",\n"),
                indent.repeat(depth)
            ),
            serde_json::Value::Object(o) => format!(
                "{{\n{}\n{}}}",
                o.iter()
                    .map(|(k, v)| format!(
                        "{}{}: {}",
                        indent.repeat(depth + 1),
                        serde_json::to_string(k).unwrap(),
                        format(v, width, indent, depth + 1)
                    ))
                    .collect::<Vec<_>>()
                    .join(",\n"),
                indent.repeat(depth)
            ),
            _ => flat,
        }
    }
    format(v, width, indent, 0)
}
