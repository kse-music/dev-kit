use super::{
    BodyKind, Field, History, Request, RequestOutput, Response, SavedApi, Settings,
    assertions::{self, Verdict},
    expand_variables, references_sensitive_variable,
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    Client, Method, Url,
    cookie::{CookieStore, Jar},
    header::{HeaderMap, HeaderName, HeaderValue},
};
use tokio::runtime::{Builder, Runtime};

#[derive(Default)]
struct HttpTransport {
    clients: HttpClients,
    runtime: Option<Runtime>,
}

impl HttpTransport {
    fn execute(
        &mut self,
        session: &Session,
        request: &Request,
        settings: &Settings,
        variables: &[Field],
        cancel: &AtomicBool,
    ) -> Result<Response> {
        let runtime = match &self.runtime {
            Some(runtime) => runtime,
            None => self.runtime.insert(
                Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .context("创建 HTTP 运行时失败")?,
            ),
        };
        let clients = &mut self.clients;
        runtime.block_on(async {
            let network = session.send(clients, request, settings, variables, cancel);
            tokio::pin!(network);
            loop {
                ensure!(!cancel.load(Ordering::Relaxed), "请求已取消");
                tokio::select! {
                    result = &mut network => {
                        ensure!(!cancel.load(Ordering::Relaxed), "请求已取消");
                        return result;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(15)) => {}
                }
            }
        })
    }
}

#[derive(Default)]
struct HttpClients {
    direct: Option<Client>,
    system_proxy: Option<Client>,
}

