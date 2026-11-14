use crate::{
    catalog::Tool,
    engine::{Output, Request},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::{tiny_skia, usvg};
use std::{
    borrow::Cow,
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// The original marked configuration treats soft line breaks as visible breaks.
/// Share one sanitized document between native preview and PDF export.
pub fn markdown_html(source: &str) -> String {
    let parser = pulldown_cmark::Parser::new_ext(
        source,
        pulldown_cmark::Options::ENABLE_TABLES
            | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
            | pulldown_cmark::Options::ENABLE_TASKLISTS,
    )
    .map(|event| {
        if event == pulldown_cmark::Event::SoftBreak {
            pulldown_cmark::Event::HardBreak
        } else {
            event
        }
    });
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, parser);
    let html = ammonia::Builder::default()
        .add_tags(&["input"])
        .add_tag_attributes("input", &["type", "checked", "disabled"])
        .add_tag_attributes("a", &["target"])
        .set_tag_attribute_value("a", "target", "_blank")
        .set_tag_attribute_value("input", "type", "checkbox")
        .set_tag_attribute_value("input", "disabled", "")
        .add_clean_content_tags(&["style", "script", "iframe", "object", "embed"])
        .add_url_schemes(&["data"])
        .attribute_filter(|tag, attr, value| {
            if value.trim_start().to_ascii_lowercase().starts_with("data:")
                && !(tag == "img" && attr == "src" && is_image_data_url(value))
            {
                None
            } else {
                Some(Cow::Borrowed(value))
            }
        })
        .link_rel(Some("noopener noreferrer"))
        .clean(&html)
        .to_string();
    // Both native text layout and the PDF engine omit HTML form controls.
    // Task checkboxes are disabled in the original, so paint their visible state.
    regex::Regex::new(r"<input\b[^>]*>")
        .unwrap()
        .replace_all(&html, |c: &regex::Captures| {
            if c[0].contains("checked=") {
                "☑ "
            } else {
                "☐ "
            }
        })
        .into_owned()
}
fn is_image_data_url(value: &str) -> bool {
    let Some((header, _)) = value.split_once(',') else {
        return false;
    };
    matches!(
        header
            .split(';')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "data:image/png"
            | "data:image/jpeg"
            | "data:image/gif"
            | "data:image/webp"
            | "data:image/svg+xml"
    )
}

pub fn source_filename(r: &Request) -> String {
    if r.tool == Tool::Mermaid {
        return format!(
            "mermaid-{}",
            if r.option("template").is_empty() {
                "flowchart"
            } else {
                r.option("template")
            }
        );
    }
    let heading = regex::Regex::new(r"(?m)^#\s+(.+)$").unwrap();
    let title = heading
        .captures(&r.input)
        .map(|c| c[1].trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "markdown-document".into());
    let title = title
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '-' } else { c })
        .collect::<String>();
    regex::Regex::new(r"\s+")
        .unwrap()
        .replace_all(&title, "-")
        .chars()
        .take(60)
        .collect()
}

pub fn format_mermaid_source(source: &str) -> String {
    let source = source
        .replace("\r\n", "\n")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    regex::Regex::new("\\n{3,}")
        .unwrap()
        .replace_all(source.trim(), "\n\n")
        .into_owned()
}

