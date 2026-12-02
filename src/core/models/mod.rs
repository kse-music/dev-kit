use crate::workspace::protected::protect;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use reqwest::{Client, Url, header::HeaderValue};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub mod chat2db;
pub mod local;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelCatalog {
    pub remote: Vec<RemoteModel>,
    pub local: local::Authorization,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RemoteModel {
    pub id: String,
    pub name: String,
    pub registered_at: DateTime<Utc>,
    pub config: RemoteConfig,
    pub(crate) protected_key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteConfig {
    pub base_url: String,
    pub model: String,
    pub context_tokens: u32,
    pub output_tokens: u32,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.openai.com/v1".into(),
            model: String::new(),
            context_tokens: 256_000,
            output_tokens: 8_192,
        }
    }
}

impl RemoteConfig {
    pub fn endpoint(&self) -> Result<Url> {
        ensure!(valid_text(&self.model, 200), "请填写有效的模型 ID");
        ensure!(
            (1024..=10_000_000).contains(&self.context_tokens),
            "上下文窗口须为 1024–10000000 Token"
        );
        ensure!(
            (256..=8192).contains(&self.output_tokens) && self.output_tokens < self.context_tokens,
            "最大输出须为 256–8192 Token，且小于上下文窗口"
        );
        ensure!(valid_text(&self.base_url, 2048), "模型 Base URL 无效");
        let mut url = Url::parse(&self.base_url).context("模型 Base URL 无效")?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "模型地址须使用 HTTP 或 HTTPS，且不得包含凭据、查询或片段"
        );
        let path = format!("{}/chat/completions", url.path().trim_end_matches('/'));
        url.set_path(&path);
        Ok(url)
    }
}

fn valid_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

impl RemoteModel {
    pub fn has_key(&self) -> bool {
        self.protected_key.is_some()
    }

    pub fn connection_key(&self, workspace: &Path) -> Result<Zeroizing<Vec<u8>>> {
        let Some(key) = &self.protected_key else {
            return Ok(Zeroizing::new(Vec::new()));
        };
        let ciphertext = STANDARD.decode(key).context("模型 Key 密文格式无效")?;
        protect(
            workspace,
            ciphertext,
            &key_binding(&self.id, &self.config.base_url)?,
            false,
        )
        .map(Zeroizing::new)
        .context("读取模型 Key 失败")
    }
}

fn key_binding(id: &str, base_url: &str) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&("DevKit/model-key/v1", id, base_url))?)
}

pub struct RemoteEdit {
    pub name: String,
    pub config: RemoteConfig,
    pub api_key: Zeroizing<String>,
    pub clear_key: bool,
}

impl RemoteEdit {
    pub fn requires_test(&self, previous: Option<&RemoteModel>) -> bool {
        previous.is_none_or(|model| model.config != self.config) || !self.api_key.is_empty()
    }

    fn validate(&self) -> Result<Url> {
        ensure!(valid_text(&self.name, 120), "请填写有效的模型名称");
        ensure!(
            self.api_key.len() <= 4096 && !self.api_key.chars().any(char::is_control),
            "API Key 格式无效"
        );
        ensure!(
            !(self.clear_key && !self.api_key.is_empty()),
            "不能同时替换和清除 API Key"
        );
        self.config.endpoint()
    }

    fn effective_key(
        &self,
        old: Option<&RemoteModel>,
        workspace: &Path,
    ) -> Result<Zeroizing<Vec<u8>>> {
        if !self.api_key.is_empty() || self.clear_key {
            return Ok(Zeroizing::new(self.api_key.as_bytes().to_vec()));
        }
        if let Some(old) = old {
            ensure!(
                !old.has_key() || old.config.base_url == self.config.base_url,
                "更换地址时请重新输入或清除 API Key"
            );
            return old.connection_key(workspace);
        }
        Ok(Zeroizing::new(Vec::new()))
    }

