//! Local API definitions and saved request results.
use anyhow::{Context, Result, bail, ensure};
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, LazyLock},
};

pub mod assertions;
pub mod exchange;
pub mod preview;
mod request;
pub use request::{raw_header_text, request_address, updated_raw_headers};
pub mod transport;

pub fn id() -> String {
    format!("api-{:016x}", rand::random::<u64>())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub value: String,
    pub enabled: bool,
    pub secret: bool,
    pub name_encoded: bool,
    pub value_encoded: bool,
    pub file: bool,
    pub filename: String,
    pub content_type: String,
    #[serde(skip)]
    pub path: Option<PathBuf>,
}
impl Default for Field {
    fn default() -> Self {
        Self {
            name: String::new(),
            value: String::new(),
            enabled: true,
            secret: false,
            name_encoded: false,
            value_encoded: false,
            file: false,
            filename: String::new(),
            content_type: String::new(),
            path: None,
        }
    }
}
impl Field {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            ..Self::default()
        }
    }
    pub fn sensitive(&self) -> bool {
        self.secret
            || sensitive_name(&self.name)
            || self.name_encoded
                && url::form_urlencoded::parse(self.name.as_bytes())
                    .next()
                    .is_some_and(|(name, _)| sensitive_name(&name))
    }
    pub(crate) fn scrub(&mut self) {
        if self.sensitive() || self.file {
            self.value.clear();
        }
        self.path = None;
    }
}
pub fn sensitive_name(name: &str) -> bool {
    let normalized = name.to_ascii_lowercase().replace(['-', '_'], "");
    normalized.ends_with("password")
        || normalized.ends_with("token")
        || normalized.ends_with("secret")
        || matches!(
            normalized.as_str(),
            "authorization"
                | "proxyauthorization"
                | "cookie"
                | "setcookie"
                | "password"
                | "passwd"
                | "token"
                | "accesstoken"
                | "refreshtoken"
                | "apikey"
                | "xapikey"
                | "secret"
                | "clientsecret"
        )
}

fn variable_pattern() -> &'static Regex {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\$\{\s*(?:"(?:[^"\\]|\\.)*"|[A-Za-z_][A-Za-z0-9_]*)\s*\}"#).unwrap()
    });
    &PATTERN
}

fn variable_name(captures: &Captures<'_>) -> String {
    let reference = captures.get(0).unwrap().as_str();
    let name = reference[2..reference.len() - 1].trim();
    serde_json::from_str(name).unwrap_or_else(|_| name.to_string())
}

fn find_variable<'a>(variables: &'a [Field], name: &str) -> Option<&'a Field> {
    variables
        .iter()
        .rfind(|field| field.enabled && field.name == name)
}

pub fn expand_variables(text: &str, variables: &[Field]) -> Result<String> {
    let mut out = String::new();
    let mut previous = 0;
    for captures in variable_pattern().captures_iter(text) {
        let reference = captures.get(0).unwrap();
        let name = variable_name(&captures);
        let variable = find_variable(variables, &name)
            .with_context(|| format!("当前环境中没有启用变量“{name}”"))?;
        out.push_str(&text[previous..reference.start()]);
        out.push_str(&variable.value);
        previous = reference.end();
    }
    out.push_str(&text[previous..]);
    Ok(out)
}

