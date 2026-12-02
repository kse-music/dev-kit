mod edit;
pub(super) mod find;

use crate::database::catalog::{
    BrowseReply, BrowseRequest, CatalogEntry, ElasticsearchFind, ElasticsearchIndexOverview,
    ElasticsearchIndexRequest, TABLE_PAGE_SIZE,
};
use crate::database::nosql::editing::{WriteFailure, bounded_commit, write_failure};
use crate::database::nosql::{
    editable_data, execution, interruptible, json_cell, json_rows, no_cancel_connection, runtime,
    syntax_error,
};
use crate::database::{
    CancelAction, Cell, DatabaseDriver, ElasticsearchConfig, Execution, QUERY_TIMEOUT, ResultSet,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use reqwest::{Client, Method, Url};

pub(super) fn connect(
    config: &ElasticsearchConfig,
    password: &str,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    ensure!(
        !config.user.is_empty() || password.is_empty(),
        "使用 Elasticsearch 密码时请填写用户名"
    );
    let runtime = runtime()?;
    let host = if config.host.contains(':') && !config.host.starts_with('[') {
        format!("[{}]", config.host)
    } else {
        config.host.clone()
    };
    let base = Url::parse(&format!(
        "{}://{host}:{}/",
        if config.tls { "https" } else { "http" },
        config.port
    ))?;
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(QUERY_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()?;
    let driver = ElasticsearchDriver {
        runtime,
        client,
        base,
        user: config.user.clone(),
        password: password.into(),
    };
    let info = driver
        .runtime
        .block_on(driver.request(Method::GET, "/", None))
        .context("Elasticsearch 连接失败")?;
    let version = info["version"]["number"].as_str().unwrap_or("");
    let description = format!("Elasticsearch {version}");
    Ok((Box::new(driver), description, no_cancel_connection()))
}
struct ElasticsearchDriver {
    runtime: tokio::runtime::Runtime,
    client: Client,
    base: Url,
    user: String,
    password: String,
}
#[derive(Debug)]
struct HttpFailure {
    status: u16,
    reason: String,
}
impl std::fmt::Display for HttpFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Elasticsearch HTTP {}：{}", self.status, self.reason)
    }
}
impl std::error::Error for HttpFailure {}
fn parse_request(text: &str) -> Result<(Method, &str, Option<&str>)> {
    let (line, body) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
    let parts = line.split_whitespace().collect::<Vec<_>>();
    ensure!(
        parts.len() == 2,
        "请输入 HTTP 方法和路径，例如 GET /_search"
    );
    let method = Method::from_bytes(parts[0].as_bytes()).context("HTTP 方法无效")?;
    ensure!(
        [
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::HEAD,
            Method::PATCH
        ]
        .contains(&method),
        "不支持此 HTTP 方法"
    );
    ensure!(
        parts[1].starts_with('/') && !parts[1].starts_with("//"),
        "请求路径必须以 / 开始，不能使用外部 URL"
    );
    Ok((
        method,
        parts[1],
        (!body.trim().is_empty()).then_some(body.trim()),
    ))
}
impl ElasticsearchDriver {
    async fn index_data(
        &self,
        index: &str,
        page: u64,
        find: &ElasticsearchFind,
    ) -> Result<BrowseReply> {
        let offset = page
            .checked_mul(TABLE_PAGE_SIZE as u64)
            .context("分页位置超出范围")?;
        let mut body = find.search()?;
        body["from"] = offset.into();
        body["size"] = (TABLE_PAGE_SIZE + 1).into();
        body["seq_no_primary_term"] = true.into();
        let body = body.to_string();
        let value = self
            .request(Method::POST, &index_path(index, "_search"), Some(&body))
            .await?;
        let hits = value
            .pointer("/hits/hits")
            .and_then(Value::as_array)
            .context("搜索结果缺少文档列表")?;
        let metadata = edit::metadata();
        let mut result = ResultSet {
            columns: metadata
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect(),
            ..Default::default()
        };
        for hit in hits {
            let source = hit
                .get("_source")
                .map(serde_json::to_string_pretty)
                .transpose()?
                .map_or(Cell::Null, Cell::Text);
            result.push(vec![
                Cell::Text(hit["_id"].as_str().context("文档缺少 _id")?.into()),
                source,
                json_cell(&hit["_seq_no"]),
                json_cell(&hit["_primary_term"]),
            ]);
        }
        Ok(editable_data(result, page, metadata))
    }

