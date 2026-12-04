//! Collection import and export adapters.
use super::{
    assertions::{Assertion, Operator, Target},
    *,
};
use serde_json::{Value, json};

mod formats;

const POSTMAN_SCHEMA: &str = "https://schema.getpostman.com/json/collection/v2.1.0/collection.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CollectionFormat {
    #[default]
    Talend,
    Postman,
    OpenApi,
    Har,
}

impl CollectionFormat {
    pub const ALL: [Self; 4] = [Self::Talend, Self::Postman, Self::OpenApi, Self::Har];

    pub fn label(self) -> &'static str {
        match self {
            Self::Talend => "Talend API Tester v6",
            Self::Postman => "Postman Collection v2.1",
            Self::OpenApi => "OpenAPI 3.1",
            Self::Har => "HAR 1.2",
        }
    }

    pub fn export_label(self) -> &'static str {
        match self {
            Self::Talend => "Talend v6 JSON",
            Self::Postman => "Postman v2.1 JSON",
            Self::OpenApi => "OpenAPI 3.1 JSON",
            Self::Har => "HAR 1.2",
        }
    }

    pub fn export_filename(self) -> &'static str {
        match self {
            Self::Talend => "api-repository.json",
            Self::Postman => "api-repository.postman_collection.json",
            Self::OpenApi => "openapi.json",
            Self::Har => "api-repository.har",
        }
    }

    fn detect(value: &Value) -> Result<Self> {
        if value.get("entities").is_some() {
            Ok(Self::Talend)
        } else if value.get("openapi").is_some() {
            Ok(Self::OpenApi)
        } else if value.pointer("/log/entries").is_some() {
            Ok(Self::Har)
        } else if value.get("item").is_some() {
            Ok(Self::Postman)
        } else {
            bail!("不支持的文件格式：请选择 Talend、Postman、OpenAPI 或 HAR");
        }
    }

    fn check_version(self, document: &Value) -> Result<()> {
        let valid = match self {
            Self::Talend => document["version"] == 6,
            Self::Postman => document
                .pointer("/info/schema")
                .and_then(Value::as_str)
                .and_then(|schema| url::Url::parse(schema).ok())
                .is_some_and(|schema| {
                    matches!(schema.scheme(), "http" | "https")
                        && schema
                            .path_segments()
                            .is_some_and(|mut parts| parts.any(|part| part == "v2.1.0"))
                }),
            Self::OpenApi => document["openapi"]
                .as_str()
                .and_then(|version| semver::Version::parse(version).ok())
                .is_some_and(|version| {
                    version.major == 3 && version.minor == 1 && version.pre.is_empty()
                }),
            Self::Har => document["log"]["version"] == "1.2",
        };
        ensure!(valid, "请选择 {} 格式的集合", self.label());
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    pub api: SavedApi,
    pub format: String,
    pub warnings: Vec<String>,
}
fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .into()
}
fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}
fn string(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| value.to_string())
}
fn field(value: &Value) -> Field {
    Field {
        name: text(value, "name"),
        value: value.get("value").map(string).unwrap_or_default(),
        enabled: value.get("enabled").and_then(Value::as_bool).unwrap_or(
            !value
                .get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        secret: value
            .get("private")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        name_encoded: value
            .get("encoded")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        value_encoded: value
            .get("encoded")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        file: matches!(
            value.get("type").and_then(Value::as_str),
            Some("File" | "file")
        ),
        ..Field::default()
    }
}
pub fn import_as(
    source: &str,
    document_url: Option<&url::Url>,
    expected: CollectionFormat,
) -> Result<ImportReport> {
    let value: Value = serde_json::from_str(source)
        .or_else(|_| serde_yaml_ng::from_str(source))
        .context("无法解析 JSON 或 YAML 导入内容")?;
    let format = CollectionFormat::detect(&value)?;
    ensure!(
        expected == format,
        "所选导入类型为 {}，实际内容为 {}",
        expected.label(),
        format.label(),
    );
    format.check_version(&value)?;
    let mut report = ImportReport {
        format: format.label().into(),
        ..ImportReport::default()
    };
    if let Some(api) = formats::restore_collection(&value, format)? {
        report.api = api;
        return Ok(report);
    }
    match format {
        CollectionFormat::Talend => {
            for entity in list(&value, "entities") {
                talend(entity, None, &mut report)?;
            }
            for environment in list(&value, "environments") {
                let vars = environment.get("variables").unwrap_or(&Value::Null);
                let values: Vec<_> = if let Some(map) = vars.as_object() {
                    map.values().collect()
                } else {
                    vars.as_array()
                        .map(|a| a.iter().collect())
                        .unwrap_or_default()
                };
                report.api.environments.push(Environment {
                    id: id(),
                    name: text(environment, "name"),
                    variables: values.into_iter().map(field).collect(),
                });
            }
        }
        CollectionFormat::OpenApi => openapi(&value, document_url, &mut report)?,
        CollectionFormat::Har => har(&value, &mut report)?,
        CollectionFormat::Postman => postman(&value, &mut report)?,
    }
    ensure!(
        !report.api.requests.is_empty()
            || !report.api.containers.is_empty()
            || !report.api.environments.is_empty(),
        "导入内容没有可用资源"
    );
    if organize_import(&mut report.api, &report.format)? {
        report
            .warnings
            .push("已按项目 / 服务文件夹 / 请求整理资源层级，保留全部请求".into());
    }
    Ok(report)
}
fn organize_import(api: &mut SavedApi, format: &str) -> Result<bool> {
    api.validate_links()?;
    let previous = api.containers.clone();
    for container in &mut api.containers {
        let mut ancestry = vec![container.clone()];
        while let Some(parent) = ancestry.last().and_then(|c| c.parent.as_ref()) {
            ancestry.push(previous.iter().find(|c| &c.id == parent).unwrap().clone());
        }
        if ancestry.len() == 1 {
            container.kind = ContainerKind::Project;
        } else {
            container.kind = ContainerKind::Service;
            container.parent = Some(ancestry.last().unwrap().id.clone());
            if ancestry.len() > 2 {
                container.name = ancestry[..ancestry.len() - 1]
                    .iter()
                    .rev()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ");
            }
        }
    }
    for i in 0..api.containers.len() {
        let current = &api.containers[i];
        let old = &previous[i];
        if current.name == old.name && current.parent == old.parent {
            continue;
        }
        let base = current.name.clone();
        let mut suffix = 2;
        while api.containers.iter().enumerate().any(|(j, other)| {
            i != j
                && other.parent == api.containers[i].parent
                && other.name == api.containers[i].name
        }) {
            api.containers[i].name = format!("{base} ({suffix})");
            suffix += 1;
        }
    }
    if api.requests.iter().any(|r| r.parent.is_none()) {
        let mut project = Container {
            name: format!("{format} 导入"),
            ..Container::default()
        };
        let mut suffix = 2;
        while api
            .containers
            .iter()
            .any(|c| c.parent.is_none() && c.name == project.name)
        {
            project.name = format!("{format} 导入 ({suffix})");
            suffix += 1;
        }
        for request in api.requests.iter_mut().filter(|r| r.parent.is_none()) {
            request.parent = Some(project.id.clone());
        }
        api.containers.push(project);
    }
    api.validate()?;
    Ok(api.containers != previous)
}
fn talend(node: &Value, parent: Option<String>, report: &mut ImportReport) -> Result<()> {
    let entity = node
        .get("entity")
        .filter(|entity| entity.is_object())
        .context("Talend 集合条目缺少 entity 对象")?;
    let kind = text(entity, "type");
    if kind == "Request" {
        let mut request = Request {
            name: text(entity, "name"),
            parent,
            ..Request::default()
        };
        request.method = entity
            .pointer("/method/name")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .into();
        let uri = &entity["uri"];
        let mut path = text(uri, "path");
        if !path.starts_with("http://") && !path.starts_with("https://") {
            let scheme = uri
                .pointer("/scheme/name")
                .and_then(Value::as_str)
                .unwrap_or("http");
            path = format!("{scheme}://{path}");
        }
        request.set_url(&path);
        if let Some(query) = uri.get("query").filter(|query| !query.is_null()) {
            ensure!(query.is_object(), "Talend 查询参数格式无效");
            request.query.extend(list(query, "items").iter().map(field));
        }
        request.headers = list(entity, "headers").iter().map(field).collect();
        let body = &entity["body"];
        request.body = match text(body, "bodyType").as_str() {
            "Form" => Body {
                kind: if body.pointer("/formBody/encoding").and_then(Value::as_str)
                    == Some("multipart/form-data")
                {
                    BodyKind::Multipart
                } else {
                    BodyKind::Urlencoded
                },
                fields: list(&body["formBody"], "items").iter().map(field).collect(),
                ..Body::default()
            },
            "File" => {
                report
                    .warnings
                    .push(format!("{}：文件需要重新选择", request.name));
                Body {
                    kind: BodyKind::Binary,
                    ..Body::default()
                }
            }
            _ => Body {
                kind: BodyKind::Text,
                text: text(body, "textBody"),
                ..Body::default()
            },
        };
        let content_type = request
            .headers
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case("content-type"))
            .map(|f| f.value.clone())
            .unwrap_or_default();
        if request.body.kind == BodyKind::Text {
            request.body.kind = if content_type.contains("json") {
                BodyKind::Json
            } else if content_type.contains("xml") {
                BodyKind::Xml
            } else if content_type.contains("html") {
                BodyKind::Html
            } else if request.body.text.is_empty() {
                BodyKind::None
            } else {
                BodyKind::Text
            };
        }
        if let Some(native) = entity.get("devkit") {
            let mut restored: Request =
                serde_json::from_value(native.clone()).context("DevKit 请求扩展损坏")?;
            restored.id = request.id.clone();
            restored.parent = request.parent.clone();
            request = restored;
        } else {
            for assertion in list(entity, "assertions") {
                match super::assertions::from_talend(assertion) {
                    Ok(a) => request.assertions.push(a),
                    _ => report.warnings.push(format!(
                        "{}：包含未识别的 Talend 断言，请核对导入后的断言",
                        request.name
                    )),
                }
            }
        }
        report.api.requests.push(request);
    } else if matches!(kind.as_str(), "Project" | "Service" | "Scenario") {
        let container = Container {
            kind: match kind.as_str() {
                "Service" => ContainerKind::Service,
                "Scenario" => ContainerKind::Service,
                _ => ContainerKind::Project,
            },
            name: text(entity, "name"),
            description: text(entity, "description"),
            parent,
            ..Container::default()
        };
        let parent_id = container.id.clone();
        report.api.containers.push(container);
        if kind == "Scenario" {
            report.warnings.push(format!(
                "场景“{}”已转为普通文件夹，不保留场景执行顺序",
                text(entity, "name")
            ));
        }
        for child in list(node, "children") {
            talend(child, Some(parent_id.clone()), report)?;
        }
    } else {
        report.warnings.push(format!("跳过未知资源类型：{kind}"));
    }
    Ok(())
}
fn talend_node(api: &SavedApi, id: &str) -> Value {
    if let Some(request) = api.requests.iter().find(|r| r.id == id) {
        let url = request.url.clone();
        let (scheme, path) = url.split_once("://").unwrap_or(("http", &url));
        let mut headers: Vec<_> = request
            .headers
            .iter()
            .map(|f| json!({"name":f.name,"value":f.value,"enabled":f.enabled}))
            .collect();
        if let Some(content_type) = request.body.kind.content_type() {
            if !request
                .headers
                .iter()
                .any(|f| f.name.eq_ignore_ascii_case("content-type"))
            {
                headers.push(json!({"name":"Content-Type","value":content_type,"enabled":true}));
            }
        }
        let body = match request.body.kind {
            BodyKind::Multipart | BodyKind::Urlencoded => {
                json!({"bodyType":"Form","formBody":{"encoding":if request.body.kind==BodyKind::Multipart{"multipart/form-data"}else{"application/x-www-form-urlencoded"},"items":request.body.fields.iter().map(|f|json!({"enabled":f.enabled,"name":f.name,"value":f.value,"type":if f.file{"File"}else{"Text"}})).collect::<Vec<_>>()}})
            }
            BodyKind::Binary => json!({"bodyType":"File"}),
            _ => json!({"bodyType":"Text","textBody":request.body.text}),
        };
        let query_items:Vec<_>=request.query.iter().map(|field|{
            let mixed=field.name_encoded!=field.value_encoded;
            let decode=|value:&str|url::form_urlencoded::parse(format!("x={value}").as_bytes()).next().map(|(_,value)|value.into_owned()).unwrap_or_default();
            json!({"name":if mixed&&field.name_encoded{decode(&field.name)}else{field.name.clone()},"value":if mixed&&field.value_encoded{decode(&field.value)}else{field.value.clone()},"encoded":!mixed&&field.value_encoded,"enabled":field.enabled})
        }).collect();
        json!({"entity":{"type":"Request","id":request.id,"name":request.name,"method":{"name":request.method},"uri":{"scheme":{"name":scheme,"secure":scheme=="https","version":"V11"},"path":path,"query":{"delimiter":"&","items":query_items}},"headers":headers,"body":body,"assertions":request.assertions.iter().map(super::assertions::to_talend).collect::<Vec<_>>(),"devkit":request}})
    } else {
        let container = api.containers.iter().find(|c| c.id == id).unwrap();
        let mut children: Vec<_> = api
            .requests
            .iter()
            .filter(|r| r.parent.as_deref() == Some(id))
            .map(|r| r.id.clone())
            .chain(
                api.containers
                    .iter()
                    .filter(|c| c.parent.as_deref() == Some(id))
                    .map(|c| c.id.clone()),
            )
            .collect();
        children.sort_by_key(|id| {
            api.requests
                .iter()
                .find(|r| &r.id == id)
                .map(|r| r.name.clone())
                .or_else(|| {
                    api.containers
                        .iter()
                        .find(|c| &c.id == id)
                        .map(|c| c.name.clone())
                })
                .unwrap_or_default()
        });
        json!({"entity":{"type":match container.kind {ContainerKind::Project=>"Project",ContainerKind::Service=>"Service"},"id":container.id,"name":container.name,"description":container.description},"children":children.iter().map(|id|talend_node(api,id)).collect::<Vec<_>>()})
    }
}
fn talend_document(api: &SavedApi) -> Value {
    let entities: Vec<_> = api
        .containers
        .iter()
        .filter(|c| c.parent.is_none())
        .map(|c| talend_node(api, &c.id))
        .collect();
    json!({"version":6,"entities":entities,"environments":[]})
}
pub fn merge(target: &mut SavedApi, report: &ImportReport, replace: bool) -> Result<()> {
    let mut next = target.clone();
    let mut incoming = report.api.clone();
    let mut ids = BTreeMap::new();
    if replace {
        for c in incoming.containers.iter().filter(|c| c.parent.is_none()) {
            let matches: Vec<_> = next
                .containers
                .iter()
                .filter(|old| old.parent.is_none() && old.name == c.name)
                .map(|c| c.id.clone())
                .collect();
            for id in matches {
                next.remove_resource(&id)?;
            }
        }
        ensure!(
            next.unreadable_requests == target.unreadable_requests,
            "{}",
            super::UNREADABLE_REQUEST
        );
    }
    for c in &incoming.containers {
        ids.insert(c.id.clone(), id());
    }
    for r in &incoming.requests {
        ids.insert(r.id.clone(), id());
    }
    for c in &mut incoming.containers {
        c.id = ids[&c.id].clone();
        c.parent = c.parent.as_ref().and_then(|p| ids.get(p).cloned());
    }
    for r in &mut incoming.requests {
        r.id = ids[&r.id].clone();
        r.parent = r.parent.as_ref().and_then(|p| ids.get(p).cloned());
    }
    for c in incoming
        .containers
        .iter_mut()
        .filter(|c| c.parent.is_none())
    {
        let base = c.name.clone();
        let mut suffix = 2;
        while next
            .containers
            .iter()
            .any(|old| old.parent.is_none() && old.name == c.name)
        {
            c.name = format!("{base} ({suffix})");
            suffix += 1;
        }
    }
    next.containers.extend(incoming.containers);
    next.requests.extend(incoming.requests);
    for mut env in incoming.environments {
        let base = env.name.clone();
        let mut suffix = 2;
        while next.environments.iter().any(|old| old.name == env.name) {
            env.name = format!("{base} ({suffix})");
            suffix += 1;
        }
        env.id = id();
        next.environments.push(env);
    }
    next.active_environment = next.current_environment().map(|env| env.id.clone());
    next.validate()?;
    *target = next;
    Ok(())
}
pub fn export_projects(
    api: &SavedApi,
    selected: &[String],
    format: CollectionFormat,
) -> Result<String> {
    ensure!(!selected.is_empty(), "请选择要导出的项目");
    ensure!(
        selected.iter().all(|id| api
            .containers
            .iter()
            .any(|c| { c.kind == ContainerKind::Project && &c.id == id })),
        "导出项目不存在"
    );
    api.validate()?;
    let containers: Vec<_> = api
        .containers
        .iter()
        .filter(|container| {
            let project = container.parent.as_ref().unwrap_or(&container.id);
            selected.contains(project)
        })
        .cloned()
        .collect();
    let included: std::collections::BTreeSet<_> = containers.iter().map(|c| &c.id).collect();
    let subset = SavedApi {
        requests: api
            .requests
            .iter()
            .filter(|request| {
                request
                    .parent
                    .as_ref()
                    .is_some_and(|p| included.contains(p))
            })
            .cloned()
            .collect(),
        containers,
        environments: api.environments.clone(),
        ..SavedApi::default()
    };
    let clean = subset.disk_snapshot();
    let document = match format {
        CollectionFormat::Talend => talend_document(&clean),
        _ => formats::export_collection(&clean, format),
    };
    serde_json::to_string_pretty(&document).context("序列化导出失败")
}
fn postman_text(value: &str) -> String {
    regex::Regex::new(r"\{\{([^{}]+)\}\}")
        .unwrap()
        .replace_all(value, |caps: &regex::Captures| {
            format!("${{{}}}", serde_json::to_string(&caps[1]).unwrap())
        })
        .into_owned()
}
fn postman(root: &Value, report: &mut ImportReport) -> Result<()> {
    let name = root
        .pointer("/info/name")
        .and_then(Value::as_str)
        .unwrap_or("Postman 导入");
    let container = Container {
        name: name.into(),
        ..Container::default()
    };
    let parent = container.id.clone();
    report.api.containers.push(container);
    let variables = list(root, "variable")
        .iter()
        .map(|v| Field::new(text(v, "key"), postman_text(&string(&v["value"]))))
        .collect();
    report.api.environments.push(Environment {
        id: id(),
        name: name.into(),
        variables,
    });
    postman_items(list(root, "item"), &parent, &root["auth"], report)?;
    if !list(root, "event").is_empty() {
        report
            .warnings
            .push("集合级脚本未执行，请核对环境变量和断言".into());
    }
    Ok(())
}
fn postman_items(
    items: &[Value],
    parent: &str,
    inherited: &Value,
    report: &mut ImportReport,
) -> Result<()> {
    for item in items {
        let auth = item.get("auth").unwrap_or(inherited);
        if item.get("item").is_some() {
            let c = Container {
                name: text(item, "name"),
                parent: Some(parent.into()),
                kind: ContainerKind::Service,
                ..Container::default()
            };
            let id = c.id.clone();
            report.api.containers.push(c);
            postman_items(list(item, "item"), &id, auth, report)?;
            continue;
        }
        let source = &item["request"];
        let mut r = Request {
            name: text(item, "name"),
            parent: Some(parent.into()),
            ..Request::default()
        };
        if let Some(url) = source.as_str() {
            r.set_url(&postman_text(url));
        } else {
            r.method = text(source, "method");
            let url = if source["url"].is_string() {
                text(source, "url")
            } else {
                text(&source["url"], "raw")
            };
            r.set_url(&postman_text(&url));
            if source["url"]["query"].is_array() {
                r.query = list(&source["url"], "query")
                    .iter()
                    .map(|q| {
                        let mut f = Field::new(
                            postman_text(&text(q, "key")),
                            postman_text(&text(q, "value")),
                        );
                        f.enabled = !q["disabled"].as_bool().unwrap_or(false);
                        f
                    })
                    .collect();
            }
            for header in list(source, "header") {
                let mut f = Field::new(
                    postman_text(&text(header, "key")),
                    postman_text(&text(header, "value")),
                );
                f.enabled = !header["disabled"].as_bool().unwrap_or(false);
                r.headers.push(f);
            }
            let body = &source["body"];
            r.body.kind = match text(body, "mode").as_str() {
                "raw" => match body
                    .pointer("/options/raw/language")
                    .and_then(Value::as_str)
                {
                    Some("json") => BodyKind::Json,
                    Some("xml") => BodyKind::Xml,
                    Some("html") => BodyKind::Html,
                    _ => BodyKind::Text,
                },
                "urlencoded" => BodyKind::Urlencoded,
                "formdata" => BodyKind::Multipart,
                "file" => BodyKind::Binary,
                _ => BodyKind::None,
            };
            r.body.text = postman_text(&text(body, "raw"));
            for value in list(
                body,
                if r.body.kind == BodyKind::Multipart {
                    "formdata"
                } else {
                    "urlencoded"
                },
            ) {
                let mut f = Field::new(
                    postman_text(&text(value, "key")),
                    postman_text(&text(value, "value")),
                );
                f.enabled = !value["disabled"].as_bool().unwrap_or(false);
                f.file = value["type"] == "file";
                f.content_type = text(value, "contentType");
                r.body.fields.push(f);
            }
        }
        if !matches!(
            text(source.get("auth").unwrap_or(auth), "type").as_str(),
            "" | "noauth"
        ) {
            report.warnings.push(format!(
                "{}：认证配置需要在请求头或查询参数中手动填写",
                r.name
            ));
        }
        for event in list(item, "event") {
            let script = list(&event["script"], "exec")
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            let matcher =
                regex::Regex::new(r"pm\.response\.to\.have\.status\(\s*(\d{3})\s*\)").unwrap();
            for caps in matcher.captures_iter(&script) {
                r.assertions.push(Assertion {
                    expected: caps[1].into(),
                    ..Assertion::default()
                });
            }
            let contains = regex::Regex::new(
                r#"pm\.expect\(\s*pm\.response\.text\(\)\s*\)\.to\.include\(\s*(?:"([^"\\\r\n]*)"|'([^'\\\r\n]*)')\s*\)"#,
            )
            .unwrap();
            for caps in contains.captures_iter(&script) {
                let (_, [expected]) = caps.extract();
                r.assertions.push(Assertion {
                    target: Target::Body,
                    operator: Operator::Contains,
                    expected: expected.into(),
                    ..Assertion::default()
                });
            }
            if !script.is_empty() {
                report.warnings.push(format!(
                    "{}：脚本仅转换已识别的状态码及正文包含断言，其余逻辑未执行",
                    r.name
                ));
            }
        }
        report.api.requests.push(r);
    }
    Ok(())
}
fn har(root: &Value, report: &mut ImportReport) -> Result<()> {
    let c = Container {
        kind: ContainerKind::Project,
        name: format!("HAR {}", chrono::Utc::now().to_rfc3339()),
        ..Container::default()
    };
    let parent = c.id.clone();
    report.api.containers.push(c);
    for entry in list(&root["log"], "entries") {
        let source = &entry["request"];
        let mut r = Request {
            name: format!("{} {}", text(source, "method"), text(source, "url")),
            parent: Some(parent.clone()),
            method: text(source, "method"),
            ..Request::default()
        };
        r.set_url(&text(source, "url"));
        r.headers = list(source, "headers")
            .iter()
            .filter(|h| {
                !matches!(
                    text(h, "name").to_ascii_lowercase().as_str(),
                    "host" | "content-length"
                )
            })
            .map(field)
            .collect();
        let body = &source["postData"];
        let mime = text(body, "mimeType");
        r.body.kind = if mime.contains("json") {
            BodyKind::Json
        } else if mime.contains("multipart") {
            BodyKind::Multipart
        } else if mime.contains("x-www-form-urlencoded") {
            BodyKind::Urlencoded
        } else if body.get("text").is_some() {
            BodyKind::Text
        } else {
            BodyKind::None
        };
        r.body.text = text(body, "text");
        r.body.fields = list(body, "params")
            .iter()
            .map(|p| {
                let mut f = field(p);
                f.file = p.get("fileName").is_some();
                f.filename = text(p, "fileName");
                f.content_type = text(p, "contentType");
                f
            })
            .collect();
        if r.body.kind == BodyKind::Urlencoded && r.body.fields.is_empty() {
            r.body.fields = parse_query(&r.body.text);
        }
        report.api.requests.push(r);
    }
    Ok(())
}
fn deref<'a>(root: &'a Value, value: &'a Value) -> Result<&'a Value> {
    let mut current = value;
    for _ in 0..32 {
        if let Some(reference) = current.get("$ref").and_then(Value::as_str) {
            ensure!(reference.starts_with('#'), "外部 $ref 需要先合并到同一文档");
            current = root
                .pointer(&reference[1..])
                .context("$ref 指向不存在的定义")?;
        } else {
            return Ok(current);
        }
    }
    bail!("$ref 循环或层级过深")
}
fn example(root: &Value, schema: &Value, depth: usize) -> Result<Value> {
    if depth > 12 {
        return Ok(Value::Null);
    }
    let schema = deref(root, schema)?;
    if let Some(value) = schema.get("example").or(schema.get("default")).or_else(|| {
        schema
            .get("enum")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
    }) {
        return Ok(value.clone());
    }
    if let Some(all) = schema["allOf"].as_array() {
        let mut map = serde_json::Map::new();
        for s in all {
            if let Value::Object(values) = example(root, s, depth + 1)? {
                map.extend(values);
            }
        }
        return Ok(map.into());
    }
    if let Some(s) = schema["oneOf"]
        .as_array()
        .or(schema["anyOf"].as_array())
        .and_then(|a| a.first())
    {
        return example(root, s, depth + 1);
    }
    Ok(
        match schema["type"]
            .as_str()
            .unwrap_or(if schema.get("properties").is_some() {
                "object"
            } else {
                "string"
            }) {
            "object" => {
                let mut map = serde_json::Map::new();
                if let Some(properties) = schema["properties"].as_object() {
                    for (k, v) in properties {
                        if !v["readOnly"].as_bool().unwrap_or(false) {
                            map.insert(k.clone(), example(root, v, depth + 1)?);
                        }
                    }
                }
                map.into()
            }
            "array" => json!([example(root, &schema["items"], depth + 1)?]),
            "integer" | "number" => json!(0),
            "boolean" => json!(false),
            _ => json!(""),
        },
    )
}
fn path_parameter_value(root: &Value, parameter: &Value, schema: &Value) -> Result<String> {
    if let Some(value) = parameter.get("example").filter(|value| !value.is_null()) {
        return Ok(string(value));
    }
    if let Some(examples) = parameter["examples"].as_object() {
        for example in examples.values() {
            if let Some(value) = deref(root, example)?
                .get("value")
                .filter(|value| !value.is_null())
            {
                return Ok(string(value));
            }
        }
    }
    let schema = deref(root, schema)?;
    Ok(schema
        .get("example")
        .into_iter()
        .chain(list(schema, "examples").iter())
        .chain(schema.get("default"))
        .find(|value| !value.is_null())
        .map(string)
        .unwrap_or_default())
}
fn openapi_base_url(root: &Value, document_url: Option<&url::Url>) -> Result<Option<String>> {
    let server = &root["servers"][0];
    let mut address = server["url"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or("/")
        .to_owned();
    if let Some(variables) = server["variables"].as_object() {
        for (name, options) in variables {
            if let Some(default) = options.get("default") {
                address = address.replace(&format!("{{{name}}}"), &string(default));
            }
        }
    }
    let base = match url::Url::parse(&address) {
        Ok(base) => base,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            let Some(document_url) = document_url else {
                return Ok(None);
            };
            document_url.join(&address).context("相对服务器地址无效")?
        }
        Err(error) => return Err(error).context("服务器地址无效"),
    };
    ensure!(
        base.username().is_empty() && base.password().is_none(),
        "服务器地址不能包含用户名或密码"
    );
    Ok(Some(base.as_str().trim_end_matches('/').to_owned()))
}

