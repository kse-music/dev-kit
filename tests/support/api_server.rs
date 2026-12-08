// Synthetic loopback fixture shared by integration tests and manual acceptance.
use serde_json::json;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
pub(super) struct Server {
    pub(super) address: String,
    stop: Arc<AtomicBool>,
    pub(super) requests: Arc<Mutex<Vec<Vec<u8>>>>,
    pub(super) closed: Arc<AtomicBool>,
    pub(super) connections: Arc<AtomicUsize>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Server {
    pub(super) fn new() -> Self {
        Self::start(false)
    }
    pub(super) fn keep_alive() -> Self {
        Self::start(true)
    }
    fn start(keep_alive: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback API fixture");
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let connections = Arc::new(AtomicUsize::new(0));
        let stopping = stop.clone();
        let captured = requests.clone();
        let disconnected = closed.clone();
        let accepted = connections.clone();
        let worker = thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        accepted.fetch_add(1, Ordering::Relaxed);
                        let captured = captured.clone();
                        let disconnected = disconnected.clone();
                        thread::spawn(move || handle(stream, captured, disconnected, keep_alive));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("fixture accept: {e}"),
                }
            }
        });
        Self {
            address,
            stop,
            requests,
            closed,
            connections,
            thread: Some(worker),
        }
    }
    pub(super) fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}
fn handle(
    mut stream: TcpStream,
    captured: Arc<Mutex<Vec<Vec<u8>>>>,
    closed: Arc<AtomicBool>,
    keep_alive: bool,
) {
    stream.set_nonblocking(false).unwrap();
    if keep_alive {
        stream.set_nodelay(true).unwrap();
    }
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    while handle_request(&mut stream, &captured, &closed, keep_alive) {}
}