fn validate_mermaid(source: &str) -> Result<()> {
    let mut frontmatter = false;
    let mut header = None;
    let mut brackets = Vec::new();
    let mut quoted = false;
    let sequence_message = regex::Regex::new(
        r"^\S+?\s*(?:<<[-=]+>>|[-.=]+[x>)]+|[x<]+[-.=]+|[-=]+)\s*[+-]?\s*[^:]+:.*$",
    )
    .unwrap();
    for (line_number, raw) in source.lines().enumerate() {
        let line = raw.trim();
        if line == "---" && header.is_none() {
            frontmatter = !frontmatter;
            continue;
        }
        if frontmatter || line.is_empty() || line.starts_with("%%") {
            continue;
        }
        let kind = *header.get_or_insert_with(|| line.split([' ', '\t', ';']).next().unwrap_or(""));
        if matches!(kind, "graph" | "flowchart") {
            if line.starts_with("flowchart ") || line.starts_with("graph ") {
                let direction = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .split(';')
                    .next()
                    .unwrap_or("");
                ensure!(
                    ["TB", "TD", "BT", "RL", "LR"].contains(&direction),
                    "第 {} 行：流程图方向无效",
                    line_number + 1
                );
            }
        }
        if matches!(kind, "graph" | "flowchart" | "classDiagram") {
            let mut escaped = false;
            for ch in line.chars() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if ch == '\\' {
                    escaped = true;
                    continue;
                }
                if ch == '"' {
                    quoted = !quoted;
                    continue;
                }
                if quoted {
                    continue;
                }
                if matches!(ch, '[' | '(' | '{') {
                    brackets.push((ch, line_number + 1));
                } else if matches!(ch, ']' | ')' | '}') {
                    let expected = match ch {
                        ']' => '[',
                        ')' => '(',
                        _ => '{',
                    };
                    ensure!(
                        brackets.pop().is_some_and(|(c, _)| c == expected),
                        "第 {} 行：图形括号不匹配",
                        line_number + 1
                    );
                }
            }
        }
        if kind == "sequenceDiagram" {
            let keyword = line
                .split([' ', '\t', ':'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            ensure!(
                [
                    "sequencediagram",
                    "participant",
                    "actor",
                    "create",
                    "destroy",
                    "activate",
                    "deactivate",
                    "autonumber",
                    "note",
                    "loop",
                    "alt",
                    "else",
                    "opt",
                    "par",
                    "and",
                    "critical",
                    "option",
                    "break",
                    "rect",
                    "box",
                    "end",
                    "link",
                    "links",
                    "properties",
                    "details",
                    "title",
                    "acctitle",
                    "accdescr"
                ]
                .contains(&keyword.as_str())
                    || sequence_message.is_match(line),
                "第 {} 行：无法识别的时序图语句",
                line_number + 1
            );
        }
    }
    if let Some((_, line)) = brackets.first() {
        anyhow::bail!("第 {line} 行：图形括号未闭合");
    }
    ensure!(!quoted, "字符串引号未闭合");
    ensure!(!frontmatter, "YAML 文档头未闭合");
    Ok(())
}

fn mermaid_render(source: &str, options: mermaid_rs_renderer::RenderOptions) -> Result<String> {
    // The Rust parser splits flowchart statements at newlines, even inside a
    // quoted label. Mermaid permits these labels; preserve the visible break.
    let mut normalized = String::new();
    let mut flowchart = false;
    let mut quoted = false;
    let mut escaped = false;
    for line in source.split_inclusive('\n') {
        if line.trim_start().starts_with("flowchart ") || line.trim_start().starts_with("graph ") {
            flowchart = true;
        }
        if !flowchart || !quoted && line.trim_start().starts_with("%%") {
            normalized.push_str(line);
            continue;
        }
        for c in line.chars() {
            if flowchart && c == '\n' && quoted {
                normalized.push_str("<br/>");
                continue;
            }
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = !quoted;
            }
            normalized.push(c);
        }
    }
    let mut parsed = match mermaid_rs_renderer::parse_mermaid_strict(&normalized) {
        Ok(parsed) => parsed,
        // Mermaid automatically creates a participant referenced by a message,
        // also when other participants have explicit declarations.
        Err(mermaid_rs_renderer::ParseError::UnknownParticipant { .. }) => {
            mermaid_rs_renderer::parse_mermaid(&normalized)?
        }
        Err(error) => return Err(error.into()),
    };
    for node in parsed.graph.nodes.values_mut() {
        node.label = decode_mermaid_label(&node.label);
    }
    for edge in &mut parsed.graph.edges {
        for label in [&mut edge.label, &mut edge.start_label, &mut edge.end_label]
            .into_iter()
            .flatten()
        {
            *label = decode_mermaid_label(label);
        }
    }
    for group in &mut parsed.graph.subgraphs {
        group.label = decode_mermaid_label(&group.label);
    }
    let mut layout =
        mermaid_rs_renderer::compute_layout(&parsed.graph, &options.theme, &options.layout);
    if let mermaid_rs_renderer::layout::DiagramData::Gantt(gantt) = &mut layout.diagram {
        if let Some(format) = source
            .lines()
            .find_map(|line| line.trim().strip_prefix("axisFormat "))
        {
            let items = chrono::format::StrftimeItems::new(format).collect::<Vec<_>>();
            ensure!(
                !items.contains(&chrono::format::Item::Error),
                "甘特图 axisFormat 日期格式无效"
            );
            for tick in &mut gantt.ticks {
                if let Ok(date) = chrono::NaiveDate::parse_from_str(&tick.label, "%Y-%m-%d") {
                    tick.label = date.format_with_items(items.iter().cloned()).to_string();
                }
            }
        }
    }
    Ok(mermaid_rs_renderer::render_svg(
        &layout,
        &options.theme,
        &options.layout,
    ))
}

