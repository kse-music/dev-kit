use super::*;
use serde_json::Map;

const COLLECTION_VERSION: u32 = 1;

#[derive(Deserialize)]
struct Collection {
    version: u32,
    containers: Vec<Container>,
    requests: Vec<Request>,
}

fn extension_key(format: CollectionFormat) -> Option<&'static str> {
    match format {
        CollectionFormat::Talend => None,
        CollectionFormat::OpenApi | CollectionFormat::Postman => Some("x-devkit-collection"),
        CollectionFormat::Har => Some("_devkitCollection"),
    }
}

pub(super) fn restore_collection(
    root: &Value,
    format: CollectionFormat,
) -> Result<Option<SavedApi>> {
    let Some(extension) = extension_key(format).and_then(|key| root.get(key)) else {
        return Ok(None);
    };
    let collection = Collection::deserialize(extension).context("DevKit 集合扩展损坏")?;
    ensure!(
        collection.version == COLLECTION_VERSION,
        "不支持此版本的 DevKit 集合扩展"
    );
    ensure!(!collection.containers.is_empty(), "导入内容没有可用资源");
    let api = SavedApi {
        containers: collection.containers,
        requests: collection.requests,
        ..SavedApi::default()
    };
    api.validate().context("DevKit 集合层级无效")?;
    Ok(Some(api))
}

pub(super) fn export_collection(api: &SavedApi, format: CollectionFormat) -> Value {
    let mut document = match format {
        CollectionFormat::Postman => postman(api),
        CollectionFormat::OpenApi => openapi(api),
        CollectionFormat::Har => har(api),
        CollectionFormat::Talend => unreachable!(),
    };
    document[extension_key(format).unwrap()] = json!({
        "version": COLLECTION_VERSION,
        "containers": api.containers,
        "requests": api.requests,
    });
    document
}

fn collection_title(api: &SavedApi) -> (&str, &str) {
    let mut projects = api.containers.iter().filter(|c| c.parent.is_none());
    match (projects.next(), projects.next()) {
        (Some(project), None) => (&project.name, &project.description),
        _ => ("DevKit", ""),
    }
}

fn postman_text(value: &str) -> String {
    variable_pattern()
        .replace_all(value, |caps: &Captures| {
            format!("{{{{{}}}}}", variable_name(caps))
        })
        .into_owned()
}

fn decoded(value: &str, encoded: bool) -> String {
    if encoded {
        url::form_urlencoded::parse(format!("x={}", value.replace('&', "%26")).as_bytes())
            .next()
            .unwrap_or_default()
            .1
            .into_owned()
    } else {
        value.to_owned()
    }
}

fn postman_field(field: &Field) -> Value {
    json!({
        "key": postman_text(&decoded(&field.name, field.name_encoded)),
        "value": postman_text(&decoded(&field.value, field.value_encoded)),
        "disabled": !field.enabled,
    })
}

