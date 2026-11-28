use super::*;
use reqwest::{Client, Method, Url};

pub(in crate::database) fn connect_elasticsearch(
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
    fn browse(&mut self, request: &catalog::BrowseRequest) -> Result<BrowseReply> {
        if let catalog::BrowseRequest::Commit {
            table,
            columns,
            changes,
        } = request
        {
            return Ok(BrowseReply::Commit(match es_plan(columns, changes) {
                Ok(plan) => self
                    .runtime
                    .block_on(bounded_commit(self.commit_documents(table, plan))),
                Err(error) => write_failure(WriteFailure::Rejected(error), 0),
            }));
        }
        self.runtime.block_on(interruptible(&AtomicBool::new(false), async {
            match request {
                catalog::BrowseRequest::Databases => Ok(BrowseReply::Names(vec!["indices".into()])),
                catalog::BrowseRequest::Tables { database, .. } => {
                    let values = self.request(Method::GET, "/_cat/indices?format=json&h=index,health,docs.count,store.size", None).await?;
                    let entries = values.as_array().context("Elasticsearch 索引列表格式无效")?.iter().filter_map(|value| {
                        let name = value["index"].as_str()?;
                        let details = ["health", "docs.count", "store.size"].map(|key| value[key].as_str().unwrap_or_default().to_owned());
                        Some(CatalogEntry::new(database, None, name.into(), details.into()))
                    }).collect();
                    Ok(BrowseReply::Tables(entries))
                }
                catalog::BrowseRequest::Data { table, page } => {
                    let offset = page.checked_mul(catalog::TABLE_PAGE_SIZE as u64).context("分页位置超出范围")?;
                    let body = serde_json::json!({"from": offset, "size": catalog::TABLE_PAGE_SIZE + 1, "seq_no_primary_term": true, "query": {"match_all": {} }}).to_string();
                    let value = self.request(Method::POST, &index_path(&table.name, "_search"), Some(&body)).await?;
                    let hits = value.pointer("/hits/hits").and_then(Value::as_array).context("搜索结果缺少文档列表")?;
                    let mut result = ResultSet { columns: es_metadata().columns.iter().map(|column| column.name.clone()).collect(), ..Default::default() };
                    for hit in hits {
                        result.push(vec![Cell::Text(hit["_id"].as_str().context("文档缺少 _id")?.into()), hit.get("_source").map(|source| Cell::Text(serde_json::to_string_pretty(source).unwrap())).unwrap_or(Cell::Null), json_cell(&hit["_seq_no"]), json_cell(&hit["_primary_term"])]);
                    }
                    Ok(editable_data(result, *page, es_metadata()))
                }
                catalog::BrowseRequest::Structure { table } => {
                    let mapping = self.request(Method::GET, &index_path(&table.name, "_mapping"), None).await?;
                    let settings = self.request(Method::GET, &index_path(&table.name, "_settings"), None).await?;
                    Ok(BrowseReply::Structure { columns: json_rows(&[mapping]), indexes: json_rows(&[settings]) })
                }
                _ => anyhow::bail!("Elasticsearch 浏览视图不支持此操作，请使用 HTTP 请求"),
            }
        }))
    }
}

fn es_metadata() -> EditMetadata {
    edit_metadata(
        &[
            ("_id", false, false),
            ("_source", false, true),
            ("_seq_no", true, false),
            ("_primary_term", true, false),
        ],
        2,
        vec![0],
    )
}
struct EsEdit {
    id: String,
    source: Option<String>,
    version: Option<(u64, u64)>,
}
fn es_plan(columns: &[String], changes: &[RowChange]) -> Result<Vec<EsEdit>> {
    es_metadata().validate(columns, changes)?;
    changes
        .iter()
        .map(|change| {
            let (original, values) = match change {
                RowChange::Insert { values } => (None, Some(values)),
                RowChange::Update { original, values } => (Some(original), Some(values)),
                RowChange::Delete { original } => (Some(original), None),
            };
            let id = if let Some(original) = original {
                cell_text(&original[0])?.to_string()
            } else {
                match &values.unwrap()[0] {
                    EditValue::Default => uuid::Uuid::new_v4().to_string(),
                    value => edit_text(value)?.to_string(),
                }
            };
            ensure!(
                !id.is_empty(),
                "文档 ID 不能为空；选择自动生成可由应用生成 ID"
            );
            let source = values
                .map(|values| -> Result<String> {
                    if let Some(original) = original {
                        ensure!(
                            !matches!(original[1], Cell::Null),
                            "原文档未返回 _source，不能安全替换内容"
                        );
                    }
                    Ok(json_object(edit_text(&values[1])?)?.to_string())
                })
                .transpose()?;
            let version = original
                .map(|row| -> Result<(u64, u64)> {
                    Ok((
                        cell_text(&row[2])?
                            .parse()
                            .context("缺少有效的文档并发版本，请刷新")?,
                        cell_text(&row[3])?
                            .parse()
                            .context("缺少有效的文档并发版本，请刷新")?,
                    ))
                })
                .transpose()?;
            Ok(EsEdit {
                id,
                source,
                version,
            })
        })
        .collect()
}
fn document_path(index: &str, action: &str, id: &str) -> String {
    let mut url = Url::parse("http://localhost/").expect("static URL");
    url.path_segments_mut()
        .unwrap()
        .push(index)
        .push(action)
        .push(id);
    url.path().into()
}
impl ElasticsearchDriver {
    async fn commit_documents(&self, table: &TableRef, plan: Vec<EsEdit>) -> CommitOutcome {
        let total = plan.len();
        for (done, edit) in plan.into_iter().enumerate() {
            let mut path = document_path(
                &table.name,
                if edit.version.is_none() {
                    "_create"
                } else {
                    "_doc"
                },
                &edit.id,
            );
            path.push_str("?refresh=wait_for");
            if let Some((seq, term)) = edit.version {
                path.push_str(&format!("&if_seq_no={seq}&if_primary_term={term}"));
            }
            let result = self
                .request(
                    if edit.source.is_some() {
                        Method::PUT
                    } else {
                        Method::DELETE
                    },
                    &path,
                    edit.source.as_deref(),
                )
                .await;
            match result {
                Ok(value)
                    if value["result"].as_str().is_some_and(|value| {
                        ["created", "updated", "deleted"].contains(&value)
                    }) => {}
                Ok(_) => {
                    return write_failure(
                        WriteFailure::Unknown(anyhow::anyhow!("服务端未确认文档变更结果")),
                        done,
                    );
                }
                Err(error) => {
                    let rejected = error.downcast_ref::<HttpFailure>().is_some_and(|error| {
                        (400..500).contains(&error.status) && error.status != 408
                    });
                    return write_failure(
                        if rejected {
                            WriteFailure::Rejected(error)
                        } else {
                            WriteFailure::Unknown(error)
                        },
                        done,
                    );
                }
            }
        }
        CommitOutcome::Committed { rows: total }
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