fn decode_mermaid_label(label: &str) -> String {
    static ENTITY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?:&(?:#[xX][0-9a-fA-F]+|#[0-9]+|[a-zA-Z][a-zA-Z0-9]*)|#(?:[0-9]+|[a-zA-Z][a-zA-Z0-9]*));").unwrap()
    });
    ENTITY
        .replace_all(label, |capture: &regex::Captures| {
            let entity = if capture[0].starts_with('&') {
                capture[0].to_string()
            } else {
                format!("&{}", &capture[0])
            };
            pulldown_cmark::Parser::new(&entity)
                .filter_map(|event| match event {
                    pulldown_cmark::Event::Text(text) => Some(text.to_string()),
                    _ => None,
                })
                .collect::<String>()
        })
        .into_owned()
}

fn with_document_title(svg: String, source: &str, dark: bool) -> Result<String> {
    let source = source.trim_start();
    let Some(rest) = source
        .strip_prefix("---\n")
        .or_else(|| source.strip_prefix("---\r\n"))
    else {
        return Ok(svg);
    };
    let Some((yaml, _)) = rest.split_once("\n---") else {
        return Ok(svg);
    };
    let meta: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(yaml).context("Mermaid YAML 文档头无效")?;
    let Some(title) = meta
        .get("title")
        .and_then(|t| t.as_str())
        .filter(|t| !t.is_empty())
    else {
        return Ok(svg);
    };
    let tree = roxmltree::Document::parse(&svg)?;
    let root = tree.root_element();
    let w = root.attribute("width").unwrap_or("0").parse::<f32>()?;
    let h = root.attribute("height").unwrap_or("0").parse::<f32>()?;
    let width = w.max(title.chars().count() as f32 * 20. + 48.);
    let escaped = title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let (bg, fg) = if dark {
        ("#1F1F1F", "#E0E0E0")
    } else {
        ("#FFFFFF", "#333333")
    };
    Ok(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{}" viewBox="0 0 {width} {}"><rect width="100%" height="100%" fill="{bg}"/><text x="{}" y="30" text-anchor="middle" font-family="Microsoft YaHei,sans-serif" font-size="20" fill="{fg}">{escaped}</text><g transform="translate({},44)">{svg}</g></svg>"#,
        h + 44.,
        h + 44.,
        width / 2.,
        (width - w) / 2.
    ))
}

