use super::{
    AuthKind, BodyKind, Request, Response, SavedApi, Settings,
    assertions::{self, Verdict},
    expressions::Evaluation,
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{
    Client, Method,
    cookie::{CookieStore, Jar},
    header::{HeaderMap, HeaderName, HeaderValue},
};
use std::{
    collections::BTreeMap,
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
        evaluation: &Evaluation,
        cancel: &AtomicBool,
    ) -> Result<Response> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("创建 HTTP 运行时失败")?;
        runtime.block_on(async {
            let network=self.send(request,settings,evaluation,cancel);tokio::pin!(network);
            loop {ensure!(!cancel.load(Ordering::Relaxed),"请求已取消");tokio::select! {result=&mut network=>{ensure!(!cancel.load(Ordering::Relaxed),"请求已取消");return result},_=tokio::time::sleep(Duration::from_millis(15))=>{}}}
        })
    }
    async fn send(
        &self,
        request: &Request,
        settings: &Settings,
        evaluation: &Evaluation,
        cancel: &AtomicBool,
    ) -> Result<Response> {
        let started = Instant::now();
        let request = resolve(request, evaluation)?;
        let timeout = request.timeout_ms.unwrap_or(settings.timeout_ms);
        ensure!(timeout > 0, "超时必须大于 0");
        let jar = self.jar.lock().unwrap().clone();
        let mut url = reqwest::Url::parse(&request.url).context("请求地址无效")?;
        let mut client = Client::builder()
            .timeout(Duration::from_millis(timeout))
            .redirect(reqwest::redirect::Policy::none())
            .gzip(false)
            .brotli(false)
            .deflate(false)
            .retry(reqwest::retry::never());
        if url.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }) {
            client = client.no_proxy();
        }
        let client = client.build().context("创建 HTTP 客户端失败")?;
        ensure!(
            matches!(url.scheme(), "http" | "https"),
            "仅支持 HTTP 或 HTTPS 地址"
        );
        ensure!(
            url.username().is_empty() && url.password().is_none(),
            "请使用认证面板设置用户名和密码"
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
        if request.auth.kind == AuthKind::ApiKey && request.auth.in_query {
            url.query_pairs_mut()
                .append_pair(&request.auth.name, &request.auth.token);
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
            headers.append(
                HeaderName::from_bytes(field.name.as_bytes()).context("请求头名称无效")?,
                HeaderValue::from_str(&field.value).context("请求头值不能包含换行或控制字符")?,
            );
        }
        if !headers.contains_key("authorization") {
            let auth = match request.auth.kind {
                AuthKind::Basic => Some(format!(
                    "Basic {}",
                    STANDARD.encode(format!(
                        "{}:{}",
                        request.auth.username, request.auth.password
                    ))
                )),
                AuthKind::Bearer => Some(format!("Bearer {}", request.auth.token)),
                _ => None,
            };
            if let Some(value) = auth {
                headers.insert(
                    "authorization",
                    HeaderValue::from_str(&value).context("认证值无效")?,
                );
            }
        }
        if request.auth.kind == AuthKind::ApiKey && !request.auth.in_query {
            headers.insert(
                HeaderName::from_bytes(request.auth.name.as_bytes()).context("API Key 名称无效")?,
                HeaderValue::from_str(&request.auth.token).context("API Key 值无效")?,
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
        let follow = request
            .follow_redirects
            .unwrap_or(settings.follow_redirects);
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
            let mut sent_body = None;
            if use_body {
                if let Some(content_type) = request.body.kind.content_type() {
                    if !headers.contains_key("content-type") {
                        builder = builder.header("content-type", content_type);
                    }
                }
                match request.body.kind {
                    BodyKind::None => (),
                    BodyKind::Text | BodyKind::Json | BodyKind::Xml | BodyKind::Html => {
                        sent_body = Some(request.body.text.clone());
                        builder = builder.body(request.body.text.clone());
                    }
                    BodyKind::Urlencoded => {
                        let text = super::query_string(&request.body.fields);
                        sent_body = Some(text.clone());
                        builder = builder.body(text);
                    }
                    BodyKind::Binary => {
                        let path = request.body.path.as_ref().context("请重新选择上传文件")?;
                        builder = builder.body(std::fs::read(path).context("读取上传文件失败")?);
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
                .map(|(k, v)| {
                    (
                        k.as_str().into(),
                        String::from_utf8_lossy(v.as_bytes()).into_owned(),
                    )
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
            if follow && matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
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
                        if request.auth.kind == AuthKind::ApiKey && !request.auth.in_query {
                            headers.remove(request.auth.name.as_str());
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
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| e.without_url())
                .context("读取响应失败")?
            {
                body.extend_from_slice(&chunk);
            }
            let body = decode_content(body, &content_encoding, cancel)?;
            return Ok(Response {
                status: status.as_u16(),
                status_text: status.canonical_reason().unwrap_or("").into(),
                headers: response_headers,
                body,
                duration_ms: started.elapsed().as_millis() as u64,
                url: url.into(),
                method: method.to_string(),
                sent_headers,
                sent_body,
            });
        }
        bail!("重定向未完成")
    }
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
            out.extend_from_slice(&buffer[..count]);
        }
        Ok(out)
    }
    for codec in encoding.split(',').map(str::trim).rev() {
        body = match codec.to_ascii_lowercase().as_str() {
            "" | "identity" => body,
            "gzip" | "x-gzip" => read(flate2::read::MultiGzDecoder::new(body.as_slice()), cancel)?,
            "br" => read(brotli::Decompressor::new(body.as_slice(), 65536), cancel)?,
            "deflate" => read(flate2::read::ZlibDecoder::new(body.as_slice()), cancel)
                .or_else(|_| read(flate2::read::DeflateDecoder::new(body.as_slice()), cancel))?,
            _ => bail!("不支持的响应 Content-Encoding：{codec}"),
        };
    }
    Ok(body)
}
pub fn resolve(request: &Request, evaluation: &Evaluation) -> Result<Request> {
    let mut out = request.clone();
    out.url = evaluation.expand(&request.url)?;
    for field in out
        .query
        .iter_mut()
        .chain(&mut out.headers)
        .chain(&mut out.body.fields)
    {
        if field.enabled {
            field.name = evaluation.expand(&field.name)?;
            field.value = evaluation.expand(&field.value)?;
        }
    }
    out.body.text = evaluation.expand(&out.body.text)?;
    out.auth.username = evaluation.expand(&out.auth.username)?;
    out.auth.password = evaluation.expand(&out.auth.password)?;
    out.auth.token = evaluation.expand(&out.auth.token)?;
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
    previous: &BTreeMap<String, Response>,
    stop_on_failure: bool,
    cancel: &AtomicBool,
) -> Vec<Step> {
    run_with_progress(
        session,
        api,
        requests,
        previous,
        stop_on_failure,
        cancel,
        |_| {},
    )
}
pub fn run_with_progress(
    session: &Session,
    api: &SavedApi,
    requests: Vec<Request>,
    previous: &BTreeMap<String, Response>,
    stop_on_failure: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&Step),
) -> Vec<Step> {
    let mut evaluation = Evaluation::new(api, previous);
    let mut steps = Vec::new();
    let mut failed_scenarios = std::collections::BTreeSet::new();
    // A new run cannot accidentally consume a response left over from an earlier run.
    for request in &requests {
        evaluation.insert(api.path(request), request, None);
    }
    for request in requests {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut scenarios = Vec::new();
        let mut parent = request.parent.as_ref();
        for _ in 0..api.containers.len() {
            let Some(container) = api.containers.iter().find(|c| Some(&c.id) == parent) else {
                break;
            };
            if container.kind == super::ContainerKind::Scenario {
                scenarios.push(container.id.clone());
            }
            parent = container.parent.as_ref();
        }
        if scenarios.iter().any(|id| failed_scenarios.contains(id)) {
            continue;
        }
        let result = session.execute(&request, &api.settings, &evaluation, cancel);
        let step = match result {
            Ok(response) => {
                evaluation.insert(api.path(&request), &request, Some(&response));
                let verdicts =
                    assertions::evaluate_all(&request.assertions, &response, &evaluation);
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
        if !step.passed() {
            failed_scenarios.extend(scenarios);
        }
        progress(&step);
        steps.push(step);
        if stop {
            break;
        }
    }
    steps
}
pub fn curl(request: &Request, evaluation: &Evaluation) -> Result<String> {
    let request = resolve(request, evaluation)?;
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
    match request.auth.kind {
        AuthKind::Basic => parts.extend([
            "-u".into(),
            quote(&format!(
                "{}:{}",
                request.auth.username, request.auth.password
            )),
        ]),
        AuthKind::Bearer => parts.extend([
            "-H".into(),
            quote(&format!("Authorization: Bearer {}", request.auth.token)),
        ]),
        AuthKind::ApiKey => {
            if request.auth.in_query {
                parts.extend([
                    "--url-query".into(),
                    quote(&format!("{}={}", request.auth.name, request.auth.token)),
                ]);
            } else {
                parts.extend([
                    "-H".into(),
                    quote(&format!("{}: {}", request.auth.name, request.auth.token)),
                ]);
            }
        }
        _ => (),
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
    if request.follow_redirects.unwrap_or(false) {
        parts.push("-L".into());
    }
    Ok(parts.join(" "))
}