impl HttpClients {
    fn for_initial_url(&mut self, url: &Url, timeout_ms: u64) -> Result<&Client> {
        let direct = url.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        let slot = if direct {
            &mut self.direct
        } else {
            &mut self.system_proxy
        };
        if let Some(client) = slot {
            return Ok(client);
        }
        let mut builder = Client::builder()
            .timeout(Duration::from_millis(timeout_ms))
            .redirect(reqwest::redirect::Policy::none())
            .gzip(false)
            .brotli(false)
            .deflate(false)
            .retry(reqwest::retry::never());
        if direct {
            builder = builder.no_proxy();
        }
        Ok(slot.insert(builder.build().context("创建 HTTP 客户端失败")?))
    }
}
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Session {
    jar: Mutex<Arc<Jar>>,
    cookies: Mutex<Vec<(String, String)>>,
}
impl Session {
    pub fn clear_cookies(&self) {
        *self.jar.lock().unwrap() = Arc::new(Jar::default());
        self.cookies.lock().unwrap().clear();
    }
    pub fn cookie_entries(&self) -> Vec<(String, String)> {
        self.cookies.lock().unwrap().clone()
    }
    pub fn add_cookie(&self, url: &str, value: &str) -> Result<()> {
        let url = reqwest::Url::parse(url).context("Cookie 地址无效")?;
        ensure!(
            matches!(url.scheme(), "http" | "https"),
            "Cookie 地址仅支持 HTTP/HTTPS"
        );
        self.jar.lock().unwrap().add_cookie_str(value, &url);
        self.cookies
            .lock()
            .unwrap()
            .push((url.origin().ascii_serialization(), value.into()));
        Ok(())
    }
    /// Runs entirely on an OS worker thread. Dropping the future cancels active I/O.
    pub fn execute(
        &self,
        request: &Request,
        settings: &Settings,
        variables: &[Field],
        cancel: &AtomicBool,
    ) -> Result<Response> {
        HttpTransport::default().execute(self, request, settings, variables, cancel)
    }
    async fn send(
        &self,
        clients: &mut HttpClients,
        request: &Request,
        settings: &Settings,
        variables: &[Field],
        cancel: &AtomicBool,
    ) -> Result<Response> {
        let started = Instant::now();
        let request = resolve(request, variables)?;
        let timeout = settings.timeout_ms;
        ensure!(timeout > 0, "超时必须大于 0");
        let jar = self.jar.lock().unwrap().clone();
        let mut url = reqwest::Url::parse(&request.url).context("请求地址无效")?;
        let client = clients.for_initial_url(&url, timeout)?;
        ensure!(
            matches!(url.scheme(), "http" | "https"),
            "仅支持 HTTP 或 HTTPS 地址"
        );
        ensure!(
            url.username().is_empty() && url.password().is_none(),
            "请求地址不能包含用户名或密码，请使用请求头"
        );
        let query = super::query_string(&request.query);
        if !query.is_empty() {
            let existing = url.query().unwrap_or_default();
            url.set_query(Some(&if existing.is_empty() {
                query
            } else {
                format!("{existing}&{query}")
            }));
        }
        url.set_fragment(None);
        let mut method = Method::from_bytes(request.method.as_bytes()).context("HTTP 方法无效")?;
        let mut headers = HeaderMap::new();
        for field in request
            .headers
            .iter()
            .filter(|f| f.enabled && !f.name.is_empty())
        {
            ensure!(
                !field.name.eq_ignore_ascii_case("host")
                    && !field.name.eq_ignore_ascii_case("content-length"),
                "Host 和 Content-Length 由客户端生成"
            );
            let mut value =
                HeaderValue::from_str(&field.value).context("请求头值不能包含换行或控制字符")?;
            value.set_sensitive(field.sensitive());
            headers.append(
                HeaderName::from_bytes(field.name.as_bytes()).context("请求头名称无效")?,
                value,
            );
        }
        if !headers.contains_key("user-agent") {
            headers.insert("user-agent", HeaderValue::from_static("DevKit/0.1"));
        }
        if !headers.contains_key("accept") {
            headers.insert("accept", HeaderValue::from_static("*/*"));
        }
        if !headers.contains_key("accept-encoding") {
            headers.insert(
                "accept-encoding",
                HeaderValue::from_static("gzip, br, deflate"),
            );
        }
        let explicit_cookie = headers.contains_key("cookie");
        let mut use_body = request.body.kind != BodyKind::None && method != Method::HEAD;
        for hop in 0..=10 {
            ensure!(
                started.elapsed() < Duration::from_millis(timeout),
                "请求超时"
            );
            let mut current = headers.clone();
            if request.cookies && !explicit_cookie {
                if let Some(cookie) = jar.cookies(&url) {
                    current.insert("cookie", cookie);
                }
            }
            let host = url.host_str().context("地址缺少主机")?;
            let host = if let Some(port) = url.port() {
                format!("{host}:{port}")
            } else {
                host.into()
            };
            current.insert("host", HeaderValue::from_str(&host).context("主机名无效")?);
            let mut builder = client
                .request(method.clone(), url.clone())
                .headers(current)
                .timeout(Duration::from_millis(timeout).saturating_sub(started.elapsed()));
            if use_body {
                if let Some(content_type) = request.body.kind.content_type() {
                    if !headers.contains_key("content-type") {
                        builder = builder.header("content-type", content_type);
                    }
                }
                match request.body.kind {
                    BodyKind::None => (),
                    BodyKind::Text | BodyKind::Json | BodyKind::Xml | BodyKind::Html => {
                        builder = builder.body(request.body.text.clone());
                    }
                    BodyKind::Urlencoded => {
                        let text = super::query_string(&request.body.fields);
                        builder = builder.body(text);
                    }
                    BodyKind::Binary => {
                        let bytes = if let Some(bytes) = &request.body.binary {
                            bytes.clone()
                        } else {
                            let path = request.body.path.as_ref().context("请重新选择上传文件")?;
                            std::fs::read(path).context("读取上传文件失败")?
                        };
                        builder = builder.body(bytes);
                    }
                    BodyKind::Multipart => {
                        let mut form = reqwest::multipart::Form::new();
                        for field in request.body.fields.iter().filter(|f| f.enabled) {
                            if field.file {
                                let path = field.path.as_ref().context("请重新选择表单上传文件")?;
                                let filename = if field.filename.is_empty() {
                                    path.file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("upload.bin")
                                        .to_string()
                                } else {
                                    field.filename.clone()
                                };
                                let mut part = reqwest::multipart::Part::bytes(
                                    std::fs::read(path).context("读取表单文件失败")?,
                                )
                                .file_name(filename);
                                if !field.content_type.is_empty() {
                                    part = part
                                        .mime_str(&field.content_type)
                                        .context("文件媒体类型无效")?;
                                }
                                form = form.part(field.name.clone(), part);
                            } else {
                                form = form.text(field.name.clone(), field.value.clone());
                            }
                        }
                        builder = builder.multipart(form);
                    }
                }
            }
            let mut built = builder.build().context("构建请求失败")?;
            if let Some(length) = built.body().and_then(|b| b.as_bytes()).map(|b| b.len()) {
                built.headers_mut().insert(
                    "content-length",
                    HeaderValue::from_str(&length.to_string())?,
                );
            }
            let sent_headers = built
                .headers()
                .iter()
                .map(|(name, value)| Field {
                    secret: value.is_sensitive(),
                    ..Field::new(name.as_str(), String::from_utf8_lossy(value.as_bytes()))
                })
                .collect();
            let mut response = client
                .execute(built)
                .await
                .map_err(|e| e.without_url())
                .context("HTTP 传输失败")?;
            if request.cookies {
                let values: Vec<_> = response
                    .headers()
                    .get_all("set-cookie")
                    .iter()
                    .cloned()
                    .collect();
                jar.set_cookies(&mut values.iter(), &url);
                for value in values {
                    if let Ok(value) = value.to_str() {
                        self.cookies
                            .lock()
                            .unwrap()
                            .push((url.origin().ascii_serialization(), value.into()));
                    }
                }
            }
            let status = response.status();
            if settings.follow_redirects && matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
                if let Some(location) = response.headers().get("location") {
                    ensure!(hop < 10, "重定向次数超过 10 次");
                    let next = url
                        .join(location.to_str().context("重定向地址无效")?)
                        .context("重定向地址无效")?;
                    ensure!(
                        matches!(next.scheme(), "http" | "https"),
                        "重定向仅支持 HTTP/HTTPS"
                    );
                    if next.origin() != url.origin() {
                        headers.remove("authorization");
                        headers.remove("proxy-authorization");
                        headers.remove("cookie");
                        for field in request.headers.iter().filter(|field| field.sensitive()) {
                            headers.remove(field.name.as_str());
                        }
                    }
                    if status.as_u16() == 303 && method != Method::HEAD
                        || matches!(status.as_u16(), 301 | 302) && method == Method::POST
                    {
                        method = Method::GET;
                        use_body = false;
                        headers.remove("content-type");
                    }
                    url = next;
                    continue;
                }
            }
            let content_encoding = response
                .headers()
                .get("content-encoding")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            let response_headers = response
                .headers()
                .iter()
                .map(|(k, v)| {
                    (
                        k.as_str().into(),
                        String::from_utf8_lossy(v.as_bytes()).into_owned(),
                    )
                })
                .collect();
            let mut body = Vec::new();
            if let Some(length) = response.content_length() {
                ensure!(
                    length <= MAX_RESPONSE_BYTES as u64,
                    "响应正文超过 128 MiB 上限"
                );
            }
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| e.without_url())
                .context("读取响应失败")?
            {
                append_response_bytes(&mut body, &chunk)?;
            }
            let body = decode_content(body, &content_encoding, cancel)?;
            return Ok(Response {
                status: status.as_u16(),
                status_text: status.canonical_reason().unwrap_or("").into(),
                headers: response_headers,
                body: body.into(),
                duration_ms: started.elapsed().as_millis() as u64,
                url: url.into(),
                sent_headers,
            });
        }
        bail!("重定向未完成")
    }
}
const MAX_RESPONSE_BYTES: usize = 128 * 1024 * 1024;