fn postman_request(request: &Request) -> Value {
    let path_variables: Vec<_> = request.path_params.iter().map(postman_field).collect();
    let address = postman_text(&request.url);
    let mut url = json!({
        "query": request.query.iter().map(postman_field).collect::<Vec<_>>(),
        "variable": path_variables,
    });
    if let Some((path, server)) = openapi_route(&request.url) {
        let raw_path = postman_text(path);
        let path = raw_path
            .split('/')
            .skip(1)
            .map(|segment| {
                segment
                    .strip_prefix('{')
                    .and_then(|name| name.strip_suffix('}'))
                    .filter(|name| request.path_params.iter().any(|param| &param.name == name))
                    .map_or_else(|| segment.to_owned(), |name| format!(":{name}"))
            })
            .collect::<Vec<_>>();
        if let Some(server) = server
            .as_deref()
            .and_then(|server| url::Url::parse(server).ok())
        {
            url["protocol"] = json!(server.scheme());
            url["host"] = json!(server.host_str().unwrap_or_default());
            if let Some(port) = server.port() {
                url["port"] = json!(port.to_string());
            }
        } else {
            url["host"] = json!(address.strip_suffix(&raw_path).unwrap_or(&address));
        }
        url["path"] = json!(path);
    }
    let query = query_string(&request.query);
    url["raw"] = if query.is_empty() {
        json!(address)
    } else {
        let delimiter = if address.contains('?') { '&' } else { '?' };
        json!(format!("{address}{delimiter}{query}"))
    };
    let mut wire = json!({
        "method":request.method,
        "url":url,
        "header":request.headers.iter().map(postman_field).collect::<Vec<_>>(),
    });
    let body = &request.body;
    wire["body"] = match body.kind {
        BodyKind::None => return json!({"name":request.name,"request":wire}),
        BodyKind::Binary => json!({"mode":"file","file":{}}),
        BodyKind::Multipart => {
            let fields = body
                .fields
                .iter()
                .map(|field| {
                    let mut value = postman_field(field);
                    value["type"] = json!(if field.file { "file" } else { "text" });
                    if field.file {
                        value.as_object_mut().unwrap().remove("value");
                    }
                    if !field.content_type.is_empty() {
                        value["contentType"] = json!(field.content_type);
                    }
                    value
                })
                .collect::<Vec<_>>();
            json!({"mode":"formdata","formdata":fields})
        }
        BodyKind::Urlencoded => {
            let fields = body.fields.iter().map(postman_field).collect::<Vec<_>>();
            json!({"mode":"urlencoded","urlencoded":fields})
        }
        kind => {
            let language = match kind {
                BodyKind::Json => "json",
                BodyKind::Xml => "xml",
                BodyKind::Html => "html",
                _ => "text",
            };
            json!({"mode":"raw","raw":postman_text(&body.text),"options":{"raw":{"language":language}}})
        }
    };
    json!({"name":request.name,"request":wire})
}

fn postman_items(api: &SavedApi, parent: &str) -> Vec<Value> {
    api.containers
        .iter()
        .filter(|c| c.parent.as_deref() == Some(parent))
        .map(|c| json!({"name":c.name,"description":c.description,"item":postman_items(api,&c.id)}))
        .chain(
            api.requests
                .iter()
                .filter(|r| r.parent.as_deref() == Some(parent))
                .map(postman_request),
        )
        .collect()
}