    fn test_binding(&self, old: Option<&RemoteModel>, key: &[u8]) -> Result<[u8; 32]> {
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(&(
            old.map(|model| &model.id),
            &self.config,
            self.clear_key,
        ))?);
        hash.update([0]);
        hash.update(key);
        Ok(hash.finalize().into())
    }

    pub async fn test(&self, old: Option<&RemoteModel>, workspace: &Path) -> Result<TestReceipt> {
        let endpoint = self.validate()?;
        let key = self.effective_key(old, workspace)?;
        let binding = self.test_binding(old, &key)?;
        let started = Instant::now();
        probe(endpoint, &self.config.model, &key).await?;
        Ok(TestReceipt {
            at: Instant::now(),
            elapsed: started.elapsed(),
            binding,
            used: std::cell::Cell::new(false),
        })
    }

    pub fn into_model(
        self,
        old: Option<&RemoteModel>,
        workspace: &Path,
        receipt: Option<&TestReceipt>,
    ) -> Result<RemoteModel> {
        self.validate()?;
        if self.requires_test(old) {
            let key = self.effective_key(old, workspace)?;
            let binding = self.test_binding(old, &key)?;
            let receipt = receipt
                .filter(|test| test.binding == binding && test.valid())
                .context("请先测试当前连接，并在通过后五分钟内保存")?;
            receipt.used.set(true);
        }
        let id = old.map_or_else(
            || uuid::Uuid::new_v4().to_string(),
            |model| model.id.clone(),
        );
        let protected_key = if !self.api_key.is_empty() {
            let binding = key_binding(&id, &self.config.base_url)?;
            let bytes = protect(workspace, self.api_key.as_bytes().to_vec(), &binding, true)
                .context("无法加密保存模型 Key")?;
            Some(STANDARD.encode(bytes))
        } else if self.clear_key {
            None
        } else {
            old.and_then(|model| model.protected_key.clone())
        };
        Ok(RemoteModel {
            id,
            name: self.name,
            registered_at: old.map_or_else(Utc::now, |model| model.registered_at),
            config: self.config,
            protected_key,
        })
    }
}

pub struct TestReceipt {
    at: Instant,
    pub elapsed: Duration,
    binding: [u8; 32],
    used: std::cell::Cell<bool>,
}

impl TestReceipt {
    pub fn valid(&self) -> bool {
        !self.used.get() && self.at.elapsed() < Duration::from_secs(300)
    }
}

async fn probe(endpoint: Url, model: &str, key: &[u8]) -> Result<()> {
    let body = post_completion(
        endpoint,
        key,
        &serde_json::json!({
            "model": model,
            "messages": [{"role":"user", "content":"DevKit model connection test. Reply OK."}],
            "max_completion_tokens": 256,
            "stream": false,
            "store": false,
        }),
        Duration::from_secs(25),
    )
    .await?;
    completion_text(&body)?;
    Ok(())
}