fn append_response_bytes(body: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() <= MAX_RESPONSE_BYTES - body.len(),
        "响应正文超过 128 MiB 上限"
    );
    let needed = body.len() + bytes.len();
    if needed > body.capacity() {
        let capacity = (body.capacity() * 2).max(needed).min(MAX_RESPONSE_BYTES);
        body.try_reserve_exact(capacity - body.len())
            .context("无法分配响应缓冲区")?;
    }
    body.extend_from_slice(bytes);
    Ok(())
}

fn decode_content(mut body: Vec<u8>, encoding: &str, cancel: &AtomicBool) -> Result<Vec<u8>> {
    use std::io::Read;
    fn read(mut reader: impl Read, cancel: &AtomicBool) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut buffer = [0; 65536];
        loop {
            ensure!(!cancel.load(Ordering::Relaxed), "请求已取消");
            let count = reader.read(&mut buffer).context("响应正文解压失败")?;
            if count == 0 {
                break;
            }
            append_response_bytes(&mut out, &buffer[..count])?;
        }
        Ok(out)
    }
    for codec in encoding.split(',').map(str::trim).rev() {
        body = match codec.to_ascii_lowercase().as_str() {
            "" | "identity" => body,
            "gzip" | "x-gzip" => read(flate2::read::MultiGzDecoder::new(body.as_slice()), cancel)?,
            "br" => read(brotli::Decompressor::new(body.as_slice(), 65536), cancel)?,
            "deflate" => {
                read(flate2::read::ZlibDecoder::new(body.as_slice()), cancel).or_else(|error| {
                    if error.is::<std::io::Error>() {
                        read(flate2::read::DeflateDecoder::new(body.as_slice()), cancel)
                    } else {
                        Err(error)
                    }
                })?
            }
            _ => bail!("不支持的响应 Content-Encoding：{codec}"),
        };
    }
    Ok(body)
}
fn resolve(request: &Request, variables: &[Field]) -> Result<Request> {
    let mut out = request.clone();
    out.url = request.resolve_url(variables)?;
    for field in out
        .query
        .iter_mut()
        .chain(&mut out.headers)
        .chain(&mut out.body.fields)
    {
        if field.enabled {
            field.secret |= references_sensitive_variable(&field.name, variables)
                || references_sensitive_variable(&field.value, variables);
            field.name = expand_variables(&field.name, variables)?;
            field.value = expand_variables(&field.value, variables)?;
        }
    }
    out.body.text = expand_variables(&out.body.text, variables)?;
    Ok(out)
}
#[derive(Clone, Debug)]
pub struct Step {
    pub request: Request,
    pub response: Option<Response>,
    pub verdicts: Vec<Verdict>,
    pub error: Option<String>,
}
impl Step {
    pub fn history(&self) -> History {
        History {
            id: super::id(),
            timestamp: chrono::Local::now().to_rfc3339(),
            request: self.request.clone(),
            output: Arc::new(RequestOutput {
                response: self.response.clone(),
                verdicts: self.verdicts.clone(),
                error: self.error.clone(),
            }),
            status: self.response.as_ref().map(|r| r.status),
            duration_ms: self.response.as_ref().map(|r| r.duration_ms).unwrap_or(0),
            outcome: if self.passed() { "通过" } else { "失败" }.into(),
        }
    }

