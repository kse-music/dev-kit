//! Synthetic loopback services only. No business endpoints or user data.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use devkit::api::{
    self, Body, BodyKind, Container, ContainerKind, Environment, Field, Request, SavedApi,
    Settings,
    assertions::{Assertion, Operator, Target},
    transport::{Session, run},
};
use serde_json::Value;
use std::{
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[path = "support/api_server.rs"]
mod support;
use support::Server;

fn execute(session: &Session, request: &Request) -> api::Response {
    session
        .execute(request, &Settings::default(), &[], &AtomicBool::new(false))
        .unwrap_or_else(|e| panic!("{}: {e:#}", request.url))
}
#[test]
fn request_bytes_bodies_headers_global_redirects_and_cookies() {
    let server = Server::new();
    let session = Session::default();
    let mut request = Request {
        url: server.url("/echo"),
        method: "POST".into(),
        query: vec![Field::new("a", "one/two"), Field::new("a", "中文")],
        headers: vec![
            Field::new("X-Test", "one"),
            Field::new("X-Test", "two"),
            Field::new("Authorization", "Basic ZGVtbzpzeW50aGV0aWM="),
            Field::new("X-Internal", "${sessionValue}"),
        ],
        body: Body {
            kind: BodyKind::Json,
            text: r#"{"id":42}"#.into(),
            ..Body::default()
        },
        ..Request::default()
    };
    let response = session
        .execute(
            &request,
            &Settings::default(),
            &[Field {
                secret: true,
                ..Field::new("sessionValue", "synthetic-private")
            }],
            &AtomicBool::new(false),
        )
        .unwrap();
    let echo: Value = serde_json::from_slice(&response.body).unwrap();
    let bytes = echo["request"].as_str().unwrap();
    assert!(bytes.starts_with("POST /echo?a=one%2Ftwo&a=%E4%B8%AD%E6%96%87 HTTP/1.1"));
    assert!(bytes.contains("authorization: Basic ZGVtbzpzeW50aGV0aWM="));
    assert!(bytes.contains("x-internal: synthetic-private"));
    assert!(bytes.ends_with(r#"{"id":42}"#));
    assert_eq!(bytes.matches("x-test:").count(), 2);
    assert!(
        response
            .sent_headers
            .iter()
            .any(|field| field.name == "content-length" && field.value == "9")
    );
    let header = response
        .sent_headers
        .into_iter()
        .find(|field| field.name == "x-internal")
        .unwrap();
    let reused = Request {
        headers: vec![header],
        ..Request::default()
    };
    assert!(reused.disk_snapshot().headers[0].value.is_empty());
    request.headers.retain(|header| header.name != "X-Internal");
    request.body = Body {
        kind: BodyKind::Urlencoded,
        fields: vec![Field::new("x", "a b"), Field::new("x", "&")],
        ..Body::default()
    };
    let response = execute(&session, &request);
    assert!(response.text().contains("x=a+b&x=%26"));
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("sample.bin");
    std::fs::write(&file, [0, 255, 1, 2]).unwrap();
    request.body = Body {
        kind: BodyKind::Binary,
        path: Some(file.clone()),
        ..Body::default()
    };
    execute(&session, &request);
    assert!(
        server
            .requests
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .ends_with(&[0, 255, 1, 2])
    );
    request.body = Body {
        kind: BodyKind::Multipart,
        fields: vec![
            Field::new("text", "hello"),
            Field {
                file: true,
                path: Some(file),
                filename: "sent.bin".into(),
                content_type: "application/octet-stream".into(),
                ..Field::new("upload", "")
            },
        ],
        ..Body::default()
    };
    execute(&session, &request);
    let sent = server.requests.lock().unwrap().last().unwrap().clone();
    assert!(sent.windows(4).any(|w| w == [0, 255, 1, 2]));
    assert!(String::from_utf8_lossy(&sent).contains("filename=\"sent.bin\""));
    let redirect = Request {
        url: server.url("/redirect"),
        ..Request::default()
    };
    assert_eq!(execute(&session, &redirect).status, 302);
    let settings = Settings {
        follow_redirects: true,
        ..Settings::default()
    };
    let response = session
        .execute(&redirect, &settings, &[], &AtomicBool::new(false))
        .unwrap();
    assert_eq!(response.status, 200);
    execute(
        &session,
        &Request {
            url: server.url("/cookie"),
            ..Request::default()
        },
    );
    let mut cookies = Request {
        url: server.url("/echo"),
        ..Request::default()
    };
    assert!(
        execute(&session, &cookies)
            .text()
            .contains("cookie: sid=synthetic")
    );
    let cookie_opt_out = Request {
        cookies: false,
        ..cookies.clone()
    };
    assert!(
        !execute(&session, &cookie_opt_out)
            .text()
            .contains("sid=synthetic")
    );
    cookies.headers.push(Field::new("Cookie", ""));
    assert!(!execute(&session, &cookies).text().contains("sid=synthetic"));
    session.clear_cookies();
    cookies.headers.clear();
    assert!(!execute(&session, &cookies).text().contains("sid=synthetic"));
    assert_eq!(
        execute(
            &session,
            &Request {
                url: server.url("/binary"),
                ..Request::default()
            }
        )
        .body
        .as_ref(),
        vec![0, 255, 13, 10, 128, 42]
    );
    assert_eq!(
        execute(
            &session,
            &Request {
                url: server.url("/large"),
                ..Request::default()
            }
        )
        .body
        .len(),
        2 * 1024 * 1024
    );
    let compressed = execute(
        &session,
        &Request {
            url: server.url("/gzip"),
            ..Request::default()
        },
    );
    assert_eq!(compressed.text(), r#"{"compressed":true}"#);
    assert_eq!(compressed.header("content-encoding"), "gzip");
    assert_eq!(
        compressed.header("content-length"),
        include_bytes!("fixtures/api/gzip-response.bin")
            .len()
            .to_string()
    );
    assert_eq!(
        execute(
            &session,
            &Request {
                url: server.url("/charset"),
                ..Request::default()
            }
        )
        .text(),
        "café"
    );
}
#[test]
fn batch_substitutes_environment_variables_and_supports_stop_on_failure() {
    let server = Server::new();
    let session = Session::default();
    let mut api = SavedApi::default();
    let c = Container {
        name: "Workflow".into(),
        kind: ContainerKind::Project,
        ..Container::default()
    };
    let parent = c.id.clone();
    api.containers.push(c);
    api.environments.push(Environment {
        id: "local".into(),
        name: "Local".into(),
        variables: vec![
            Field::new("base", server.url("")),
            Field::new("id", "42"),
            Field::new("created", "201"),
        ],
    });
    api.active_environment = Some("local".into());
    let create = Request {
        name: "Create".into(),
        parent: Some(parent.clone()),
        method: "POST".into(),
        url: "${\"base\"}/create".into(),
        assertions: vec![Assertion {
            expected: "${created}".into(),
            ..Assertion::default()
        }],
        ..Request::default()
    };
    let verify = Request {
        name: "Verify".into(),
        parent: Some(parent.clone()),
        url: "${\"base\"}/items/${id}".into(),
        assertions: vec![Assertion {
            target: Target::JsonPath,
            selector: "$.verified".into(),
            operator: Operator::Equal,
            expected: "true".into(),
            enabled: true,
        }],
        ..Request::default()
    };
    api.requests = vec![create, verify];
    let steps = run(
        &session,
        &api,
        api.run_order(&parent).unwrap(),
        true,
        &AtomicBool::new(false),
    );
    assert_eq!(steps.len(), 2);
    assert!(steps.iter().all(|s| s.passed()));
    assert!(
        steps[1]
            .response
            .as_ref()
            .unwrap()
            .url
            .ends_with("/items/42")
    );
    api.requests[0].url = server.url("/fail");
    let before = server.requests.lock().unwrap().len();
    let steps = run(
        &session,
        &api,
        api.run_order(&parent).unwrap(),
        true,
        &AtomicBool::new(false),
    );
    assert_eq!(steps.len(), 1);
    assert!(!steps[0].passed());
    assert_eq!(server.requests.lock().unwrap().len(), before + 1);
}
#[test]
fn cancellation_closes_network_and_timeout_is_a_failure() {
    let server = Server::new();
    let cancel = Arc::new(AtomicBool::new(false));
    let active = cancel.clone();
    let request = Request {
        url: server.url("/stall"),
        ..Request::default()
    };
    let worker = thread::spawn(move || {
        Session::default().execute(&request, &Settings::default(), &[], &active)
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while server.requests.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    cancel.store(true, Ordering::Relaxed);
    let started = Instant::now();
    let error = worker.join().unwrap().unwrap_err();
    assert!(error.to_string().contains("取消"), "{error:#}");
    assert!(started.elapsed() < Duration::from_secs(1));
    while !server.closed.load(Ordering::Relaxed) {
        assert!(
            Instant::now() < deadline,
            "cancel must close the active response stream"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let result = Session::default().execute(
        &Request {
            url: server.url("/stall"),
            ..Request::default()
        },
        &Settings {
            timeout_ms: 30,
            ..Settings::default()
        },
        &[],
        &AtomicBool::new(false),
    );
    assert!(result.is_err());
}
#[test]
fn https_rejects_an_untrusted_certificate_without_changing_system_trust() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/api-tls-identity.json")).unwrap();
    let identity = native_tls::Identity::from_pkcs12(
        &STANDARD.decode(fixture["pfx"].as_str().unwrap()).unwrap(),
        fixture["password"].as_str().unwrap(),
    )
    .unwrap();
    let acceptor = native_tls::TlsAcceptor::new(identity).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let worker = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        acceptor.accept(stream).is_err()
    });
    let result = Session::default().execute(
        &Request {
            url: format!("https://{address}/"),
            ..Request::default()
        },
        &Settings {
            timeout_ms: 2500,
            ..Settings::default()
        },
        &[],
        &AtomicBool::new(false),
    );
    let error = format!("{:#}", result.unwrap_err());
    assert!(
        error.to_ascii_lowercase().contains("certificate") || error.contains("证书"),
        "{error}"
    );
    assert!(worker.join().unwrap());
}