async fn post_completion(
    endpoint: Url,
    key: &[u8],
    payload: &serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Value> {
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(timeout)
        .build()?;
    let mut request = client.post(endpoint).json(payload);
    if !key.is_empty() {
        let mut authorization = Zeroizing::new(b"Bearer ".to_vec());
        authorization.extend_from_slice(key);
        let mut value = HeaderValue::from_bytes(&authorization).context("API Key 含非法字符")?;
        value.set_sensitive(true);
        request = request.header(reqwest::header::AUTHORIZATION, value);
    }
    let mut response = request
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .context("模型连接失败")?;
    ensure!(
        response.status().is_success(),
        "模型服务返回 HTTP {}",
        response.status().as_u16()
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)
        .context("读取模型响应失败")?
    {
        ensure!(
            bytes.len() + chunk.len() <= 256 * 1024,
            "模型响应超过 256 KiB"
        );
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("模型返回的 JSON 格式无效"))
}

fn completion_text(body: &serde_json::Value) -> Result<&str> {
    let message = &body["choices"][0]["message"];
    ensure!(
        message["tool_calls"].is_null()
            || message["tool_calls"].as_array().is_some_and(Vec::is_empty),
        "模型返回了工具调用"
    );
    ensure!(message["function_call"].is_null(), "模型返回了工具调用");
    message["content"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .context("模型没有返回有效文本")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    fn edit(address: &str, key: &str) -> RemoteEdit {
        RemoteEdit {
            name: "Fixture".into(),
            config: RemoteConfig {
                base_url: address.into(),
                model: "fixture-model".into(),
                ..RemoteConfig::default()
            },
            api_key: Zeroizing::new(key.into()),
            clear_key: false,
        }
    }

    #[tokio::test]
    async fn http_model_can_connect_and_save_with_a_fresh_receipt() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut header = String::new();
            while !header.ends_with("\r\n\r\n") {
                assert_ne!(stream.read_line(&mut header).await.unwrap(), 0);
            }
            assert!(header.starts_with("POST /v1/chat/completions HTTP/1.1"));
            assert!(header.contains("authorization: Bearer synthetic-model-key"));
            let length = header
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; length];
            stream.read_exact(&mut body).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["model"], "fixture-model");
            assert_eq!(
                body["messages"],
                serde_json::json!([{"role":"user", "content":"DevKit model connection test. Reply OK."}])
            );
            assert_eq!(body["store"], false);
            assert!(body.get("tools").is_none());
            let output = br#"{"choices":[{"message":{"content":"OK"}}]}"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        output.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stream.write_all(output).await.unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let store = crate::workspace::Store::at(directory.path().join("workspace.sqlite3"));
        let configured = || edit(&address, "synthetic-model-key");
        assert!(configured().into_model(None, store.path(), None).is_err());
        let receipt = configured().test(None, store.path()).await.unwrap();
        server.await.unwrap();
        let expired = TestReceipt {
            at: Instant::now() - Duration::from_secs(300),
            elapsed: receipt.elapsed,
            binding: receipt.binding,
            used: std::cell::Cell::new(false),
        };
        assert!(
            configured()
                .into_model(None, store.path(), Some(&expired))
                .is_err()
        );
        let mut changed = configured();
        changed.config.output_tokens -= 1;
        assert!(changed.config.endpoint().is_ok());
        assert!(
            changed
                .into_model(None, store.path(), Some(&receipt))
                .is_err()
        );
        assert!(
            edit(&address, "different-key")
                .into_model(None, store.path(), Some(&receipt))
                .is_err()
        );
        let model = configured()
            .into_model(None, store.path(), Some(&receipt))
            .unwrap();
        assert!(
            configured()
                .into_model(None, store.path(), Some(&receipt))
                .is_err()
        );
        let mut workspace = crate::workspace::Workspace::default();
        workspace.models.remote.push(model);
        store.save(&workspace).unwrap();
        let bytes = std::fs::read(store.path()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("synthetic-model-key"));
        let saved = store.load().unwrap();
        let original = &saved.models.remote[0];
        assert_eq!(original.config.base_url, address);
        assert_eq!(
            &*original.connection_key(store.path()).unwrap(),
            b"synthetic-model-key"
        );
        let mut moved = original.clone();
        moved.config.base_url = "https://other.example.test/v1".into();
        assert!(moved.connection_key(store.path()).is_err());
        let mut moved = edit("https://other.example.test/v1", "");
        assert!(moved.effective_key(Some(original), store.path()).is_err());
        moved.clear_key = true;
        assert!(
            moved
                .effective_key(Some(original), store.path())
                .unwrap()
                .is_empty()
        );
        let renamed = edit(&address, "")
            .into_model(Some(original), store.path(), None)
            .unwrap();
        assert_eq!(renamed.registered_at, original.registered_at);
        assert!(renamed.has_key());
    }

    #[test]
    fn validates_model_endpoint_and_token_budget() {
        for endpoint in [
            "http://user:secret@example.test/v1",
            "https://user:secret@example.test/v1",
            "https://example.test/v1?key=secret",
            "https://example.test/v1#fragment",
            "ftp://example.test/v1",
            "file:///tmp/a",
        ] {
            assert!(edit(endpoint, "").config.endpoint().is_err());
        }
        for base_url in ["http://127.0.0.1:11434/v1", "https://example.test/v1"] {
            let endpoint = edit(base_url, "").config.endpoint().unwrap();
            assert_eq!(endpoint.as_str(), format!("{base_url}/chat/completions"));
        }
        let mut config = RemoteConfig {
            base_url: "http://example.test/v1".into(),
            model: "fixture-model".into(),
            ..Default::default()
        };
        assert_eq!(
            config.endpoint().unwrap().as_str(),
            "http://example.test/v1/chat/completions"
        );
        config.context_tokens = config.output_tokens;
        assert!(config.endpoint().is_err());
    }
}