    pub fn passed(&self) -> bool {
        self.error.is_none()
            && self.verdicts.iter().all(|v| v.passed)
            && self.response.as_ref().is_some_and(|r| {
                if self.verdicts.is_empty() {
                    r.status < 400
                } else {
                    true
                }
            })
    }
}
pub fn run(
    session: &Session,
    api: &SavedApi,
    requests: Vec<Request>,
    stop_on_failure: bool,
    cancel: &AtomicBool,
) -> Vec<Step> {
    run_with_progress(session, api, requests, stop_on_failure, cancel, |_| {})
}
pub fn run_with_progress(
    session: &Session,
    api: &SavedApi,
    requests: Vec<Request>,
    stop_on_failure: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&Step),
) -> Vec<Step> {
    let mut steps = Vec::new();
    run_each_step(
        session,
        &api.settings,
        api.environment_variables(),
        requests,
        stop_on_failure,
        cancel,
        |step| {
            progress(&step);
            steps.push(step);
            true
        },
    );
    steps
}

/// Deliver completed responses by value. Returning false stops before the next request.
pub fn run_each_step(
    session: &Session,
    settings: &Settings,
    variables: &[Field],
    requests: Vec<Request>,
    stop_on_failure: bool,
    cancel: &AtomicBool,
    mut consume: impl FnMut(Step) -> bool,
) {
    let mut transport = HttpTransport::default();
    for request in requests {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let result = transport.execute(session, &request, settings, variables, cancel);
        let step = match result {
            Ok(response) => {
                let verdicts = assertions::evaluate_all(&request.assertions, &response, variables);
                Step {
                    request,
                    response: Some(response),
                    verdicts,
                    error: None,
                }
            }
            Err(error) => Step {
                request,
                response: None,
                verdicts: vec![],
                error: Some(format!("{error:#}")),
            },
        };
        let stop = stop_on_failure && !step.passed();
        if !consume(step) || stop {
            break;
        }
    }
}
pub fn curl(request: &Request, variables: &[Field]) -> Result<String> {
    let request = resolve(request, variables)?;
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let mut url = request.url.clone();
    let query = super::query_string(&request.query);
    if !query.is_empty() {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&query);
    }
    let mut parts = vec![
        "curl".into(),
        "-X".into(),
        quote(&request.method),
        quote(&url),
    ];
    for field in request.headers.iter().filter(|f| f.enabled) {
        parts.extend([
            "-H".into(),
            quote(&format!("{}: {}", field.name, field.value)),
        ]);
    }
    if let Some(content_type) = request.body.kind.content_type() {
        if !request
            .headers
            .iter()
            .any(|f| f.enabled && f.name.eq_ignore_ascii_case("content-type"))
        {
            parts.extend(["-H".into(), quote(&format!("Content-Type: {content_type}"))]);
        }
    }
    match request.body.kind {
        BodyKind::None => (),
        BodyKind::Urlencoded => parts.extend([
            "--data-raw".into(),
            quote(&super::query_string(&request.body.fields)),
        ]),
        BodyKind::Multipart => {
            for f in request.body.fields.iter().filter(|f| f.enabled) {
                let value = if f.file {
                    format!(
                        "@{}",
                        f.path.as_ref().context("请重新选择上传文件")?.display()
                    )
                } else {
                    f.value.clone()
                };
                parts.extend(["-F".into(), quote(&format!("{}={value}", f.name))]);
            }
        }
        BodyKind::Binary => parts.extend([
            "--data-binary".into(),
            quote(&format!(
                "@{}",
                request
                    .body
                    .path
                    .as_ref()
                    .context("请重新选择上传文件")?
                    .display()
            )),
        ]),
        _ => parts.extend(["--data-raw".into(), quote(&request.body.text)]),
    }
    Ok(parts.join(" "))
}