fn handle_request(
    stream: &mut TcpStream,
    captured: &Mutex<Vec<Vec<u8>>>,
    closed: &AtomicBool,
    keep_alive: bool,
) -> bool {
    let mut request = Vec::new();
    let mut byte = [0];
    while !request.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return false;
        }
        request.push(byte[0]);
    }
    let headers = String::from_utf8_lossy(&request).into_owned();
    let content_length = headers
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                .map(|(_, v)| v.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    if content_length > 0 {
        let mut body = vec![0; content_length];
        stream.read_exact(&mut body).unwrap();
        request.extend(body);
    }
    if headers
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        loop {
            let mut line = Vec::new();
            while !line.ends_with(b"\r\n") {
                stream.read_exact(&mut byte).unwrap();
                line.push(byte[0]);
            }
            let length = usize::from_str_radix(String::from_utf8_lossy(&line).trim(), 16).unwrap();
            let mut chunk = vec![0; length + 2];
            stream.read_exact(&mut chunk).unwrap();
            request.extend(&chunk[..length]);
            if length == 0 {
                break;
            }
        }
    }
    captured.lock().unwrap().push(request.clone());
    let path = headers
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap();
    if let Some((bytes, marker)) = path
        .strip_prefix("/batch-binary/")
        .and_then(|parameters| parameters.split_once('/'))
        .and_then(|(bytes, marker)| {
            Some((bytes.parse::<usize>().ok()?, marker.parse::<u8>().ok()?))
        })
    {
        let block = [marker; 64 * 1024];
        if write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {bytes}\r\nConnection: close\r\n\r\n"
        )
        .is_ok()
        {
            let mut left = bytes;
            while left > 0 {
                let size = left.min(block.len());
                if stream.write_all(&block[..size]).is_err() {
                    break;
                }
                left -= size;
            }
        }
        return false;
    }
    let chat_question = (path == "/chat2db/chat/completions").then(|| {
        let (_, body) = request.split_at(headers.len());
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        request["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    if path.starts_with("/stall") || chat_question.as_deref() == Some("Cancel this request") {
        // Leave enough time to exercise cancellation from the native window.
        stream
            .set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\nx");
        loop {
            match stream.read(&mut byte) {
                Ok(0) => {
                    closed.store(true, Ordering::Relaxed);
                    break;
                }
                Ok(_) => continue,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::ConnectionAborted
                            | std::io::ErrorKind::BrokenPipe
                    ) =>
                {
                    closed.store(true, Ordering::Relaxed);
                    break;
                }
                Err(_) => break,
            }
        }
        return false;
    }
    let redirect_header;
    let (status, extra, body) = if let Some(question) = chat_question {
        let content = if question.starts_with("DevKit model connection test.") {
            "OK".to_owned()
        } else if question == "Find available Mongo items" {
            json!({
                "message": "MongoDB query",
                "command": r#"{"find":"items","filter":{"stock":{"$gt":0}}}"#,
            })
            .to_string()
        } else if question == "Review Mongo write" {
            json!({
                "message": "MongoDB write",
                "command": r#"{"aggregate":"items","pipeline":[{"$merge":"archive"}],"cursor":{}}"#,
            })
            .to_string()
        } else if question == "Search Elasticsearch items" {
            json!({
                "message": "Elasticsearch query",
                "command": "POST /items/_search\n{\"query\":{\"match\":{\"name\":\"中文\"}}}",
            })
            .to_string()
        } else if question == "Review Elasticsearch write" {
            json!({"message": "Elasticsearch write", "command": "DELETE /items"}).to_string()
        } else if question == "Read the Redis key absent" {
            json!({"message": "Redis query", "command": r#"["GET","absent"]"#}).to_string()
        } else if question == "Review Redis write" {
            json!({"message": "Redis write", "command": r#"["SET","sample key","中文"]"#})
                .to_string()
        } else {
            let sql = match question.as_str() {
                "Add the order count" => "SELECT count(*) FROM orders;",
                "t_user表有多少数据" => "SELECT COUNT(*) AS total FROM t_user;",
                "李四今年买了几台电脑，分别多少钱" => concat!(
                    "SELECT o.total FROM orders o JOIN customers c ON c.id = o.customer_id ",
                    "JOIN products p ON p.id = o.product_id ",
                    "WHERE c.name = '李四' AND p.kind = '电脑' ",
                    "AND o.ordered_at >= date('now', 'start of year') ORDER BY o.id;"
                ),
                "Review risky SQL" => "DELETE FROM t_user;",
                _ => "SELECT total FROM orders ORDER BY id;",
            };
            json!({"message": "SQL draft", "command": sql}).to_string()
        };
        (
            "200 OK",
            "Content-Type: application/json\r\n",
            json!({"choices": [{"finish_reason": "stop", "message": {"content": content}}]})
                .to_string()
                .into_bytes(),
        )
    } else if path == "/docs/openapi.json" {
        (
            "200 OK",
            "Content-Type: application/json\r\n",
            br#"{"openapi":"3.1.0","info":{"title":"Items API"},"paths":{
                "/items/{item_id}":{"get":{"summary":"Get item","tags":["catalog"],"parameters":[
                    {"name":"item_id","in":"path","required":true,"schema":{"type":"string"}}
                ]}},
                "/featured":{"get":{"summary":"Featured items","tags":["catalog"]}}
            }}"#
            .to_vec(),
        )
    } else if let Some(location) = path.strip_prefix("/redirect-to?") {
        redirect_header = format!("Location: {location}\r\n");
        ("302 Found", redirect_header.as_str(), vec![])
    } else if path == "/redirect-slow" {
        thread::sleep(Duration::from_millis(300));
        ("302 Found", "Location: /slow\r\n", vec![])
    } else if path == "/slow" {
        thread::sleep(Duration::from_millis(300));
        ("200 OK", "", b"ok".to_vec())
    } else if path.starts_with("/redirect") {
        ("302 Found", "Location: /echo\r\n", vec![])
    } else if path.starts_with("/cookie") {
        (
            "200 OK",
            "Set-Cookie: sid=synthetic; Path=/; HttpOnly\r\n",
            b"ok".to_vec(),
        )
    } else if path.starts_with("/create") {
        (
            "201 Created",
            "Content-Type: application/json\r\n",
            br#"{"id":42}"#.to_vec(),
        )
    } else if path.starts_with("/items/42") {
        (
            "200 OK",
            "Content-Type: application/json\r\n",
            br#"{"id":42,"verified":true}"#.to_vec(),
        )
    } else if path.starts_with("/fail") {
        ("500 Internal Server Error", "", vec![])
    } else if path.starts_with("/html") {
        ("200 OK", "Content-Type: text/html\r\n", br#"<h1>API preview</h1><a href='/echo'>Next</a><form action='/echo' method='post'><input name='message' value='demo'></form>"#.to_vec())
    } else if path.starts_with("/xml") {
        (
            "200 OK",
            "Content-Type: application/xml\r\n",
            br#"<root><item id="42">demo</item></root>"#.to_vec(),
        )
    } else if path.starts_with("/gzip") {
        (
            "200 OK",
            "Content-Type: application/json\r\nContent-Encoding: gzip\r\n",
            include_bytes!("../fixtures/api/gzip-response.bin").to_vec(),
        )
    } else if path.starts_with("/charset") {
        (
            "200 OK",
            "Content-Type: text/plain; Charset=ISO-8859-1\r\n",
            vec![b'c', b'a', b'f', 0xe9],
        )
    } else if path.starts_with("/binary") {
        (
            "200 OK",
            "Content-Type: application/octet-stream\r\n",
            vec![0, 255, 13, 10, 128, 42],
        )
    } else if path.starts_with("/large") {
        (
            "200 OK",
            "Content-Type: text/plain\r\n",
            vec![b'x'; 2 * 1024 * 1024],
        )
    } else {
        (
            "200 OK",
            "Content-Type: application/json\r\n",
            json!({"request":String::from_utf8_lossy(&request)})
                .to_string()
                .into_bytes(),
        )
    };
    let connection = if keep_alive { "keep-alive" } else { "close" };
    let head = format!(
        "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: {connection}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).is_ok() && stream.write_all(&body).is_ok() && keep_alive
}
