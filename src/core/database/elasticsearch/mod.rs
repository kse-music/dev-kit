mod edit;
pub(super) mod find;

use crate::database::catalog::{
    BrowseReply, BrowseRequest, CatalogEntry, ChatSchema, ElasticsearchFind,
    ElasticsearchIndexOverview, ElasticsearchIndexRequest, TABLE_PAGE_SIZE,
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
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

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
        paging: RefCell::new(HashMap::new()),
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
    paging: RefCell<HashMap<String, Paging>>,
}

const PIT_LIFETIME: &str = "1m";

struct Paging {
    id: String,
    anchors: BTreeMap<u64, Value>,
    touched: Instant,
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

pub(crate) fn validate_chat_request(text: &str) -> Result<()> {
    let (_, _, body) = parse_request(text)?;
    if let Some(body) = body {
        let _: serde_json::Map<String, Value> =
            serde_json::from_str(body).context("请求正文应为单个 JSON 对象")?;
    }
    Ok(())
}

pub fn is_simple_read_query(text: &str) -> bool {
    let Ok((Method::GET | Method::POST, path, _)) = parse_request(text) else {
        return false;
    };
    let path = path.split_once('?').map_or(path, |(path, _)| path);
    let path = &path[1..];
    match path.split_once('/') {
        Some((index, endpoint)) => {
            matches!(endpoint, "_search" | "_count")
                && !index.contains('%')
                && validate_index_name(index).is_ok()
        }
        None => matches!(path, "_search" | "_count"),
    }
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
        Self::index_results(&value, page)
    }