fn postman(api: &SavedApi) -> Value {
    let (name, description) = collection_title(api);
    let roots: Vec<_> = api
        .containers
        .iter()
        .filter(|c| c.parent.is_none())
        .collect();
    let item = if let [project] = roots.as_slice() {
        postman_items(api, &project.id)
    } else {
        roots.iter().map(|c| {
            json!({"name":c.name,"description":c.description,"item":postman_items(api,&c.id)})
        }).collect()
    };
    json!({
        "info":{"name":name,"description":description,"schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
        "item":item,
    })
}

fn openapi_route(raw: &str) -> Option<(&str, Option<String>)> {
    let url = raw.split(['?', '#']).next()?;
    if let Some((scheme, rest)) = url.split_once("://") {
        let authority = rest.split('/').next()?;
        let server = url::Url::parse(&format!("{scheme}://{authority}")).ok()?;
        if !matches!(server.scheme(), "http" | "https") || server.host_str().is_none() {
            return None;
        }
        let path = &rest[authority.len()..];
        Some((
            if path.is_empty() { "/" } else { path },
            Some(server.origin().ascii_serialization()),
        ))
    } else {
        let path = variable_pattern()
            .find(url)
            .filter(|reference| reference.start() == 0)
            .map_or(url, |reference| &url[reference.end()..]);
        path.starts_with('/').then_some((path, None))
    }
}

fn content_type(request: &Request) -> &str {
    request
        .headers
        .iter()
        .find(|field| {
            field.enabled
                && field.name.eq_ignore_ascii_case("content-type")
                && !field.value.trim().is_empty()
        })
        .and_then(|field| field.value.split(';').next().map(str::trim))
        .unwrap_or_else(|| {
            request
                .body
                .kind
                .content_type()
                .unwrap_or("multipart/form-data")
        })
}

fn openapi_content(request: &Request) -> Value {
    let body = &request.body;
    match body.kind {
        BodyKind::Binary => json!({"schema":{"type":"string","format":"binary"}}),
        BodyKind::Multipart | BodyKind::Urlencoded => {
            let mut properties = Map::new();
            let mut example = Map::new();
            for field in body
                .fields
                .iter()
                .filter(|f| f.enabled && !f.name.is_empty())
            {
                let schema = if field.file {
                    json!({"type":"string","format":"binary"})
                } else {
                    example.insert(field.name.clone(), json!(field.value));
                    json!({"type":"string"})
                };
                properties.insert(field.name.clone(), schema);
            }
            json!({"schema":{"type":"object","properties":properties},"example":example})
        }
        BodyKind::Json => match serde_json::from_str::<Value>(&body.text) {
            Ok(example) => json!({"example":example}),
            Err(_) => json!({}),
        },
        _ => json!({"schema":{"type":"string"},"example":body.text}),
    }
}

fn openapi(api: &SavedApi) -> Value {
    let (title, description) = collection_title(api);
    let mut paths = Map::new();
    let mut templates = BTreeMap::new();
    let mut servers = Vec::new();
    for request in &api.requests {
        let method = request.method.to_ascii_lowercase();
        if !matches!(
            method.as_str(),
            "get" | "put" | "post" | "delete" | "options" | "head" | "patch" | "trace"
        ) {
            continue;
        }
        let Some((path, server)) = openapi_route(&request.url) else {
            continue;
        };
        if variable_pattern().is_match(path) {
            continue;
        }
        let slots: Vec<_> = path_parameter_slots(path).collect();
        let mut template = path.to_owned();
        for (slot, _) in slots.iter().rev() {
            template.replace_range(slot.range(), "{}");
        }
        if *templates.entry(template).or_insert(path) != path {
            continue;
        }
        let path_item = paths.entry(path).or_insert_with(|| json!({}));
        if path_item.get(&method).is_some() {
            continue;
        }
        let mut parameters = BTreeMap::new();
        for (_, name) in slots {
            let value = request.path_params.iter().find(|f| f.name == name);
            let mut parameter =
                json!({"name":name,"in":"path","required":true,"schema":{"type":"string"}});
            if let Some(field) = value {
                parameter["example"] = json!(field.value);
            }
            parameters.insert(("path", name.to_owned()), parameter);
        }
        for (location, fields) in [("query", &request.query), ("header", &request.headers)] {
            for field in fields.iter().filter(|f| f.enabled && !f.name.is_empty()) {
                let name = decoded(&field.name, field.name_encoded);
                if location == "header"
                    && matches!(
                        name.to_ascii_lowercase().as_str(),
                        "accept" | "authorization" | "content-type"
                    )
                {
                    continue;
                }
                parameters.entry((location, name.clone())).or_insert_with(|| json!({
                    "name":name,"in":location,"schema":{"type":"string"},"example":decoded(&field.value,field.value_encoded),
                }));
            }
        }
        let mut tag = api.path(request);
        tag.pop();
        let mut operation = json!({
            "summary":request.name,
            "tags":[tag.join(" / ")],
            "parameters":parameters.into_values().collect::<Vec<_>>(),
            "responses":{"default":{"description":"No response recorded"}},
        });
        if let Some(server) = server {
            if !servers.contains(&server) {
                servers.push(server.clone());
            }
            operation["servers"] = json!([{"url":server}]);
        }
        if request.body.kind != BodyKind::None {
            operation["requestBody"] =
                json!({"content":{(content_type(request)):openapi_content(request)}});
        }
        path_item[method] = operation;
    }
    let mut document = json!({"openapi":"3.1.0","info":{"title":title,"description":description,"version":"1.0.0"},"paths":paths});
    if !servers.is_empty() {
        document["servers"] = json!(
            servers
                .iter()
                .map(|url| json!({"url":url}))
                .collect::<Vec<_>>()
        );
    }
    document
}

fn har_entry(request: &Request, timestamp: &str) -> Option<Value> {
    let address = request.resolve_url(&[]).ok()?;
    if path_parameter_slots(&address).next().is_some() {
        return None;
    }
    let mut url = url::Url::parse(&address).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    url.set_fragment(None);
    let query = query_string(&request.query);
    if !query.is_empty() {
        let query = url
            .query()
            .filter(|existing| !existing.is_empty())
            .map_or(query.clone(), |existing| format!("{existing}&{query}"));
        url.set_query(Some(&query));
    }
    let query: Vec<_> = url
        .query_pairs()
        .map(|(name, value)| json!({"name":name,"value":value}))
        .collect();
    let headers: Vec<_> = request
        .headers
        .iter()
        .filter(|f| f.enabled)
        .map(|f| json!({"name":f.name,"value":f.value}))
        .collect();
    let mut wire = json!({
        "method":request.method,"url":url.as_str(),"httpVersion":"",
        "headers":headers,"queryString":query,"cookies":[],"headersSize":-1,"bodySize":-1,
    });
    let body = &request.body;
    let mut data = json!({"mimeType":content_type(request)});
    match body.kind {
        BodyKind::None | BodyKind::Binary => (),
        BodyKind::Urlencoded | BodyKind::Multipart => {
            data["params"] = json!(
                body.fields
                    .iter()
                    .filter(|f| f.enabled)
                    .map(|field| {
                        let mut param = if field.file {
                            json!({"name":field.name,"fileName":field.filename})
                        } else {
                            json!({"name":field.name,"value":field.value})
                        };
                        if !field.content_type.is_empty() {
                            param["contentType"] = json!(field.content_type);
                        }
                        param
                    })
                    .collect::<Vec<_>>()
            );
            wire["postData"] = data;
        }
        _ => {
            data["text"] = json!(body.text);
            wire["postData"] = data;
        }
    }
    Some(json!({
        "startedDateTime":timestamp,"time":0,
        "request":wire,
        "response":{"status":0,"statusText":"","httpVersion":"","cookies":[],"headers":[],
            "content":{"size":0,"mimeType":""},"redirectURL":"","headersSize":-1,"bodySize":-1},
        "cache":{},"timings":{"send":0,"wait":0,"receive":0},
        "comment":"Saved request definition. No HTTP exchange was recorded.",
    }))
}

fn har(api: &SavedApi) -> Value {
    let timestamp = chrono::Utc::now().to_rfc3339();
    let entries: Vec<_> = api
        .requests
        .iter()
        .filter_map(|r| har_entry(r, &timestamp))
        .collect();
    json!({"log":{"version":"1.2","creator":{"name":"DevKit","version":env!("CARGO_PKG_VERSION")},
        "entries":entries,"comment":"Export of saved request definitions and no response data."}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_export_format_restores_the_selected_redacted_projects() {
        let first = Container {
            name: "First".into(),
            ..Container::default()
        };
        let second = Container {
            name: "Second".into(),
            ..Container::default()
        };
        let unselected = Container {
            name: "Unselected".into(),
            ..Container::default()
        };
        let service = Container {
            name: "Service".into(),
            parent: Some(first.id.clone()),
            kind: ContainerKind::Service,
            description: "Service description".into(),
            ..Container::default()
        };
        let original = Request {
            name: "A request".into(),
            method: "POST".into(),
            parent: Some(service.id.clone()),
            url: "https://user:SYNTHETIC_CREDENTIAL@example.test/items/{id}".into(),
            path_params: vec![Field::new("id", "example")],
            query: vec![
                Field::new("tag", "a b"),
                Field::new("token", "SYNTHETIC_QUERY"),
            ],
            headers: vec![Field::new("Authorization", "SYNTHETIC_HEADER")],
            body: Body {
                kind: BodyKind::Json,
                text: r#"{"keep":"example","password":"SYNTHETIC_BODY"}"#.into(),
                ..Body::default()
            },
            assertions: vec![Assertion {
                expected: "201".into(),
                ..Assertion::default()
            }],
            ..Request::default()
        };
        let duplicate = Request {
            id: id(),
            name: "B duplicate".into(),
            ..original.clone()
        };
        let custom = Request {
            name: "C custom".into(),
            method: "REPORT".into(),
            url: "${baseUrl}/report".into(),
            parent: Some(second.id.clone()),
            ..Request::default()
        };
        let api = SavedApi {
            requests: vec![original, duplicate, custom],
            containers: vec![first.clone(), service, second.clone(), unselected],
            environments: vec![Environment {
                name: "Private environment".into(),
                variables: vec![Field::new("baseUrl", "https://example.test")],
                ..Environment::default()
            }],
            ..SavedApi::default()
        };
        let selected = [first.id, second.id];
        for format in CollectionFormat::ALL {
            let source = export_projects(&api, &selected, format).unwrap();
            for private in ["SYNTHETIC_", "Private environment", "Unselected"] {
                assert!(!source.contains(private), "{format:?} exported {private}");
            }
            let report = import_as(&source, None, format).unwrap();
            assert_eq!(report.api.containers.len(), 3);
            assert_eq!(report.api.requests.len(), 3);
            assert!(report.api.environments.is_empty());
            let r = report
                .api
                .requests
                .iter()
                .find(|r| r.name == "A request")
                .unwrap();
            assert_eq!(report.api.path(r), ["First", "Service", "A request"]);
            assert_eq!(r.path_params, [Field::new("id", "example")]);
            assert_eq!(r.assertions[0].expected, "201");
            assert!(r.headers[0].value.is_empty());
            assert!(r.query[1].value.is_empty());
            assert_eq!(
                report
                    .api
                    .requests
                    .iter()
                    .filter(|r| r.url == "https://example.test/items/{id}")
                    .count(),
                2
            );
            let mut wire: Value = serde_json::from_str(&source).unwrap();
            if let Some(ext) = extension_key(format) {
                wire[ext]["requests"][0]["parent"] = json!("missing");
                assert!(import_as(&wire.to_string(), None, format).is_err());
                wire.as_object_mut().unwrap().remove(ext);
            }
            let standard = import_as(&wire.to_string(), None, format).unwrap();
            match format {
                CollectionFormat::Talend => assert_eq!(wire["version"], 6),
                CollectionFormat::Postman => {
                    assert_eq!(wire["item"][0]["name"], "First");
                    assert_eq!(
                        wire.pointer("/item/0/item/0/item/0/request/body/mode")
                            .unwrap(),
                        "raw"
                    );
                    assert_eq!(standard.api.requests.len(), 3);
                }
                CollectionFormat::OpenApi => {
                    let operation = &wire["paths"]["/items/{id}"]["post"];
                    assert_eq!(operation["servers"][0]["url"], "https://example.test");
                    assert_eq!(operation["parameters"][0]["example"], "example");
                    assert_eq!(
                        operation["requestBody"]["content"]["application/json"]["example"]["keep"],
                        "example"
                    );
                    assert_eq!(standard.api.requests.len(), 1);
                }
                CollectionFormat::Har => {
                    assert_eq!(wire["log"]["version"], "1.2");
                    let entry = &wire["log"]["entries"][0];
                    assert_eq!(
                        entry["request"]["url"],
                        "https://example.test/items/example?tag=a+b&token="
                    );
                    assert_eq!(entry["response"]["status"], 0);
                    assert_eq!(standard.api.requests.len(), 2);
                }
            }
        }
    }
}