    async fn index_aliases(&self, index: &str) -> Result<Vec<String>> {
        let value = self
            .request(Method::GET, &index_path(index, "_alias"), None)
            .await?;
        let aliases = value[index]["aliases"]
            .as_object()
            .context("索引别名响应格式无效")?;
        Ok(aliases.keys().cloned().collect())
    }

    async fn browse_index(
        &self,
        index: &str,
        request: &ElasticsearchIndexRequest,
    ) -> Result<BrowseReply> {
        use ElasticsearchIndexRequest::{AddAlias, Find, Mapping, Overview, Settings, Statistics};

        validate_index_name(index)?;
        let endpoint = match request {
            Find { page, find } => return self.index_data(index, *page, find).await,
            Overview => {
                let mut health_path =
                    Url::parse("http://localhost/_cluster/health/").expect("static URL");
                health_path
                    .path_segments_mut()
                    .unwrap()
                    .pop_if_empty()
                    .push(index);
                let health_path = format!("{}?level=indices", health_path.path());
                let (health, aliases) = tokio::join!(
                    self.request(Method::GET, &health_path, None),
                    self.index_aliases(index),
                );
                return Ok(BrowseReply::ElasticsearchIndexOverview(
                    ElasticsearchIndexOverview {
                        health: health.map_err(|error| format!("{error:#}")),
                        aliases: aliases.map_err(|error| format!("{error:#}")),
                    },
                ));
            }
            AddAlias(alias) => {
                validate_index_name(alias).context("别名无效")?;
                ensure!(
                    !self.index_aliases(index).await?.contains(alias),
                    "索引已包含此别名"
                );
                let body =
                    serde_json::json!({"actions": [{"add": {"index": index, "alias": alias}}]})
                        .to_string();
                let result = self
                    .request(Method::POST, "/_aliases", Some(&body))
                    .await
                    .context("新增别名请求失败，请刷新别名列表核对结果")?;
                ensure!(
                    result["acknowledged"] == true,
                    "服务端未确认新增别名，请刷新别名列表核对结果"
                );
                return Ok(BrowseReply::ElasticsearchAliasAdded);
            }
            Settings => "_settings",
            Mapping => "_mapping",
            Statistics => "_stats",
        };
        let value = self
            .request(Method::GET, &index_path(index, endpoint), None)
            .await?;
        Ok(BrowseReply::ElasticsearchIndexJson(value))
    }

