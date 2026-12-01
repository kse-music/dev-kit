use futures::{channel::oneshot, future::BoxFuture};
use gpui_kit::http_client::{
    AsyncBody, HttpClient, Method, Request, Response, Url, http::HeaderValue,
};
use std::{io::Read, sync::Arc, time::Duration};

/// Supplies only document image GETs; request tools own their explicit network actions.
pub struct ImageHttp;
impl HttpClient for ImageHttp {
    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }
    fn proxy(&self) -> Option<&Url> {
        None
    }
    fn send(
        &self,
        request: Request<AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let method = request.method().clone();
        let address = request.uri().to_string();
        let (sender, receiver) = oneshot::channel();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<_> {
                anyhow::ensure!(method == Method::GET, "文档图片仅支持 GET");
                let url = Url::parse(&address)?;
                anyhow::ensure!(
                    matches!(url.scheme(), "http" | "https"),
                    "不支持此图片地址协议"
                );
                let response = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(20))
                    .build()?
                    .get(url)
                    .send()?;
                let status = response.status();
                let headers = response.headers().clone();
                let mut body = Vec::new();
                response.take(32 * 1024 * 1024 + 1).read_to_end(&mut body)?;
                anyhow::ensure!(body.len() <= 32 * 1024 * 1024, "图片超过 32 MiB 限制");
                let mut response = Response::builder()
                    .status(status)
                    .body(AsyncBody::from(body))?;
                *response.headers_mut() = headers;
                Ok(response)
            })();
            let _ = sender.send(result);
        });
        Box::pin(async move { receiver.await.map_err(anyhow::Error::from)? })
    }
}
pub fn client() -> Arc<dyn HttpClient> {
    Arc::new(ImageHttp)
}