fn references_sensitive_variable(text: &str, variables: &[Field]) -> bool {
    variable_pattern().captures_iter(text).any(|captures| {
        find_variable(variables, &variable_name(&captures)).is_some_and(Field::sensitive)
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BodyKind {
    #[default]
    None,
    Text,
    Json,
    Xml,
    Html,
    Urlencoded,
    Multipart,
    Binary,
}
impl BodyKind {
    pub const ALL: [Self; 8] = [
        Self::None,
        Self::Text,
        Self::Json,
        Self::Xml,
        Self::Html,
        Self::Urlencoded,
        Self::Multipart,
        Self::Binary,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "无正文",
            Self::Text => "文本",
            Self::Json => "JSON",
            Self::Xml => "XML",
            Self::Html => "HTML",
            Self::Urlencoded => "表单",
            Self::Multipart => "Multipart",
            Self::Binary => "二进制文件",
        }
    }
    pub fn content_type(self) -> Option<&'static str> {
        match self {
            Self::None | Self::Multipart => None,
            Self::Text => Some("text/plain"),
            Self::Json => Some("application/json"),
            Self::Xml => Some("application/xml"),
            Self::Html => Some("text/html"),
            Self::Urlencoded => Some("application/x-www-form-urlencoded"),
            Self::Binary => Some("application/octet-stream"),
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Body {
    pub kind: BodyKind,
    pub text: String,
    pub fields: Vec<Field>,
    pub secret: bool,
    #[serde(skip)]
    pub path: Option<PathBuf>,
    #[serde(skip)]
    pub binary: Option<Vec<u8>>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub method: String,
    pub url: String,
    pub path_params: Vec<Field>,
    pub query: Vec<Field>,
    pub headers: Vec<Field>,
    #[serde(skip)]
    pub raw_headers: Option<String>,
    pub body: Body,
    pub assertions: Vec<assertions::Assertion>,
    pub cookies: bool,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            id: id(),
            name: "新建请求".into(),
            parent: None,
            method: "GET".into(),
            url: String::new(),
            path_params: vec![],
            query: vec![],
            headers: vec![],
            raw_headers: None,
            body: Body::default(),
            assertions: vec![],
            cookies: true,
        }
    }
}
impl Request {
    pub fn uses_path_parameter(&self, name: &str) -> bool {
        path_parameter_slots(&self.url).any(|(_, parameter)| parameter == name)
    }

    fn resolve_url(&self, variables: &[Field]) -> Result<String> {
        if self.path_params.is_empty() {
            return expand_variables(&self.url, variables);
        }
        let mut url = String::new();
        let mut previous = 0;
        for (slot, name) in path_parameter_slots(&self.url) {
            let Some(field) = self.path_params.iter().find(|field| field.name == name) else {
                continue;
            };
            let value = expand_variables(&field.value, variables)?;
            ensure!(
                !value.trim().is_empty(),
                "请在 Params 中填写路径参数“{name}”"
            );
            ensure!(
                !matches!(value.as_str(), "." | ".."),
                "路径参数“{name}”不能是 . 或 .."
            );
            url.push_str(&self.url[previous..slot.start()]);
            url.push_str(&encode_component(&value).replace('+', "%20"));
            previous = slot.end();
        }
        url.push_str(&self.url[previous..]);
        expand_variables(&url, variables)
    }

    pub fn disk_snapshot(&self) -> Self {
        let mut out = self.clone();
        out.raw_headers = None;
        for field in out
            .query
            .iter_mut()
            .chain(&mut out.path_params)
            .chain(&mut out.headers)
            .chain(&mut out.body.fields)
        {
            field.scrub();
        }
        out.body.path = None;
        out.body.binary = None;
        if out.body.secret {
            out.body.text.clear();
        } else if out.body.kind == BodyKind::Json {
            if let Ok(mut value) = serde_json::from_str(&out.body.text) {
                scrub_json(&mut value);
                out.body.text = serde_json::to_string_pretty(&value).unwrap_or_default();
            } else {
                out.body.text.clear();
            }
        }
        out.url = scrub_url(&out);
        out
    }
    /// URL query is represented once: editor synchronization extracts it into rows.
    pub fn set_url(&mut self, value: &str) {
        let value = value.split('#').next().unwrap_or_default();
        if let Some((base, query)) = value.split_once('?') {
            self.url = base.into();
            self.query = parse_query(query.split('#').next().unwrap_or_default());
        } else {
            self.url = value.into();
        }
    }
}
fn path_parameter_slots(url: &str) -> impl Iterator<Item = (regex::Match<'_>, &str)> {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"{}|\{{([^{{}}]+)\}}",
            variable_pattern().as_str()
        ))
        .unwrap()
    });
    PATTERN
        .captures_iter(url)
        .filter_map(|captures| Some((captures.get(0)?, captures.get(1)?.as_str())))
}
fn scrub_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                if sensitive_name(key) {
                    *value = "".into();
                } else {
                    scrub_json(value);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for value in items {
                scrub_json(value);
            }
        }
        _ => (),
    }
}
fn scrub_url(request: &Request) -> String {
    let value = &request.url;
    if let Ok(mut url) = url::Url::parse(value) {
        let _ = url.set_username("");
        let _ = url.set_password(None);
        let query: Vec<_> = url
            .query_pairs()
            .map(|(k, v)| {
                (
                    k.to_string(),
                    if sensitive_name(&k) {
                        String::new()
                    } else {
                        v.to_string()
                    },
                )
            })
            .collect();
        if url.query().is_some() {
            url.query_pairs_mut().clear().extend_pairs(query);
        }
        if !request.path_params.is_empty()
            && let Some((_, authority_and_path)) = value.split_once("://")
            && let Some(start) = authority_and_path.find(['/', '?', '#'])
        {
            let path = authority_and_path[start..]
                .split(['?', '#'])
                .next()
                .unwrap_or_default();
            if path.starts_with('/')
                && path_parameter_slots(path)
                    .any(|(_, name)| request.path_params.iter().any(|field| field.name == name))
            {
                return format!(
                    "{}{path}{}",
                    &url[..url::Position::BeforePath],
                    &url[url::Position::AfterPath..]
                );
            }
        }
        url.into()
    } else {
        value.clone()
    }
}
pub fn parse_query(text: &str) -> Vec<Field> {
    text.split('&')
        .filter(|s| !s.is_empty())
        .map(|part| {
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            Field {
                name: name.into(),
                value: value.into(),
                name_encoded: true,
                value_encoded: true,
                ..Field::default()
            }
        })
        .collect()
}
pub fn encode_component(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}
pub fn query_string(fields: &[Field]) -> String {
    fields
        .iter()
        .filter(|f| f.enabled)
        .map(|f| {
            format!(
                "{}={}",
                if f.name_encoded {
                    f.name.clone()
                } else {
                    encode_component(&f.name)
                },
                if f.value_encoded {
                    f.value.clone()
                } else {
                    encode_component(&f.value)
                }
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContainerKind {
    #[default]
    Project,
    Service,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub description: String,
    pub kind: ContainerKind,
}
impl Default for Container {
    fn default() -> Self {
        Self {
            id: id(),
            name: "新建项目".into(),
            parent: None,
            description: String::new(),
            kind: ContainerKind::Project,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Environment {
    pub id: String,
    pub name: String,
    pub variables: Vec<Field>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub methods: Vec<String>,
    pub follow_redirects: bool,
    pub timeout_ms: u64,
    #[serde(deserialize_with = "deserialize_response_view")]
    pub response_view: String,
}
impl Settings {
    pub const RESPONSE_VIEWS: [&'static str; 3] = ["pretty", "raw", "preview"];
}

fn deserialize_response_view<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let view = String::deserialize(deserializer)?;
    if Settings::RESPONSE_VIEWS.contains(&view.as_str()) {
        Ok(view)
    } else {
        Err(serde::de::Error::custom("默认响应视图无效"))
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            methods: ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"]
                .map(str::to_string)
                .to_vec(),
            follow_redirects: false,
            timeout_ms: 30_000,
            response_view: Self::RESPONSE_VIEWS[0].into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct History {
    pub id: String,
    pub timestamp: String,
    pub request: Request,
    pub status: Option<u16>,
    pub duration_ms: u64,
    pub outcome: String,
    pub output: Arc<RequestOutput>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedApi {
    pub requests: Vec<Request>,
    pub request_outputs: BTreeMap<String, Arc<RequestOutput>>,
    /// Outputs still backed by request snapshots in the workspace database.
    pub deferred_outputs: std::collections::BTreeSet<String>,
    pub containers: Vec<Container>,
    pub environments: Vec<Environment>,
    pub active_environment: Option<String>,
    pub active_request: Option<String>,
    pub open_tabs: Vec<String>,
    pub settings: Settings,
    pub request_pane_height: Option<f32>,
    pub response_headers_width: Option<f32>,
}
impl SavedApi {
    pub fn disk_snapshot(&self) -> Self {
        let mut out = self.clone();
        out.request_outputs.clear();
        out.deferred_outputs.clear();
        let names = self.environment_names();
        for (original, saved) in self.requests.iter().zip(&mut out.requests) {
            *saved = redact_request(original, &names);
        }
        for env in &mut out.environments {
            for field in &mut env.variables {
                field.scrub();
            }
        }
        out
    }
    pub(crate) fn environment_names(&self) -> std::collections::BTreeSet<String> {
        self.environments
            .iter()
            .flat_map(|e| e.variables.iter().map(|f| f.name.clone()))
            .collect()
    }
    pub fn current_environment(&self) -> Option<&Environment> {
        self.environments
            .iter()
            .find(|e| Some(&e.id) == self.active_environment.as_ref())
            .or_else(|| self.environments.first())
    }
    pub fn environment_variables(&self) -> &[Field] {
        self.current_environment()
            .map_or(&[], |e| e.variables.as_slice())
    }
    pub fn path(&self, request: &Request) -> Vec<String> {
        let mut path = vec![request.name.clone()];
        let mut parent = request.parent.as_ref();
        for _ in 0..self.containers.len() {
            let Some(container) = self.containers.iter().find(|c| Some(&c.id) == parent) else {
                break;
            };
            path.push(container.name.clone());
            parent = container.parent.as_ref();
        }
        path.reverse();
        path
    }
    fn validate_links(&self) -> Result<()> {
        let mut ids = std::collections::BTreeSet::new();
        for (id, parent) in self
            .containers
            .iter()
            .map(|c| (&c.id, c.parent.as_ref()))
            .chain(self.requests.iter().map(|r| (&r.id, r.parent.as_ref())))
        {
            ensure!(!id.is_empty() && ids.insert(id), "资源 ID 为空或重复");
            if let Some(parent) = parent {
                ensure!(
                    self.containers.iter().any(|c| &c.id == parent),
                    "资源的父级不存在"
                );
            }
        }
        for container in &self.containers {
            let mut parent = container.parent.as_ref();
            for _ in 0..=self.containers.len() {
                if parent.is_none() {
                    break;
                }
                ensure!(parent != Some(&container.id), "资源目录不能循环引用");
                parent = self
                    .containers
                    .iter()
                    .find(|c| Some(&c.id) == parent)
                    .and_then(|c| c.parent.as_ref());
            }
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        self.validate_links()?;
        for container in &self.containers {
            match container.kind {
                ContainerKind::Project => {
                    ensure!(container.parent.is_none(), "项目只能位于请求库根级")
                }
                ContainerKind::Service => ensure!(
                    self.containers.iter().any(|parent| {
                        Some(&parent.id) == container.parent.as_ref()
                            && parent.kind == ContainerKind::Project
                    }),
                    "服务文件夹必须直接属于项目，服务下只能创建请求"
                ),
            }
        }
        for request in &self.requests {
            ensure!(request.parent.is_some(), "请求必须属于项目或服务文件夹");
        }
        Ok(())
    }
    pub fn run_order(&self, container_id: &str) -> Result<Vec<Request>> {
        self.validate()?;
        self.containers
            .iter()
            .find(|c| c.id == container_id)
            .context("目录不存在")?;
        enum Child<'a> {
            Request(&'a Request),
            Service(&'a Container),
        }
        let mut children = Vec::new();
        let services = self
            .containers
            .iter()
            .filter(|c| c.parent.as_deref() == Some(container_id));
        let mut groups: HashMap<_, Vec<_>> = services
            .clone()
            .map(|s| (s.id.as_str(), Vec::new()))
            .collect();
        for request in &self.requests {
            let Some(parent) = request.parent.as_deref() else {
                continue;
            };
            if parent == container_id {
                children.push(Child::Request(request));
            } else if let Some(group) = groups.get_mut(parent) {
                group.push(request);
            }
        }
        // A direct request precedes an equally named service. Preserve insertion order on ties.
        children.extend(services.map(Child::Service));
        children.sort_by_key(|child| match child {
            Child::Request(r) => r.name.as_str(),
            Child::Service(c) => c.name.as_str(),
        });
        let mut out = Vec::new();
        for child in children {
            match child {
                Child::Request(request) => out.push(request.clone()),
                Child::Service(service) => {
                    let mut group = groups.remove(service.id.as_str()).unwrap();
                    group.sort_by_key(|r| &r.name);
                    out.extend(group.into_iter().cloned());
                }
            }
        }
        Ok(out)
    }
    pub fn move_resource(&mut self, resource: &str, parent: Option<String>) -> Result<()> {
        let previous = std::mem::replace(self.resource_parent_mut(resource)?, parent);
        if let Err(error) = self.validate() {
            *self.resource_parent_mut(resource)? = previous;
            return Err(error);
        }
        Ok(())
    }

    fn resource_parent_mut(&mut self, id: &str) -> Result<&mut Option<String>> {
        if let Some(request) = self.requests.iter_mut().find(|request| request.id == id) {
            return Ok(&mut request.parent);
        }
        self.containers
            .iter_mut()
            .find(|c| c.id == id)
            .map(|c| &mut c.parent)
            .context("资源不存在")
    }

    pub fn duplicate_resource(&mut self, resource: &str) -> Result<String> {
        let mut ids = vec![resource.to_string()];
        for _ in 0..self.containers.len() {
            let next: Vec<_> = self
                .containers
                .iter()
                .filter(|c| {
                    c.parent.as_ref().is_some_and(|p| ids.contains(p)) && !ids.contains(&c.id)
                })
                .map(|c| c.id.clone())
                .collect();
            if next.is_empty() {
                break;
            }
            ids.extend(next);
        }
        let requests: Vec<_> = self
            .requests
            .iter()
            .filter(|r| ids.contains(&r.id) || r.parent.as_ref().is_some_and(|p| ids.contains(p)))
            .cloned()
            .collect();
        let containers: Vec<_> = self
            .containers
            .iter()
            .filter(|c| ids.contains(&c.id))
            .cloned()
            .collect();
        ensure!(
            !requests.is_empty() || !containers.is_empty(),
            "复制资源不存在"
        );
        let remap: BTreeMap<_, _> = requests
            .iter()
            .map(|r| r.id.clone())
            .chain(containers.iter().map(|c| c.id.clone()))
            .map(|old| (old, id()))
            .collect();
        let new_root = remap[resource].clone();
        for mut c in containers {
            if c.id == resource {
                c.name.push_str(" 副本");
            }
            c.id = remap[&c.id].clone();
            c.parent = c.parent.map(|p| remap.get(&p).cloned().unwrap_or(p));
            self.containers.push(c);
        }
        for mut r in requests {
            if r.id == resource {
                r.name.push_str(" 副本");
            }
            r.id = remap[&r.id].clone();
            r.parent = r.parent.map(|p| remap.get(&p).cloned().unwrap_or(p));
            self.requests.push(r);
        }
        Ok(new_root)
    }
    pub fn remove_resource(&mut self, resource: &str) -> Result<()> {
        ensure!(
            self.containers.iter().any(|item| item.id == resource)
                || self.requests.iter().any(|item| item.id == resource),
            "资源不存在"
        );
        let mut ids = vec![resource.to_string()];
        for _ in 0..self.containers.len() {
            let more: Vec<_> = self
                .containers
                .iter()
                .filter(|c| {
                    c.parent.as_ref().is_some_and(|p| ids.contains(p)) && !ids.contains(&c.id)
                })
                .map(|c| c.id.clone())
                .collect();
            if more.is_empty() {
                break;
            }
            ids.extend(more);
        }
        let selected =
            |r: &Request| ids.contains(&r.id) || r.parent.as_ref().is_some_and(|p| ids.contains(p));
        self.requests.retain(|r| !selected(r));
        self.request_outputs
            .retain(|id, _| self.requests.iter().any(|r| &r.id == id));
        self.deferred_outputs
            .retain(|id| self.requests.iter().any(|r| &r.id == id));
        self.containers.retain(|c| !ids.contains(&c.id));
        self.open_tabs
            .retain(|id| self.requests.iter().any(|r| &r.id == id));
        if !self
            .requests
            .iter()
            .any(|r| Some(&r.id) == self.active_request.as_ref())
        {
            self.active_request = self.open_tabs.last().cloned();
        }
        Ok(())
    }
}
fn redact_request(request: &Request, names: &std::collections::BTreeSet<String>) -> Request {
    let mut saved = request.disk_snapshot();
    preserve_references(request, &mut saved, names);
    saved
}

fn preserve_references(
    original: &Request,
    saved: &mut Request,
    names: &std::collections::BTreeSet<String>,
) {
    let safe = |value: &str| {
        let reference = value
            .strip_prefix("Basic ")
            .or_else(|| value.strip_prefix("Bearer "))
            .unwrap_or(value);
        variable_pattern()
            .captures(reference)
            .filter(|captures| captures.get(0).unwrap().as_str() == reference)
            .is_some_and(|captures| names.contains(&variable_name(&captures)))
    };
    for (from, to) in original
        .headers
        .iter()
        .chain(&original.query)
        .chain(&original.path_params)
        .chain(&original.body.fields)
        .zip(
            saved
                .headers
                .iter_mut()
                .chain(&mut saved.query)
                .chain(&mut saved.path_params)
                .chain(&mut saved.body.fields),
        )
    {
        if from.sensitive() && safe(&from.value) {
            to.value = from.value.clone();
        }
    }
    if !original.body.secret && original.body.kind == BodyKind::Json {
        if let (Ok(from), Ok(mut to)) = (
            serde_json::from_str::<serde_json::Value>(&original.body.text),
            serde_json::from_str::<serde_json::Value>(&saved.body.text),
        ) {
            fn restore(
                from: &serde_json::Value,
                to: &mut serde_json::Value,
                safe: &impl Fn(&str) -> bool,
            ) {
                match (from, to) {
                    (serde_json::Value::Object(a), serde_json::Value::Object(b)) => {
                        for (key, value) in a {
                            if let Some(target) = b.get_mut(key) {
                                if sensitive_name(key) && value.as_str().is_some_and(safe) {
                                    *target = value.clone();
                                } else {
                                    restore(value, target, safe);
                                }
                            }
                        }
                    }
                    (serde_json::Value::Array(a), serde_json::Value::Array(b)) => {
                        for (a, b) in a.iter().zip(b) {
                            restore(a, b, safe)
                        }
                    }
                    _ => (),
                }
            }
            restore(&from, &mut to, &safe);
            saved.body.text = serde_json::to_string_pretty(&to).unwrap_or_default();
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestOutput {
    pub response: Option<Response>,
    pub verdicts: Vec<assertions::Verdict>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    #[serde(
        serialize_with = "response_bytes::serialize",
        deserialize_with = "deserialize_response_body"
    )]
    pub body: Arc<[u8]>,
    pub duration_ms: u64,
    pub url: String,
    pub sent_headers: Vec<Field>,
}

fn deserialize_response_body<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Arc<[u8]>, D::Error> {
    response_bytes::deserialize(deserializer).map(Arc::from)
}

pub(crate) mod response_bytes {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserializer, Serializer, de};

    pub(crate) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&base64::display::Base64Display::new(bytes, &STANDARD))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        struct Base64Body;

        impl<'de> de::Visitor<'de> for Base64Body {
            type Value = Vec<u8>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a base64 string")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                STANDARD.decode(value).map_err(E::custom)
            }
        }

        deserializer.deserialize_str(Base64Body)
    }
}
impl Response {
    pub fn media_type(&self) -> &str {
        self.headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .and_then(|(_, value)| value.split(';').next())
            .unwrap_or_default()
            .trim()
    }

    pub fn header(&self, name: &str) -> String {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
    pub fn text(&self) -> String {
        self.text_prefix(self.body.len())
    }

    pub fn text_prefix(&self, max_bytes: usize) -> String {
        let content_type = self.header("content-type");
        let charset = content_type
            .split(';')
            .find_map(|p| {
                p.split_once('=')
                    .filter(|(key, _)| key.trim().eq_ignore_ascii_case("charset"))
                    .map(|(_, value)| value.trim())
            })
            .unwrap_or("utf-8")
            .trim_matches(['\'', '"']);
        let encoding =
            encoding_rs::Encoding::for_label(charset.as_bytes()).unwrap_or(encoding_rs::UTF_8);
        encoding
            .decode(&self.body[..self.body.len().min(max_bytes)])
            .0
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_the_available_default_views() {
        for view in Settings::RESPONSE_VIEWS {
            let settings = Settings {
                response_view: view.into(),
                ..Settings::default()
            };
            let value = serde_json::to_value(&settings).unwrap();
            assert_eq!(serde_json::from_value::<Settings>(value).unwrap(), settings);
        }
        let mut value = serde_json::to_value(Settings::default()).unwrap();
        value["response_view"] = "hex".into();
        assert!(serde_json::from_value::<Settings>(value).is_err());
    }

    #[test]
    fn hierarchy_requires_projects_and_limits_services_to_request_children() {
        let project = Container::default();
        let service = Container {
            parent: Some(project.id.clone()),
            kind: ContainerKind::Service,
            ..Container::default()
        };
        let request = Request {
            parent: Some(service.id.clone()),
            ..Request::default()
        };
        let mut api = SavedApi {
            containers: vec![project.clone(), service.clone()],
            requests: vec![request.clone()],
            ..SavedApi::default()
        };
        let other_project = Container::default();
        api.containers.push(other_project.clone());
        api.validate().unwrap();
        for (resource, parent) in [
            (&request.id, None),
            (&service.id, None),
            (&service.id, Some(service.id.clone())),
            (&project.id, Some(service.id.clone())),
            (&project.id, Some(other_project.id.clone())),
        ] {
            let before = api.clone();
            assert!(api.move_resource(resource, parent).is_err());
            assert_eq!(api, before);
        }
        let mut nested = service.clone();
        nested.id = id();
        nested.parent = Some(service.id.clone());
        api.containers.push(nested);
        assert!(api.validate().is_err());
    }
    #[test]
    fn batch_order_mixes_direct_requests_and_services_stably_and_validates_the_whole_library() {
        let project = Container::default();
        let service = Container {
            kind: ContainerKind::Service,
            name: "B".into(),
            parent: Some(project.id.clone()),
            ..Default::default()
        };
        let other = Container::default();
        let request = |id: &str, name: &str, parent: &Container| Request {
            id: id.into(),
            name: name.into(),
            parent: Some(parent.id.clone()),
            ..Default::default()
        };
        let mut api = SavedApi {
            requests: vec![
                request("last", "Z", &project),
                request("tie-1", "Y", &service),
                request("direct", "B", &project),
                request("unrelated", "A", &other),
                request("nested", "A", &service),
                request("tie-2", "Y", &service),
            ],
            containers: vec![project.clone(), service.clone(), other],
            ..Default::default()
        };
        let ids = |id: &str| {
            api.run_order(id)
                .unwrap()
                .into_iter()
                .map(|r| r.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&project.id),
            ["direct", "nested", "tie-1", "tie-2", "last"]
        );
        assert_eq!(ids(&service.id), ["nested", "tie-1", "tie-2"]);
        assert!(api.run_order("missing").is_err());
        api.requests[3].parent = Some("missing".into());
        assert!(api.run_order(&project.id).is_err());
    }
    #[test]
    fn snapshot_and_resource_operations() {
        let mut api = SavedApi::default();
        let root = Container::default();
        let root_id = root.id.clone();
        api.containers.push(root);
        let mut r = Request {
            url: "https://user:PASSWORD@example.test/?token=TOKEN&x=1".into(),
            parent: Some(root_id.clone()),
            ..Request::default()
        };
        r.headers.push(Field::new("Authorization", "BEARER"));
        r.body = Body {
            kind: BodyKind::Json,
            text: r#"{"password":"BODY_SECRET","x":12}"#.into(),
            ..Body::default()
        };
        let request_id = r.id.clone();
        api.requests.push(r);
        let snapshot = serde_json::to_string(&api.disk_snapshot().requests).unwrap();
        for secret in ["PASSWORD", "TOKEN", "BEARER", "BODY_SECRET"] {
            assert!(!snapshot.contains(secret), "{secret}");
        }
        assert!(snapshot.contains("12"));
        assert!(api.move_resource(&root_id, Some(root_id.clone())).is_err());
        assert_eq!(api.run_order(&root_id).unwrap()[0].id, request_id);
        api.remove_resource(&root_id).unwrap();
        assert!(api.requests.is_empty());
    }
    #[test]
    fn encoding_preserves_duplicates_and_existing_escapes() {
        let fields = parse_query("x=a%2Fb&x=c+d&flag");
        assert_eq!(query_string(&fields), "x=a%2Fb&x=c+d&flag=");
        assert_eq!(
            query_string(&[Field::new("中文", "a/b c")]),
            "%E4%B8%AD%E6%96%87=a%2Fb+c"
        );
    }
    #[test]
    fn variable_references_survive_redaction_move_and_copy() {
        let mut api = SavedApi::default();
        let project = Container {
            name: "Project".into(),
            ..Container::default()
        };
        let parent = project.id.clone();
        api.containers.push(project);
        api.environments.push(Environment {
            id: id(),
            name: "Local".into(),
            variables: vec![Field {
                secret: true,
                ..Field::new("credentials", "PRIVATE_VALUE")
            }],
        });
        let create = Request {
            name: "Create".into(),
            parent: Some(parent.clone()),
            headers: vec![Field::new("Authorization", "Bearer ${credentials}")],
            ..Request::default()
        };
        let get = Request {
            name: "Get".into(),
            parent: Some(parent.clone()),
            url: "http://example.test/${item}".into(),
            ..Request::default()
        };
        let get_id = get.id.clone();
        let create_id = create.id.clone();
        api.requests = vec![create, get];
        let snapshot = api.disk_snapshot();
        assert_eq!(
            snapshot.requests[0].headers[0].value,
            "Bearer ${credentials}"
        );
        assert!(
            !serde_json::to_string(&(&snapshot.requests, &snapshot.environments[0].variables))
                .unwrap()
                .contains("PRIVATE_VALUE")
        );
        assert!(api.move_resource(&create_id, None).is_err());
        let service = Container {
            kind: ContainerKind::Service,
            name: "Folder".into(),
            parent: Some(parent.clone()),
            ..Container::default()
        };
        let service_id = service.id.clone();
        api.containers.push(service);
        api.move_resource(&create_id, Some(service_id)).unwrap();
        assert_eq!(api.requests[1].url, "http://example.test/${item}");
        api.move_resource(&create_id, Some(parent.clone())).unwrap();
        let copy = api.duplicate_resource(&parent).unwrap();
        api.validate().unwrap();
        let copied = api
            .requests
            .iter()
            .find(|r| r.parent.as_ref() == Some(&copy) && r.name == "Get")
            .unwrap();
        assert_ne!(copied.id, get_id);
        assert_eq!(copied.url, api.requests[1].url);
    }
    #[test]
    fn request_snapshot_redacts_explicit_and_encoded_sensitive_fields() {
        let request = Request {
            id: "example".into(),
            name: "Example".into(),
            method: "POST".into(),
            url: "https://example.test".into(),
            cookies: false,
            query: vec![Field {
                name_encoded: true,
                ..Field::new("%74oken", "SYNTHETIC_TOKEN")
            }],
            headers: vec![Field {
                secret: true,
                ..Field::new("X-Internal", "SYNTHETIC_CUSTOM")
            }],
            ..Request::default()
        };
        let saved = serde_json::to_value(request.disk_snapshot()).unwrap();
        assert_eq!(saved["id"], "example");
        assert_eq!(saved["method"], "POST");
        assert_eq!(saved["url"], "https://example.test/");
        assert_eq!(saved["cookies"], false);
        assert_eq!(saved["query"][0]["value"], "");
        assert_eq!(saved["headers"][0]["value"], "");
        assert_eq!(saved["headers"][0]["secret"], true);
    }
    #[test]
    fn json_secret_templates_survive_but_unfinished_secret_bodies_never_persist() {
        let mut api = SavedApi::default();
        api.environments.push(Environment {
            id: id(),
            name: "Local".into(),
            variables: vec![Field {
                secret: true,
                ..Field::new("password", "SESSION_VALUE")
            }],
        });
        api.requests.push(Request{body:Body{kind:BodyKind::Json,text:r#"{"password":"${password}","token":"LITERAL_SECRET","nested":{"password":"${password}"}}"#.into(),..Body::default()},..Request::default()});
        let snapshot = api.disk_snapshot();
        assert!(snapshot.requests[0].body.text.contains("${password}"));
        let serialized =
            serde_json::to_string(&(&snapshot.requests, &snapshot.environments[0].variables))
                .unwrap();
        assert!(!serialized.contains("LITERAL_SECRET"));
        assert!(!serialized.contains("SESSION_VALUE"));
        api.requests[0].body.text = r#"{"password":"UNFINISHED_SECRET""#.into();
        assert!(api.disk_snapshot().requests[0].body.text.is_empty());
    }
}