    fn index_results(value: &Value, page: u64) -> Result<BrowseReply> {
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

    async fn close_pit(&self, id: &str) {
        let body = serde_json::json!({ "id": id }).to_string();
        match tokio::time::timeout(
            Duration::from_secs(2),
            self.request(Method::DELETE, "/_pit", Some(&body)),
        )
        .await
        {
            Err(_) => log::warn!("Elasticsearch 分页快照关闭超时，将在服务端到期"),
            Ok(Err(error))
                if !error
                    .downcast_ref::<HttpFailure>()
                    .is_some_and(|failure| failure.status == 404) =>
            {
                log::warn!("Elasticsearch 分页快照关闭失败，将在服务端到期：{error:#}");
            }
            _ => {}
        }
    }

    async fn release_paging(&self, index: &str) {
        let paging = self.paging.borrow_mut().remove(index);
        if let Some(paging) = paging {
            self.close_pit(&paging.id).await;
        }
    }

    async fn open_paging(&self, index: &str) -> Result<Option<Paging>> {
        let endpoint = format!("{}?keep_alive={PIT_LIFETIME}", index_path(index, "_pit"));
        let opened = match self.request(Method::POST, &endpoint, None).await {
            Ok(opened) => opened,
            Err(error)
                if error
                    .downcast_ref::<HttpFailure>()
                    .is_some_and(|failure| matches!(failure.status, 400 | 403 | 404 | 405)) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        Ok(opened["id"].as_str().map(|id| Paging {
            id: id.to_owned(),
            anchors: BTreeMap::new(),
            touched: Instant::now(),
        }))
    }

    async fn read_paging(&self, paging: &mut Paging, page: u64) -> Result<BrowseReply> {
        let mut body = serde_json::json!({
            "pit": { "id": paging.id, "keep_alive": PIT_LIFETIME },
            "sort": [{ "_shard_doc": "asc" }],
            "size": TABLE_PAGE_SIZE + 1,
            "track_total_hits": false,
            "seq_no_primary_term": true,
            "query": {"match_all": {}}
        });
        if let Some(anchor) = paging.anchors.get(&page) {
            body["search_after"] = anchor.clone();
        } else if page != 0 {
            body["from"] = page
                .checked_mul(TABLE_PAGE_SIZE as u64)
                .context("分页位置超出范围")?
                .into();
        }
        let value = self
            .request(Method::POST, "/_search", Some(&body.to_string()))
            .await?;
        if let Some(id) = value["pit_id"].as_str() {
            paging.id = id.to_owned();
        }
        ensure!(
            value["timed_out"].as_bool() != Some(true)
                && value["_shards"]["failed"].as_u64().unwrap_or(0) == 0,
            "Elasticsearch 分页查询未取得完整分片结果"
        );
        let result = Self::index_results(&value, page)?;
        if matches!(&result, BrowseReply::Data { has_more: true, .. }) {
            let anchor = value["hits"]["hits"][TABLE_PAGE_SIZE - 1]["sort"]
                .as_array()
                .filter(|sort| !sort.is_empty())
                .context("Elasticsearch 响应缺少分页排序键")?;
            paging
                .anchors
                .insert(page + 1, Value::Array(anchor.clone()));
        }
        paging.touched = Instant::now();
        Ok(result)
    }

    async fn browse_page(&self, index: &str, page: u64, restart: bool) -> Result<BrowseReply> {
        if restart {
            self.release_paging(index).await;
        }
        self.paging
            .borrow_mut()
            .retain(|_, paging| paging.touched.elapsed() < Duration::from_secs(60));
        let cached = self.paging.borrow_mut().remove(index);
        let mut paging = match cached {
            Some(mut paging) => match self.read_paging(&mut paging, page).await {
                Ok(result) => {
                    self.paging.borrow_mut().insert(index.to_owned(), paging);
                    return Ok(result);
                }
                Err(error)
                    if error
                        .downcast_ref::<HttpFailure>()
                        .is_some_and(|failure| failure.status == 404) =>
                {
                    self.close_pit(&paging.id).await;
                    self.open_paging(index).await?
                }
                Err(error) => {
                    self.paging.borrow_mut().insert(index.to_owned(), paging);
                    return Err(error);
                }
            },
            None => self.open_paging(index).await?,
        };
        let Some(mut paging) = paging.take() else {
            return self
                .index_data(index, page, &ElasticsearchFind::default())
                .await;
        };
        let result = match self.read_paging(&mut paging, page).await {
            Err(error)
                if page > 0
                    && error.downcast_ref::<HttpFailure>().is_some_and(|failure| {
                        failure.status == 400
                            && failure.reason.contains("Result window is too large")
                    }) =>
            {
                // An expired PIT has no usable anchors. Start at the first page
                // if the old page is beyond the index's offset window.
                self.read_paging(&mut paging, 0).await
            }
            result => result,
        };
        if result.is_ok() {
            self.paging.borrow_mut().insert(index.to_owned(), paging);
        } else {
            self.close_pit(&paging.id).await;
        }
        result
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
        use ElasticsearchIndexRequest::{
            AddAlias, BrowsePage, Find, Mapping, Overview, ReleasePaging, Settings, Statistics,
        };

        validate_index_name(index)?;
        let endpoint = match request {
            Find { page, find } => {
                self.release_paging(index).await;
                return self.index_data(index, *page, find).await;
            }
            BrowsePage { page, restart } => return self.browse_page(index, *page, *restart).await,
            ReleasePaging => {
                self.release_paging(index).await;
                return Ok(BrowseReply::TableChanged);
            }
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
                BrowseRequest::ChatSchema { .. } => {
                    let mapping = self.request(Method::GET, "/_mapping", None).await?;
                    Ok(BrowseReply::ChatSchema(ChatSchema::from_elasticsearch_mapping(&mapping)?))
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

    #[test]
    fn only_simple_count_and_search_requests_bypass_chat2db_confirmation() {
        for command in [
            "GET /_search",
            "POST /items/_count?pretty=true\n{}",
            "POST /项目/_search\n{}",
        ] {
            assert!(is_simple_read_query(command), "{command}");
            assert!(validate_chat_request(command).is_ok());
        }
        for command in [
            "DELETE /items/_search",
            "POST /items/_delete_by_query\n{}",
            "GET /../_search",
            "POST /items/../_search",
            "GET /items%2f..%2fother/_search",
            "GET //example.invalid/_search",
        ] {
            assert!(!is_simple_read_query(command), "{command}");
        }
        assert!(validate_chat_request("POST /items/_search\n{}\n{}").is_err());
        assert!(validate_chat_request("POST /items/_search\n[]").is_err());
        assert!(validate_chat_request("GET https://example.invalid/_search").is_err());
    }
}