fn openapi(root: &Value, document_url: Option<&url::Url>, report: &mut ImportReport) -> Result<()> {
    let project = Container {
        name: root
            .pointer("/info/title")
            .and_then(Value::as_str)
            .unwrap_or("OpenAPI 导入")
            .into(),
        description: root
            .pointer("/info/description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into(),
        ..Container::default()
    };
    let parent = project.id.clone();
    let environment_name = format!("{} · OpenAPI", project.name);
    report.api.containers.push(project);
    let base = openapi_base_url(root, document_url)?;
    if base.is_none() {
        report
            .warnings
            .push("文档缺少可直接使用的服务器地址，请在生成的环境中填写完整的 baseUrl。".into());
    }
    let environment = Environment {
        id: id(),
        name: environment_name,
        variables: vec![Field::new("baseUrl", base.unwrap_or_default())],
    };
    let descriptions: BTreeMap<_, _> = list(root, "tags")
        .iter()
        .filter_map(|tag| Some((tag["name"].as_str()?, tag["description"].as_str()?)))
        .collect();
    let mut services = BTreeMap::new();
    let paths = root
        .get("paths")
        .and_then(Value::as_object)
        .context("OpenAPI 缺少 paths")?;
    for (path, source_path) in paths {
        let source_path = deref(root, source_path)?;
        for method in [
            "get", "post", "put", "patch", "delete", "head", "options", "trace",
        ] {
            let Some(operation) = source_path.get(method) else {
                continue;
            };
            let tag = list(operation, "tags")
                .iter()
                .filter_map(Value::as_str)
                .find(|tag| !tag.trim().is_empty())
                .unwrap_or("default");
            let service_id = services.entry(tag).or_insert_with(|| {
                let service = Container {
                    name: tag.to_owned(),
                    description: descriptions.get(tag).copied().unwrap_or_default().into(),
                    parent: Some(parent.clone()),
                    kind: ContainerKind::Service,
                    ..Container::default()
                };
                let service_id = service.id.clone();
                report.api.containers.push(service);
                service_id
            });
            let mut r = Request {
                name: operation
                    .get("summary")
                    .or(operation.get("operationId"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{} {path}", method.to_uppercase())),
                parent: Some(service_id.clone()),
                method: method.to_uppercase(),
                url: format!("${{\"baseUrl\"}}{path}"),
                ..Request::default()
            };
            let mut params: BTreeMap<(String, String), &Value> = BTreeMap::new();
            for p in list(source_path, "parameters")
                .iter()
                .chain(list(operation, "parameters"))
            {
                let p = deref(root, p)?;
                params.insert((text(p, "in"), text(p, "name")), p);
            }
            for ((location, name), p) in params {
                let schema = &p["schema"];
                if location == "path" {
                    r.path_params
                        .push(Field::new(name, path_parameter_value(root, p, schema)?));
                    continue;
                }
                let value = p
                    .get("example")
                    .cloned()
                    .unwrap_or(example(root, schema, 0)?);
                let value = if value.is_null() {
                    String::new()
                } else {
                    string(&value)
                };
                match location.as_str() {
                    "query" => r.query.push(Field::new(name, value)),
                    "header" => r.headers.push(Field::new(name, value)),
                    "cookie" => {
                        r.headers.push(Field {
                            secret: true,
                            ..Field::new("Cookie", format!("{name}={value}"))
                        });
                    }
                    _ => report
                        .warnings
                        .push(format!("{}：未知参数位置 {location}", r.name)),
                }
            }
            if let Some(request_body) = operation.get("requestBody") {
                let request_body = deref(root, request_body)?;
                if let Some((mime, content)) = request_body["content"]
                    .as_object()
                    .and_then(|m| m.iter().next())
                {
                    let value = content.get("example").cloned().unwrap_or(example(
                        root,
                        &content["schema"],
                        0,
                    )?);
                    let kind = if mime.contains("json") {
                        BodyKind::Json
                    } else if mime.contains("xml") {
                        BodyKind::Xml
                    } else if mime == "application/x-www-form-urlencoded" {
                        BodyKind::Urlencoded
                    } else if mime == "multipart/form-data" {
                        BodyKind::Multipart
                    } else {
                        BodyKind::Text
                    };
                    r.body = Body {
                        kind,
                        text: if kind == BodyKind::Json {
                            serde_json::to_string_pretty(&value)?
                        } else {
                            string(&value)
                        },
                        ..Body::default()
                    };
                    if matches!(kind, BodyKind::Multipart | BodyKind::Urlencoded) {
                        if let Some(map) = value.as_object() {
                            for (name, value) in map {
                                let schema = &content["schema"]["properties"][name];
                                r.body.fields.push(Field {
                                    file: schema["format"] == "binary",
                                    ..Field::new(name, string(value))
                                });
                            }
                        }
                    }
                    if kind != BodyKind::Multipart {
                        r.headers.push(Field::new("Content-Type", mime));
                    }
                }
            }
            let security = operation.get("security").unwrap_or(&root["security"]);
            if security.as_array().is_some_and(|requirements| {
                !requirements.is_empty()
                    && !requirements.iter().any(|requirement| {
                        requirement
                            .as_object()
                            .is_some_and(|requirement| requirement.is_empty())
                    })
            }) {
                report.warnings.push(format!(
                    "{}：认证配置需要在请求头或查询参数中手动填写",
                    r.name
                ));
            }
            report.api.requests.push(r);
        }
    }
    report.api.environments.push(environment);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn export_talend(api: &SavedApi) -> String {
        let project = &api.containers[0].id;
        export_projects(api, std::slice::from_ref(project), CollectionFormat::Talend).unwrap()
    }

    #[test]
    fn imported_auth_configuration_warns_and_preserves_explicit_headers() {
        let report = import_as(
            &json!({
                "info": {"name": "Example", "schema": POSTMAN_SCHEMA},
                "auth": {"type": "bearer", "bearer": [{"key":"token","value":"SYNTHETIC_AUTH"}]},
                "item": [{"name":"Get","request":{
                    "method":"GET",
                    "url":"https://example.test",
                    "header":[{"key":"Accept","value":"application/json"}]
                }}]
            })
            .to_string(),
            None,
            CollectionFormat::Postman,
        )
        .unwrap();
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("认证配置"))
        );
        assert_eq!(
            report.api.requests[0].headers,
            [Field::new("Accept", "application/json")]
        );
        assert!(!export_talend(&report.api).contains("SYNTHETIC_AUTH"));
    }

    #[test]
    fn project_export_preserves_the_imported_service_hierarchy() {
        let source = json!({
            "info": {"name": "P", "schema": POSTMAN_SCHEMA},
            "item": [
                {"name": "A", "item": [{"name": "B", "item": [{
                    "name": "Get", "request": {"method": "GET", "url": "https://example.test"}
                }]}]},
                {"name": "Other", "request": {"method": "GET", "url": "https://example.test/other"}}
            ]
        });
        let report = import_as(&source.to_string(), None, CollectionFormat::Postman).unwrap();
        report.api.validate().unwrap();
        assert!(
            report
                .api
                .containers
                .iter()
                .any(|c| c.name == "A / B" && c.kind == ContainerKind::Service)
        );
        assert!(!report.warnings.is_empty());
        let exported = export_talend(&report.api);
        let restored = import_as(&exported, None, CollectionFormat::Talend).unwrap();
        restored.api.validate().unwrap();
        assert_eq!(restored.api.requests.len(), 2);
        let request = restored
            .api
            .requests
            .iter()
            .find(|r| r.name == "Get")
            .unwrap();
        assert_eq!(restored.api.path(request), ["P", "A / B", "Get"]);
        let mut containers: Vec<_> = restored
            .api
            .containers
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        containers.sort_unstable();
        assert_eq!(containers, ["A", "A / B", "P"]);
    }
    #[test]
    fn talend_postman_har_openapi_and_roundtrip() {
        let vendor = include_str!("../../../tests/fixtures/api/talend.json");
        let mut report = import_as(vendor, None, CollectionFormat::Talend).unwrap();
        assert_eq!(report.api.requests[0].body.kind, BodyKind::Multipart);
        assert!(report.api.requests[0].body.fields[0].file);
        report.api.requests[0].assertions.push(Assertion::default());
        assert_eq!(
            report.api.environments[0].variables[0].value,
            "example.test"
        );
        let reloaded =
            import_as(&export_talend(&report.api), None, CollectionFormat::Talend).unwrap();
        assert_eq!(reloaded.api.requests[0].assertions.len(), 1);
        assert!(reloaded.api.environments.is_empty());
        let postman = include_str!("../../../tests/fixtures/api/postman.json");
        let p = import_as(postman, None, CollectionFormat::Postman).unwrap();
        assert_eq!(p.api.requests[0].url, "${\"host\"}/items");
        let assertions = &p.api.requests[0].assertions;
        assert_eq!(assertions.len(), 3);
        assert_eq!(assertions[0].expected, "201");
        for (assertion, expected) in assertions[1..].iter().zip(["created", "item"]) {
            assert_eq!(assertion.target, Target::Body);
            assert_eq!(assertion.operator, Operator::Contains);
            assert_eq!(assertion.expected, expected);
        }
        assert!(!p.warnings.is_empty());
        let har = include_str!("../../../tests/fixtures/api/har.json");
        let h = import_as(har, None, CollectionFormat::Har).unwrap();
        assert_eq!(h.api.requests[0].query.len(), 2);
        assert_eq!(h.api.containers[0].kind, ContainerKind::Project);
        let o=import_as("openapi: 3.1.0\ninfo:\n  title: Example\nservers:\n  - url: https://example.test\npaths:\n  /items/{id}:\n    get:\n      parameters:\n        - name: id\n          in: path\n          schema:\n            type: integer\n            default: 42\n      responses: {}\n", None, CollectionFormat::OpenApi).unwrap();
        assert_eq!(o.api.requests[0].url, "${\"baseUrl\"}/items/{id}");
        assert_eq!(o.api.requests[0].path_params, [Field::new("id", "42")]);
        assert_eq!(
            o.api.environments[0].variables,
            [Field::new("baseUrl", "https://example.test")]
        );
        let mut target = SavedApi::default();
        merge(&mut target, &o, false).unwrap();
        merge(&mut target, &o, false).unwrap();
        assert_eq!(
            target.active_environment.as_ref(),
            Some(&target.environments[0].id)
        );
        assert_eq!(target.requests.len(), 2);
        assert_ne!(target.containers[0].name, target.containers[2].name);
        assert_ne!(target.environments[0].name, target.environments[1].name);
    }
    #[test]
    fn openapi_groups_operations_by_primary_tag_without_duplicate_requests() {
        let source = json!({
            "openapi": "3.1.0",
            "info": {"title": "Synthetic API"},
            "tags": [{"name": "catalog", "description": "Catalog operations"}],
            "paths": {
                "/items": {
                    "get": {"summary": "List items", "tags": ["catalog", "secondary"]},
                    "post": {"summary": "Create item", "tags": ["admin"]}
                },
                "/items/{id}": {"get": {"summary": "Get item", "tags": ["catalog"]}},
                "/health": {"get": {"summary": "Health"}},
                "/empty": {}
            }
        });
        let report = import_as(&source.to_string(), None, CollectionFormat::OpenApi).unwrap();
        let api = report.api;
        assert_eq!(
            api.requests.iter().map(|r| api.path(r)).collect::<Vec<_>>(),
            [
                ["Synthetic API", "catalog", "List items"],
                ["Synthetic API", "admin", "Create item"],
                ["Synthetic API", "catalog", "Get item"],
                ["Synthetic API", "default", "Health"],
            ]
        );
        assert_eq!(api.containers.len(), 4);
        assert_eq!(api.containers[1].description, "Catalog operations");
        assert_eq!(api.run_order(&api.containers[0].id).unwrap().len(), 4);
        assert_eq!(api.environments[0].variables[0], Field::new("baseUrl", ""));
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("baseUrl"))
        );
    }

    #[test]
    fn openapi_path_parameters_are_local_and_use_only_declared_values() {
        let source = json!({
            "openapi": "3.1.0",
            "info": {"title": "Items"},
            "servers": [{"url": "https://example.test"}],
            "paths": {
                "/items/{item_id}": {
                    "parameters": [{"in": "path", "name": "item_id", "schema": {"type": "integer"}}],
                    "get": {},
                    "put": {"parameters": [{"in": "path", "name": "item_id", "examples": {
                        "named": {"value": "a/b c"}
                    }}]}
                }
            }
        });
        let report = import_as(&source.to_string(), None, CollectionFormat::OpenApi).unwrap();
        let [get, put] = report.api.requests.as_slice() else {
            panic!("expected two operations")
        };
        let variables = &report.api.environments[0].variables;
        assert_eq!(variables, &[Field::new("baseUrl", "https://example.test")]);
        assert_eq!(get.path_params, [Field::new("item_id", "")]);
        assert_eq!(put.path_params, [Field::new("item_id", "a/b c")]);
        assert!(
            transport::curl(get, variables)
                .unwrap_err()
                .to_string()
                .contains("item_id")
        );
        assert!(
            transport::curl(put, variables)
                .unwrap()
                .contains("/items/a%2Fb%20c")
        );

        let mut api = report.api;
        api.requests[1].url = "https://example.test/items/{item_id}".into();
        api.requests[1].path_params[0].secret = true;
        let exported = export_talend(&api);
        assert!(!exported.contains("a/b c"));
        let reloaded = import_as(&exported, None, CollectionFormat::Talend).unwrap();
        assert_eq!(
            reloaded.api.requests[1].url,
            "https://example.test/items/{item_id}"
        );
        assert_eq!(reloaded.api.requests[1].path_params[0].name, "item_id");
        assert!(reloaded.api.requests[1].path_params[0].value.is_empty());
    }

    #[test]
    fn openapi_server_addresses_resolve_against_the_downloaded_document() {
        let document =
            url::Url::parse("http://example.test:8080/docs/openapi.json?key=sample").unwrap();
        let cases = [
            (json!({"openapi": "3.1.0"}), "http://example.test:8080"),
            (
                json!({"openapi": "3.1.0", "servers": []}),
                "http://example.test:8080",
            ),
            (
                json!({"openapi": "3.1.0", "servers": [{"url": "../gateway/{version}/", "variables": {"version": {"default": "v2"}}}]}),
                "http://example.test:8080/gateway/v2",
            ),
            (
                json!({"openapi": "3.1.0", "servers": [{"url": "https://api.example.test/v1/"}, {"url": "/ignored"}]}),
                "https://api.example.test/v1",
            ),
        ];
        for (mut source, base) in cases {
            source["paths"] = json!({"/items": {"get": {"summary": "Items"}}});
            let report = import_as(
                &source.to_string(),
                Some(&document),
                CollectionFormat::OpenApi,
            )
            .unwrap();
            let request = &report.api.requests[0];
            let environment = &report.api.environments[0];
            assert_eq!(environment.variables, [Field::new("baseUrl", base)]);
            assert_eq!(
                expand_variables(&request.url, &environment.variables).unwrap(),
                format!("{base}/items")
            );
        }
    }

    #[test]
    fn collection_import_checks_the_selected_format_version() {
        let cases = [
            (
                CollectionFormat::Talend,
                json!({"version": 5, "entities": []}),
            ),
            (
                CollectionFormat::Postman,
                json!({"info": {"name": "Example", "schema":
                    "https://schema.getpostman.com/json/collection/v2.0.0/collection.json"}, "item": []}),
            ),
            (
                CollectionFormat::Postman,
                json!({"info": {"name": "Example"}, "item": []}),
            ),
            (
                CollectionFormat::OpenApi,
                json!({"openapi": "3.0.4", "paths": {}}),
            ),
            (
                CollectionFormat::Har,
                json!({"log": {"version": "1.1", "entries": []}}),
            ),
        ];
        for (format, source) in cases {
            let error = import_as(&source.to_string(), None, format).unwrap_err();
            assert!(error.to_string().contains(format.label()));
        }
        let error = import_as(
            r#"{"swagger":"2.0","paths":{"/items":{"get":{}}}}"#,
            None,
            CollectionFormat::OpenApi,
        )
        .unwrap_err();
        assert!(error.to_string().contains("不支持的文件格式"));
    }

    #[test]
    fn talend_import_requires_the_collection_entity_and_query_objects() {
        let source = r#"{"version":6,"entities":[{"type":"Project","name":"Example"}]}"#;
        let error = import_as(source, None, CollectionFormat::Talend).unwrap_err();
        assert!(error.to_string().contains("缺少 entity 对象"));
        let source = json!({"version": 6, "entities": [{
            "entity": {"type": "Request", "name": "Items", "uri": {
                "path": "https://example.test/items", "query": [{"name": "id", "value": "42"}]
            }}
        }]});
        let error = import_as(&source.to_string(), None, CollectionFormat::Talend).unwrap_err();
        assert!(error.to_string().contains("查询参数格式无效"));
    }

    #[test]
    fn nested_postman_folders_are_imported_under_the_collection_project() {
        let source = json!({
            "info": {"name": "Example", "schema": POSTMAN_SCHEMA},
            "item": [{
                "name": "Outer",
                "item": [{
                    "name": "Inner",
                    "item": [{"name": "Items", "request": "https://example.test/items"}]
                }]
            }]
        });
        let report = import_as(&source.to_string(), None, CollectionFormat::Postman).unwrap();
        report.api.validate().unwrap();
        assert_eq!(
            report.api.path(&report.api.requests[0]),
            ["Example", "Outer / Inner", "Items"]
        );
        assert!(!report.warnings.is_empty());
    }

    #[test]
    fn standard_talend_query_and_assertions_work_without_native_extensions() {
        let mut api = SavedApi::default();
        let project = Container::default();
        let mut request = Request {
            parent: Some(project.id.clone()),
            url: "https://example.test/items".into(),
            query: vec![Field {
                name_encoded: false,
                value_encoded: true,
                ..Field::new("key", "a%2Fb")
            }],
            assertions: vec![Assertion::default()],
            ..Request::default()
        };
        request
            .headers
            .push(Field::new("Accept", "application/json"));
        api.requests.push(request);
        api.containers.push(project);
        let mut wire: Value = serde_json::from_str(&export_talend(&api)).unwrap();
        let entity = wire["entities"][0]["children"][0]["entity"]
            .as_object_mut()
            .unwrap();
        entity.remove("devkit");
        assert_eq!(entity["uri"]["query"]["items"][0]["value"], "a/b");
        assert_eq!(entity["assertions"][0]["subject"], "ResponseStatus");
        let restored = import_as(&wire.to_string(), None, CollectionFormat::Talend).unwrap();
        assert_eq!(query_string(&restored.api.requests[0].query), "key=a%2Fb");
        assert_eq!(restored.api.requests[0].assertions.len(), 1);
        wire["entities"][0]["children"][0]["entity"]["uri"]["query"]["items"][0]["encoded"] =
            true.into();
        wire["entities"][0]["children"][0]["entity"]["uri"]["query"]["items"][0]["value"] =
            "a%2Fb".into();
        assert_eq!(
            query_string(
                &import_as(&wire.to_string(), None, CollectionFormat::Talend)
                    .unwrap()
                    .api
                    .requests[0]
                    .query
            ),
            "key=a%2Fb"
        );
    }
}