#[derive(Default)]
pub struct Renderer {
    fonts: Option<Arc<usvg::fontdb::Database>>,
}
impl Renderer {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn clear(&mut self) {
        self.fonts = None;
    }
    pub fn render(
        &mut self,
        r: &Request,
        destination: Option<&Path>,
        preview_directory: &Path,
        dark: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Output> {
        ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
        if r.action == "preview" && r.input.trim().is_empty() {
            return Ok(Output::default());
        }
        ensure!(!r.input.trim().is_empty(), "请先输入文档内容");
        if r.tool == Tool::Markdown {
            let mut html = markdown_html(&r.input);
            // Fetch only explicitly referenced HTTP(S) images, like the preview.
            // Local paths and file URLs never become renderer input.
            let images = regex::Regex::new(r#"(?i)<img\b[^>]*\bsrc="([^"]*)"[^>]*>"#).unwrap();
            let client = reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()?;
            html = images
                .replace_all(&html, |captures: &regex::Captures| {
                    let url = captures[1].replace("&amp;", "&");
                    if is_image_data_url(&url) {
                        return captures[0].to_string();
                    }
                    if !url.starts_with("https://") && !url.starts_with("http://") {
                        return "<span>[图片加载失败]</span>".into();
                    }
                    if cancel.load(Ordering::Relaxed) {
                        return String::new();
                    }
                    match client
                        .get(&url)
                        .send()
                        .and_then(|r| r.error_for_status())
                        .and_then(|r| r.bytes())
                    {
                        Ok(bytes) => {
                            let mime = image::guess_format(&bytes)
                                .ok()
                                .map(|f| f.to_mime_type())
                                .or_else(|| {
                                    std::str::from_utf8(&bytes)
                                        .ok()
                                        .filter(|s| {
                                            s.trim_start().starts_with("<svg")
                                                || s.trim_start().starts_with("<?xml")
                                                    && s.contains("<svg")
                                        })
                                        .map(|_| "image/svg+xml")
                                });
                            match mime {
                                Some(mime) => captures[0].replace(
                                    &captures[1],
                                    &format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
                                ),
                                None => "<span>[图片格式不支持]</span>".into(),
                            }
                        }
                        Err(error) => {
                            log::warn!("文档图片下载失败：{}", error.without_url());
                            "<span>[图片加载失败]</span>".into()
                        }
                    }
                })
                .into_owned();
            ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
            // Keep rows together, but allow a table taller than A4 to paginate.
            // A whole-table avoid rule stalls the upstream fragmentation engine.
            let style = r#"<style>body{font-family:'Microsoft YaHei','Noto Sans CJK SC',sans-serif;font-size:13px;line-height:1.78;color:#172033}h1,h2,h3,h4,h5,h6{line-height:1.4;break-after:avoid}pre{padding:12px;background:#0b1422;color:#e2e8f0;white-space:pre-wrap;overflow-wrap:anywhere;break-inside:avoid}code{font-family:Consolas,monospace}pre code{background:transparent;color:inherit;padding:0;border:0}table{border-collapse:collapse;width:100%;max-width:100%}th{background:#f1f5f9}tr{break-inside:avoid}th,td{padding:8px 12px;border:1px solid #cbd2dc}blockquote{border-left:3px solid #8098ba;padding-left:16px;break-inside:avoid}img{max-width:100%;break-inside:avoid}</style>"#;
            let pdf = ironpress::HtmlConverter::new()
                .margin(ironpress::Margin::new(
                    12. * 72. / 25.4,
                    14. * 72. / 25.4,
                    14. * 72. / 25.4,
                    14. * 72. / 25.4,
                ))
                .convert(&format!("{style}{html}"))?;
            ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
            let path = destination.context("未选择保存位置")?;
            fs::write(path, pdf)?;
            return Ok(Output {
                text: html,
                message: format!("已保存 {}", path.display()),
                ..Default::default()
            });
        }
        let mut options = if dark {
            mermaid_rs_renderer::RenderOptions {
                theme: mermaid_rs_renderer::Theme::dark(),
                ..Default::default()
            }
        } else {
            mermaid_rs_renderer::RenderOptions::mermaid_default()
        };
        options.theme.font_family = "Microsoft YaHei, Noto Sans CJK SC, sans-serif".into();
        validate_mermaid(&r.input)?;
        let svg = mermaid_render(&r.input, options).context("Mermaid 语法或布局无效")?;
        let svg = with_document_title(svg, &r.input, dark)?;
        ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
        if r.action == "svg" {
            let path = destination.context("未选择保存位置")?;
            fs::write(path, &svg)?;
            return Ok(Output {
                text: svg,
                message: format!("已保存 {}", path.display()),
                ..Default::default()
            });
        }
        let fonts = self
            .fonts
            .get_or_insert_with(|| {
                let mut f = usvg::fontdb::Database::new();
                f.load_system_fonts();
                f.set_sans_serif_family("Microsoft YaHei");
                Arc::new(f)
            })
            .clone();
        let opts = usvg::Options {
            font_family: "Microsoft YaHei".into(),
            fontdb: fonts,
            ..Default::default()
        };
        let tree = usvg::Tree::from_str(&svg, &opts).context("解析图表 SVG 失败")?;
        let bytes = if r.action == "pdf" {
            let size = tree.size();
            let (w, h) = if size.width() > size.height() * 1.15 {
                (297., 210.)
            } else {
                (210., 297.)
            };
            let scale = ((w - 20.) / size.width()).min((h - 20.) / size.height());
            let x = (w - size.width() * scale) / 2.;
            let y = (h - size.height() * scale) / 2.;
            let page = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}mm" height="{h}mm" viewBox="0 0 {w} {h}"><rect width="100%" height="100%" fill="white"/><g transform="translate({x},{y}) scale({scale})">{svg}</g></svg>"#
            );
            let page = usvg::Tree::from_str(&page, &opts)?;
            svg2pdf::to_pdf(&page, Default::default(), svg2pdf::PageOptions { dpi: 96. })
                .map_err(|e| anyhow::anyhow!("PDF 导出失败：{e}"))?
        } else {
            let size = tree.size();
            let padding = if r.action == "preview" { 0. } else { 32. };
            let scale = (8192. / (size.width().max(size.height()) + padding * 2.)).min(2.);
            let width = ((size.width() + padding * 2.) * scale).ceil() as u32;
            let height = ((size.height() + padding * 2.) * scale).ceil() as u32;
            let mut pixmap = tiny_skia::Pixmap::new(width, height).context("无法分配图表画布")?;
            if r.action != "preview" {
                pixmap.fill(tiny_skia::Color::WHITE);
            }
            resvg::render(
                &tree,
                tiny_skia::Transform::from_row(
                    scale,
                    0.,
                    0.,
                    scale,
                    padding * scale,
                    padding * scale,
                ),
                &mut pixmap.as_mut(),
            );
            if r.action == "jpeg" {
                let rgb = pixmap
                    .pixels()
                    .iter()
                    .flat_map(|p| {
                        let p = p.demultiply();
                        [p.red(), p.green(), p.blue()]
                    })
                    .collect::<Vec<u8>>();
                let mut bytes = Vec::new();
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 94).encode(
                    &rgb,
                    width,
                    height,
                    image::ExtendedColorType::Rgb8,
                )?;
                bytes
            } else {
                pixmap.encode_png()?
            }
        };
        ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
        if let Some(path) = destination {
            fs::write(path, bytes)?;
            Ok(Output {
                text: svg,
                message: format!("已保存 {}", path.display()),
                ..Default::default()
            })
        } else {
            fs::create_dir_all(preview_directory)?;
            let path =
                preview_directory.join(format!("preview-{:016x}.png", rand::random::<u64>()));
            fs::write(&path, bytes)?;
            Ok(Output {
                text: svg,
                image: Some(path),
                details: serde_json::json!({"width": tree.size().width(), "height": tree.size().height()}),
                message: "文档已在本地渲染".into(),
                ..Default::default()
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Draft;
    #[test]
    fn markdown_breaks_tasks_safe_html_and_filenames() {
        let html = markdown_html(
            "first\nsecond\n\n- [x] done\n- [ ] pending\n\n~~old~~\n\n<a href=\"https://example.test\" onclick=\"bad()\">link</a><script>bad()</script><style>bad</style><iframe>bad</iframe><img src=\"data:image/png;base64,AAAA\" alt=\"inline\"><a href=\"data:text/html,bad\">bad link</a>",
        );
        assert!(html.contains("first<br>\nsecond"), "{html}");
        assert!(html.contains("☑ ") && html.contains("☐ "), "{html}");
        assert!(html.contains("<del>old</del>"));
        assert!(html.contains("data:image/png;base64,AAAA"));
        assert!(html.contains("target=\"_blank\"") && html.contains("noopener noreferrer"));
        for blocked in ["onclick", "<script", "<style", "<iframe", "data:text/html"] {
            assert!(!html.contains(blocked), "{blocked}: {html}");
        }
        let mut draft = Draft::new(Tool::Markdown);
        draft.input = "body\n#\t中文 / document: a?\n".into();
        assert_eq!(
            source_filename(&Request::from_draft(&draft, "pdf")),
            "中文---document--a-"
        );
        draft.input = "body".into();
        assert_eq!(
            source_filename(&Request::from_draft(&draft, "pdf")),
            "markdown-document"
        );
        assert_eq!(
            format_mermaid_source("  flowchart TD  \r\n A --> B  \r\n\r\n\r\n B --> C  \r\n"),
            "flowchart TD\n A --> B\n\n B --> C"
        );
    }

    #[test]
    fn original_mermaid_acceptance_34_cases() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../tests/fixtures/mermaid-acceptance.json"))
                .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let mut renderer = Renderer::new();
        for case in cases {
            let mut draft = Draft::new(Tool::Mermaid);
            draft.input = case["request"]["input"].as_str().unwrap().into();
            let path = temp.path().join("case.svg");
            let result = renderer.render(
                &Request::from_draft(&draft, "svg"),
                Some(&path),
                temp.path(),
                false,
                Arc::new(AtomicBool::new(false)),
            );
            if case["expected"]["ok"] == false {
                assert!(
                    result.is_err(),
                    "{}: invalid source was accepted",
                    case["name"]
                );
                continue;
            }
            let output = result.unwrap_or_else(|e| panic!("{}: {e:#}", case["name"]));
            let svg = roxmltree::Document::parse(&output.text).unwrap();
            if let Some(expected) = case["expected"]["flowEdges"].as_u64() {
                let edges = svg
                    .descendants()
                    .filter(|n| {
                        n.attribute("class").is_some_and(|classes| {
                            classes.split_whitespace().any(|c| c == "edgePath")
                        })
                    })
                    .count();
                assert_eq!(
                    edges as u64, expected,
                    "{}: flowchart edges differ",
                    case["name"]
                );
            }
            let text = svg
                .descendants()
                .filter(|n| n.is_text())
                .filter_map(|n| n.text())
                .collect::<String>();
            let normalize = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
            for label in case["expected"]["labels"].as_array().unwrap() {
                let label = label.as_str().unwrap();
                // Tick density is a layout decision; validate all source labels
                // and endpoints rather than the JS engine's generated tick set.
                if case["name"] == "template/gantt"
                    && regex::Regex::new(r"^\d\d/\d\d$").unwrap().is_match(label)
                {
                    continue;
                }
                assert!(
                    normalize(&text).contains(&normalize(label)),
                    "{}: missing label {label:?}",
                    case["name"]
                );
            }
            if case["name"] == "template/gantt" {
                assert!(text.contains("08/01") && text.contains("08/17"));
            }
        }
    }

    #[test]
    fn multipage_pdf_images_links_and_diagram_orientation() {
        let artifacts = Path::new(env!("CARGO_MANIFEST_DIR")).join(".work/native-document-qa");
        fs::create_dir_all(&artifacts).unwrap();
        let mut renderer = Renderer::new();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut pixels = tiny_skia::Pixmap::new(160, 60).unwrap();
        pixels.fill(tiny_skia::Color::from_rgba8(59, 130, 246, 255));
        let png = pixels.encode_png().unwrap();
        let mut draft = Draft::new(Tool::Markdown);
        draft.input = format!(
            "# 完整文档验收\n\n第一行\n第二行\n\n[验收链接](https://example.test/acceptance)\n\n- [x] 已完成\n- [ ] 待处理\n\n![内嵌蓝色图](data:image/png;base64,{})\n\n> 中文引用与 **加粗**、*斜体* 和 ~~删除线~~。\n\n```rust\nfn main() {{ println!(\"中文代码\"); }}\n{}\n```\n\n| 编号 | 内容 |\n|---|---|\n",
            STANDARD.encode(&png),
            "long_identifier_".repeat(18)
        );
        for i in 1..=90 {
            draft
                .input
                .push_str(&format!("| ROW-{i:03} | 第 {i} 行中文表格内容 |\n"));
        }
        for i in 1..=45 {
            draft.input.push_str(&format!("\n## 段落 {i}\n\nPARA-{i:03} 中文正文，验证自动分页、换行和字体。每一段都应该出现在导出的文档中。\n"));
        }
        draft.input.push_str("\nEND-OF-DOCUMENT 文档结束。\n");
        let path = artifacts.join("multipage.pdf");
        renderer
            .render(
                &Request::from_draft(&draft, "pdf"),
                Some(&path),
                &artifacts,
                false,
                cancel.clone(),
            )
            .unwrap();
        draft.tool = Tool::Mermaid;
        for (name, source) in [
            (
                "landscape",
                "flowchart LR\n A[起点] --> B[流程] --> C[终点]",
            ),
            ("portrait", "flowchart TD\n A[起点] --> B[流程] --> C[终点]"),
        ] {
            draft.input = source.into();
            renderer
                .render(
                    &Request::from_draft(&draft, "pdf"),
                    Some(&artifacts.join(format!("{name}.pdf"))),
                    &artifacts,
                    false,
                    cancel.clone(),
                )
                .unwrap();
        }
        draft.input = "flowchart LR\n A[主题] --> B[一致]".into();
        let preview = renderer
            .render(
                &Request::from_draft(&draft, "preview"),
                None,
                &artifacts,
                true,
                cancel.clone(),
            )
            .unwrap();
        let exported = renderer
            .render(
                &Request::from_draft(&draft, "png"),
                Some(&artifacts.join("dark.png")),
                &artifacts,
                true,
                cancel.clone(),
            )
            .unwrap();
        assert_eq!(
            preview.text, exported.text,
            "preview and exported diagram must share the same theme"
        );
        let image = image::open(artifacts.join("dark.png")).unwrap().to_rgba8();
        assert_eq!(
            *image.get_pixel(0, 0),
            image::Rgba([255, 255, 255, 255]),
            "raster export needs a white margin"
        );
        assert!(image.width() <= 8192 && image.height() <= 8192);
    }

    #[test]
    fn remote_pdf_images_preserve_formats_and_alt_text() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            time::{Duration, Instant},
        };
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let address = server.local_addr().unwrap();
        let mut pixels = tiny_skia::Pixmap::new(40, 24).unwrap();
        pixels.fill(tiny_skia::Color::from_rgba8(16, 185, 129, 255));
        let png = pixels.encode_png().unwrap();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(&[128; 40 * 24 * 3], 40, 24, image::ExtendedColorType::Rgb8)
            .unwrap();
        let worker = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut requests = 0;
            while requests < 3 && Instant::now() < deadline {
                let Ok((mut stream, _)) = server.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut request = [0; 2048];
                let n = stream.read(&mut request).unwrap();
                let line = String::from_utf8_lossy(&request[..n]);
                let (mime, bytes) = if line.starts_with("GET /image.png ") {
                    ("image/png", png.as_slice())
                } else if line.starts_with("GET /image.jpg ") {
                    ("image/jpeg", jpeg.as_slice())
                } else {
                    ("image/svg+xml", br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="24"><rect width="40" height="24" fill="#10b981"/></svg>"##.as_slice())
                };
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).unwrap();
                stream.write_all(bytes).unwrap();
                requests += 1;
            }
            requests
        });
        let mut draft = Draft::new(Tool::Markdown);
        draft.input = format!(
            "# 图片验收\n\n![PNG alt](http://{address}/image.png)\n\n![JPEG alt](http://{address}/image.jpg)\n\n![SVG alt](http://{address}/image.svg)"
        );
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join(".work/native-document-qa");
        fs::create_dir_all(&directory).unwrap();
        let output = Renderer::new()
            .render(
                &Request::from_draft(&draft, "pdf"),
                Some(&directory.join("remote-images.pdf")),
                &directory,
                false,
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert_eq!(worker.join().unwrap(), 3);
        for mime in ["image/png", "image/jpeg", "image/svg+xml"] {
            assert!(
                output.text.contains(&format!("data:{mime};base64,")),
                "{mime}"
            );
        }
        for alt in ["PNG alt", "JPEG alt", "SVG alt"] {
            assert!(output.text.contains(alt));
        }
        assert!(!output.text.contains("图片加载失败") && !output.text.contains("图片格式不支持"));
    }
    #[test]
    fn document_exports_and_all_templates() {
        let temp = tempfile::tempdir().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut renderer = Renderer::new();
        let templates: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../assets/mermaid-templates.json")).unwrap();
        for template in &templates {
            let mut draft = Draft::new(Tool::Mermaid);
            draft.input = template["source"].as_str().unwrap().into();
            let path = temp
                .path()
                .join(format!("{}.svg", template["id"].as_str().unwrap()));
            renderer
                .render(
                    &Request::from_draft(&draft, "svg"),
                    Some(&path),
                    temp.path(),
                    false,
                    cancel.clone(),
                )
                .unwrap_or_else(|e| panic!("模板 {}：{e:#}", template["id"]));
            let svg = fs::read_to_string(path).unwrap();
            assert!(
                svg.contains("<svg") && svg.contains("<text"),
                "{}",
                template["id"]
            );
        }
        let mut draft = Draft::new(Tool::Mermaid);
        draft.input = templates[0]["source"].as_str().unwrap().into();
        for (format, signature) in [
            ("png", b"\x89PNG".as_slice()),
            ("jpeg", b"\xff\xd8\xff".as_slice()),
            ("pdf", b"%PDF".as_slice()),
        ] {
            let path = temp.path().join(format!("diagram.{format}"));
            renderer
                .render(
                    &Request::from_draft(&draft, format),
                    Some(&path),
                    temp.path(),
                    false,
                    cancel.clone(),
                )
                .unwrap();
            assert!(fs::read(&path).unwrap().starts_with(signature));
        }
        draft.tool = Tool::Markdown;
        draft.input = "# DevKit 中文 PDF\n\n| 功能 | 状态 |\n| --- | --- |\n| 本地导出 | 可用 |\n\n```json\n{\"localFirst\":true}\n```".into();
        let path = temp.path().join("document.pdf");
        renderer
            .render(
                &Request::from_draft(&draft, "pdf"),
                Some(&path),
                temp.path(),
                false,
                cancel,
            )
            .unwrap();
        assert!(fs::read(&path).unwrap().starts_with(b"%PDF"));
        let artifacts = Path::new(env!("CARGO_MANIFEST_DIR")).join(".work/native-document-qa");
        fs::create_dir_all(&artifacts).unwrap();
        for entry in fs::read_dir(temp.path()).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), artifacts.join(entry.file_name())).unwrap();
        }
    }
}