    async fn request(&self, method: Method, path: &str, body: Option<&str>) -> Result<Value> {
        let target = self.base.join(path).context("Elasticsearch 请求路径无效")?;
        ensure!(
            target.origin() == self.base.origin()
                && target.username().is_empty()
                && target.password().is_none()
                && target.fragment().is_none(),
            "请求必须指向当前连接且不能包含认证信息或片段"
        );
        let mut request = self.client.request(method.clone(), target);
        if !self.user.is_empty() {
            request = request.basic_auth(&self.user, Some(&self.password));
        }
        if let Some(body) = body {
            request =
                request
                    .header(
                        "Content-Type",
                        if path.split('?').next().is_some_and(|path| {
                            path.ends_with("_bulk") || path.ends_with("_msearch")
                        }) {
                            "application/x-ndjson"
                        } else {
                            "application/json"
                        },
                    )
                    .body(format!("{body}\n"));
        }
        let response = request.send().await.map_err(|error| error.without_url())?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| error.without_url())?;
        let value = if bytes.is_empty() {
            serde_json::json!({"status": status.as_u16()})
        } else if !status.is_success() {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| serde_json::json!({"error":"服务端返回非 JSON 错误响应"}))
        } else {
            serde_json::from_slice(&bytes)
                .context("Elasticsearch 响应不是 JSON；CAT 接口请加 format=json")?
        };
        if !status.is_success() {
            return Err(HttpFailure {
                status: status.as_u16(),
                reason: value.get("error").unwrap_or(&value).to_string(),
            }
            .into());
        }
        Ok(value)
    }
}
fn validate_index_name(value: &str) -> Result<()> {
    ensure!(
        !matches!(value, "" | "." | ".." | "_all")
            && !value.starts_with(['-', '+', '_'])
            && value.len() <= 255
            && !value
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || "\\/*?\"<>|,#:".contains(c)),
        "请输入单个有效名称，不能包含空白或通配符"
    );
    Ok(())
}
fn search_result(value: Value) -> ResultSet {
    if let Some(hits) = value.pointer("/hits/hits").and_then(Value::as_array) {
        // Keep document metadata alongside _source and fields.
        json_rows(hits)
    } else if let Some(values) = value.as_array() {
        json_rows(values)
    } else {
        json_rows(&[value])
    }
}
fn index_path(index: &str, suffix: &str) -> String {
    let mut url = Url::parse("http://localhost/").expect("static URL");
    url.path_segments_mut().unwrap().push(index).push(suffix);
    url.path().into()
}
impl DatabaseDriver for ElasticsearchDriver {
    fn execute(&mut self, text: &str, cancel: &AtomicBool) -> Execution {
        let (method, path, body) = match parse_request(text) {
            Ok(value) => value,
            Err(error) => return syntax_error(error),
        };
        let outcome = self.runtime.block_on(interruptible(cancel, async {
            self.request(method, path, body).await
        }));
        match outcome {
            Ok(value) => {
                let data = search_result(value.clone());
                let mut outcome = Execution::default();
                if value.pointer("/hits/hits").is_some() {
                    outcome
                        .results
                        .push(json_rows(&[serde_json::json!({"response": value})]));
                }
                outcome.results.push(data);
                outcome
            }
            Err(error) => execution(Err(error), cancel),
        }
    }
    fn browse(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        if let BrowseRequest::Commit {
            table,
            columns,
            changes,
        } = request
        {
            return Ok(BrowseReply::Commit(match edit::plan(columns, changes) {
                Ok(plan) => self
                    .runtime
                    .block_on(bounded_commit(self.commit_documents(table, plan))),
                Err(error) => write_failure(WriteFailure::Rejected(error), 0),
            }));
        }
        self.runtime.block_on(interruptible(&AtomicBool::new(false), async {
            match request {
                BrowseRequest::Databases => Ok(BrowseReply::Names(vec!["indices".into()])),
                BrowseRequest::Tables { database, .. } => {
                    let values = self.request(Method::GET, "/_cat/indices?format=json&h=index,health,docs.count,store.size,status", None).await?;
                    let entries = values.as_array().context("Elasticsearch 索引列表格式无效")?.iter().filter_map(|value| {
                        let name = value["index"].as_str()?;
                        let details = ["health", "docs.count", "store.size", "status"].map(|key| value[key].as_str().unwrap_or_default().to_owned());
                        Some(CatalogEntry::new(database, None, name.into(), details.into()))
                    }).collect();
                    Ok(BrowseReply::Tables(entries))
                }
                BrowseRequest::Data { table, page } => {
                    self.index_data(&table.name, *page, &ElasticsearchFind::default()).await
                }
                BrowseRequest::Structure { table } => {
                    let mapping = self.request(Method::GET, &index_path(&table.name, "_mapping"), None).await?;
                    let settings = self.request(Method::GET, &index_path(&table.name, "_settings"), None).await?;
                    Ok(BrowseReply::Structure { columns: json_rows(&[mapping]), indexes: json_rows(&[settings]) })
                }
                BrowseRequest::ElasticsearchIndex { table, request } => self.browse_index(&table.name, request).await,
                _ => anyhow::bail!("Elasticsearch 浏览视图不支持此操作，请使用 HTTP 请求"),
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_parser_keeps_body_and_rejects_external_targets() {
        let (method, path, body) =
            parse_request("POST /items/_search\n{\"query\":{\"match_all\":{}}}").unwrap();
        assert_eq!(method, Method::POST);
        assert_eq!(path, "/items/_search");
        assert!(body.unwrap().contains("match_all"));
        assert!(parse_request("GET https://example.com").is_err());
        assert!(parse_request("GET //example.com").is_err());
        assert_eq!(index_path("a/b", "_search"), "/a%2Fb/_search");
    }
}
