#![allow(clippy::err_expect)] // App/HttpServer bind errors checked via .err()

use kian_core::{
    App, AppConfig, ErrorCode, HttpServer, KianError, LogLevel, Logger, MemorySink, Method,
    Response, ServerConfig, ServerState,
};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn quiet_app() -> App {
    app_with_shutdown(5000)
}

fn app_with_shutdown(shutdown_timeout_ms: u64) -> App {
    App::with_logger(
        AppConfig::new("demo").with_shutdown_timeout_ms(shutdown_timeout_ms),
        Logger::with_sink(LogLevel::Error, Box::new(MemorySink::new())),
    )
    .expect("valid config")
}

fn serve(app: App) -> HttpServer {
    serve_with(app, ServerConfig::default())
}

fn serve_with(mut app: App, config: ServerConfig) -> HttpServer {
    app.start().expect("start");
    HttpServer::bind(Arc::new(app), config).expect("bind")
}

struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl HttpResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

fn parse_response(raw: &[u8]) -> HttpResponse {
    let text = String::from_utf8_lossy(raw).into_owned();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("no header terminator in {text:?}"));
    let mut lines = head.lines();
    let status_line = lines.next().expect("status line");
    let status: u16 = status_line
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("bad status line {status_line:?}"));
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    HttpResponse {
        status,
        headers,
        body: body.to_string(),
    }
}

/// Send raw bytes, read until the server closes, parse the response.
fn raw_request(port: u16, bytes: &[u8]) -> HttpResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    stream.write_all(bytes).expect("write request");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read response");
    parse_response(&raw)
}

fn wait_until(flag: &AtomicBool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !flag.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "handler never started");
        std::thread::sleep(Duration::from_millis(2));
    }
}

// Checklist 1: GET param route over a socket.
#[test]
fn get_param_route_over_socket() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/users/:id", |req| {
            let mut res = Response::json(
                200,
                format!("{{\"id\":\"{}\"}}", req.param("id").unwrap_or("")),
            );
            // Framing headers set by the handler must be overwritten.
            res.headers
                .push(("content-length".to_string(), "999".to_string()));
            res.headers
                .push(("connection".to_string(), "keep-alive".to_string()));
            res.headers
                .push(("x-custom".to_string(), "kept".to_string()));
            Ok(res)
        })
        .expect("register");
    let mut server = serve(app);
    assert_eq!(server.host(), "127.0.0.1");
    assert_ne!(server.port(), 0);
    assert_eq!(server.state(), ServerState::Listening);
    assert_eq!(server.state().as_str(), "listening");

    let res = raw_request(
        server.port(),
        b"GET /users/42 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(res.status, 200);
    assert_eq!(res.body, "{\"id\":\"42\"}");
    assert_eq!(res.header("content-type"), Some("application/json"));
    assert_eq!(
        res.header("content-length"),
        Some(res.body.len().to_string().as_str())
    );
    assert_eq!(res.header("connection"), Some("close"));
    assert_eq!(res.header("x-custom"), Some("kept"));
    server.stop().expect("stop");
    assert_eq!(server.state(), ServerState::Stopped);
}

// Checklist 2: POST body echo, lowercased request headers, query target.
#[test]
fn post_body_echo_lowercased_headers_and_query() {
    let mut app = quiet_app();
    app.router_mut()
        .post("/echo", |req| {
            let header = |name: &str| {
                req.headers
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| v.as_str())
                    .unwrap_or("<missing>")
            };
            Ok(Response::json(
                200,
                format!(
                    "{{\"body\":{:?},\"xThing\":{:?},\"xDup\":{:?}}}",
                    req.body.as_deref().unwrap_or("<none>"),
                    header("x-thing"),
                    header("x-dup")
                ),
            ))
        })
        .expect("register");
    let mut server = serve(app);

    let res = raw_request(
        server.port(),
        b"POST /echo?tab=a HTTP/1.1\r\nHost: localhost\r\nX-Thing: Hello\r\nX-Dup: one\r\nX-Dup: two\r\nContent-Length: 5\r\n\r\nhello",
    );
    assert_eq!(res.status, 200);
    assert_eq!(
        res.body,
        "{\"body\":\"hello\",\"xThing\":\"Hello\",\"xDup\":\"one, two\"}"
    );
    server.stop().expect("stop");
}

// Checklist 3: unknown path -> 404 exact error JSON.
#[test]
fn unknown_path_is_404_error_json() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/users/:id", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let mut server = serve(app);

    let res = raw_request(server.port(), b"GET /nope HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(res.status, 404);
    assert_eq!(res.header("content-type"), Some("application/json"));
    assert_eq!(
        res.body,
        "{\"error\":{\"code\":\"route.not_found\",\"message\":\"No route for GET /nope.\"}}"
    );
    server.stop().expect("stop");
}

// Checklist 4: wrong method -> 405 + allow header.
#[test]
fn wrong_method_is_405_with_allow() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/thing", |_| Ok(Response::json(200, "{}")))
        .expect("get");
    app.router_mut()
        .add(Method::Put, "/thing", |_| Ok(Response::json(200, "{}")))
        .expect("put");
    let mut server = serve(app);

    let res = raw_request(
        server.port(),
        b"POST /thing HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(res.status, 405);
    assert_eq!(res.header("allow"), Some("GET, PUT"));
    assert!(res.body.contains("\"code\":\"route.method_not_allowed\""));
    server.stop().expect("stop");
}

// Checklist 5: validation.failed -> 422; handler failure/panic -> 500.
#[test]
fn handler_validation_and_failure_statuses() {
    let mut app = quiet_app();
    app.router_mut()
        .post("/validate", |_| {
            Err(KianError::new(ErrorCode::ValidationFailed, "Bad input."))
        })
        .expect("validate");
    app.router_mut()
        .get("/fail", |_| {
            Err(KianError::new(ErrorCode::HandlerError, "Handler failed."))
        })
        .expect("fail");
    app.router_mut()
        .get("/panic", |_| panic!("handler exploded"))
        .expect("panic");
    let mut server = serve(app);

    let res = raw_request(
        server.port(),
        b"POST /validate HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(res.status, 422);
    assert_eq!(
        res.body,
        "{\"error\":{\"code\":\"validation.failed\",\"message\":\"Bad input.\"}}"
    );

    for path in ["/fail", "/panic"] {
        let res = raw_request(
            server.port(),
            format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes(),
        );
        assert_eq!(res.status, 500, "{path}");
        assert_eq!(
            res.body, "{\"error\":{\"code\":\"handler.error\",\"message\":\"Handler failed.\"}}",
            "{path}"
        );
    }
    server.stop().expect("stop");
}

// Checklist 6: unsupported method -> 501.
#[test]
fn unsupported_method_is_501() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/thing", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let mut server = serve(app);

    let res = raw_request(
        server.port(),
        b"PATCH /thing HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(res.status, 501);
    assert_eq!(
        res.body,
        "{\"error\":{\"code\":\"http.method_not_supported\",\"message\":\"Method PATCH is not supported.\"}}"
    );
    server.stop().expect("stop");
}

// Checklist 7: malformed request, chunked body, invalid UTF-8 body -> 400.
#[test]
fn malformed_chunked_and_invalid_utf8_are_400() {
    let mut app = quiet_app();
    app.router_mut()
        .post("/echo", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let mut server = serve(app);
    let port = server.port();

    let res = raw_request(port, b"HELLO\r\n\r\n");
    assert_eq!(res.status, 400);
    assert_eq!(
        res.body,
        "{\"error\":{\"code\":\"http.bad_request\",\"message\":\"Malformed HTTP request.\"}}"
    );

    let res = raw_request(
        port,
        b"POST /echo HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
    );
    assert_eq!(res.status, 400);
    assert!(res
        .body
        .contains("Chunked transfer-encoding is not supported."));

    let mut invalid_utf8 = b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\n".to_vec();
    invalid_utf8.extend_from_slice(&[0xff, 0xfe]);
    let res = raw_request(port, &invalid_utf8);
    assert_eq!(res.status, 400);
    assert!(res.body.contains("\"code\":\"http.bad_request\""));

    // Duplicate and invalid Content-Length, and a target not starting
    // with "/" are also 400.
    for raw in [
        &b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\na"[..],
        &b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: nope\r\n\r\n"[..],
        &b"GET http://example.com/ HTTP/1.1\r\nHost: x\r\n\r\n"[..],
    ] {
        let res = raw_request(port, raw);
        assert_eq!(res.status, 400, "{}", String::from_utf8_lossy(raw));
        assert!(res.body.contains("\"code\":\"http.bad_request\""));
    }
    server.stop().expect("stop");
}

// Checklist 8: body over maxBodyBytes -> 413, before the body is read.
#[test]
fn body_over_limit_is_413() {
    let mut app = quiet_app();
    app.router_mut()
        .post("/echo", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let mut server = serve_with(app, ServerConfig::default().with_max_body_bytes(8));

    // Declare an oversized body but never send it: the 413 must not wait.
    let res = raw_request(
        server.port(),
        b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 100\r\n\r\n",
    );
    assert_eq!(res.status, 413);
    assert!(res.body.contains("\"code\":\"http.payload_too_large\""));
    server.stop().expect("stop");
}

// Checklist 9: oversized header block -> 431.
#[test]
fn oversized_headers_are_431() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let mut server = serve(app);

    let mut raw = b"GET / HTTP/1.1\r\nHost: x\r\nX-Big: ".to_vec();
    raw.extend(std::iter::repeat_n(b'a', 20_000));
    raw.extend_from_slice(b"\r\n\r\n");
    let res = raw_request(server.port(), &raw);
    assert_eq!(res.status, 431);
    assert!(res.body.contains("\"code\":\"http.headers_too_large\""));
    server.stop().expect("stop");
}

// Checklist 10: bind failure, invalid options, non-running app.
#[test]
fn bind_failures_invalid_options_and_non_running_app() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let mut server = serve(app);
    let port = server.port();

    // Second bind on the same port.
    let mut other = quiet_app();
    other.start().expect("start other");
    let err = HttpServer::bind(Arc::new(other), ServerConfig::default().with_port(port))
        .err()
        .expect("port in use");
    assert_eq!(err.code, ErrorCode::HttpBindFailed);
    assert_eq!(err.code.as_str(), "http.bind_failed");
    assert_eq!(err.message, format!("Failed to bind 127.0.0.1:{port}."));
    assert_eq!(err.detail("host"), Some("127.0.0.1"));
    assert_eq!(err.detail("port"), Some(port.to_string().as_str()));

    // Invalid options name the key.
    for (config, key) in [
        (ServerConfig::default().with_host(""), "host"),
        (
            ServerConfig::default().with_max_body_bytes(0),
            "maxBodyBytes",
        ),
        (
            ServerConfig::default().with_request_timeout_ms(0),
            "requestTimeoutMs",
        ),
    ] {
        let mut running = quiet_app();
        running.start().expect("start");
        let err = HttpServer::bind(Arc::new(running), config)
            .err()
            .expect("invalid options");
        assert_eq!(err.code.as_str(), "config.invalid");
        assert_eq!(err.detail("key"), Some(key));
    }

    // App not running yet.
    let err = HttpServer::bind(Arc::new(quiet_app()), ServerConfig::default())
        .err()
        .expect("not running");
    assert_eq!(err.code.as_str(), "app.invalid_state");
    assert_eq!(err.detail("action"), Some("serve"));
    assert_eq!(err.detail("state"), Some("configured"));

    server.stop().expect("stop");
}

// Checklist 11: graceful stop drains an in-flight request, is idempotent,
// and refuses new connections afterwards.
#[test]
fn graceful_stop_drains_in_flight() {
    let started = Arc::new(AtomicBool::new(false));
    let mut app = quiet_app();
    {
        let started = Arc::clone(&started);
        app.router_mut()
            .get("/slow", move |_| {
                started.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(300));
                Ok(Response::json(200, "{\"slow\":true}"))
            })
            .expect("register");
    }
    let mut server = serve(app);
    let port = server.port();

    let client =
        std::thread::spawn(move || raw_request(port, b"GET /slow HTTP/1.1\r\nHost: x\r\n\r\n"));
    wait_until(&started);
    let stop_started = Instant::now();
    server.stop().expect("stop");
    assert!(
        stop_started.elapsed() >= Duration::from_millis(150),
        "stop returned before the in-flight request drained"
    );
    let res = client.join().expect("client thread");
    assert_eq!(res.status, 200);
    assert_eq!(res.body, "{\"slow\":true}");

    server.stop().expect("second stop is a no-op");
    assert_eq!(server.state(), ServerState::Stopped);
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_err(),
        "connections must be refused after stop"
    );
}

// Checklist 12: shutdown timeout force-closes a slower handler; stop
// returns promptly and the client gets no complete response.
#[test]
fn shutdown_timeout_force_closes_slow_handler() {
    let started = Arc::new(AtomicBool::new(false));
    let mut app = app_with_shutdown(100);
    {
        let started = Arc::clone(&started);
        app.router_mut()
            .get("/slow", move |_| {
                started.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(2000));
                Ok(Response::json(200, "{\"slow\":true}"))
            })
            .expect("register");
    }
    let mut server = serve(app);
    let port = server.port();

    let client = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        stream
            .write_all(b"GET /slow HTTP/1.1\r\nHost: x\r\n\r\n")
            .expect("write");
        let mut raw = Vec::new();
        let _ = stream.read_to_end(&mut raw);
        raw
    });
    wait_until(&started);
    let stop_started = Instant::now();
    server.stop().expect("stop");
    assert!(
        stop_started.elapsed() < Duration::from_millis(1000),
        "stop must return promptly after the shutdown timeout"
    );
    let raw = client.join().expect("client thread");
    assert!(
        !String::from_utf8_lossy(&raw).contains("{\"slow\":true}"),
        "client must not receive a complete response: {raw:?}"
    );
}

// Checklist 13: slow client (partial headers) -> 408.
#[test]
fn slow_client_gets_408() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let mut server = serve_with(app, ServerConfig::default().with_request_timeout_ms(150));

    let started = Instant::now();
    let res = raw_request(server.port(), b"GET / HTTP/1.1\r\nHost: x");
    assert_eq!(res.status, 408);
    assert!(res.body.contains("\"code\":\"http.request_timeout\""));
    assert!(started.elapsed() >= Duration::from_millis(100));
    server.stop().expect("stop");
}

// Checklist 14: invalid handler status / CRLF header -> 500 handler.error.
#[test]
fn invalid_handler_response_is_500() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/low-status", |_| Ok(Response::new(99, "nope")))
        .expect("low");
    app.router_mut()
        .get("/high-status", |_| Ok(Response::new(600, "nope")))
        .expect("high");
    app.router_mut()
        .get("/crlf", |_| {
            let mut res = Response::json(200, "{}");
            res.headers
                .push(("x-bad".to_string(), "a\r\nInjected: 1".to_string()));
            Ok(res)
        })
        .expect("crlf");
    app.router_mut()
        .get("/bad-name", |_| {
            let mut res = Response::json(200, "{}");
            res.headers
                .push(("bad name".to_string(), "value".to_string()));
            Ok(res)
        })
        .expect("bad name");
    let mut server = serve(app);

    for path in ["/low-status", "/high-status", "/crlf", "/bad-name"] {
        let res = raw_request(
            server.port(),
            format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes(),
        );
        assert_eq!(res.status, 500, "{path}");
        assert_eq!(
            res.body, "{\"error\":{\"code\":\"handler.error\",\"message\":\"Handler failed.\"}}",
            "{path}"
        );
    }
    server.stop().expect("stop");
}

#[test]
fn expect_100_continue_is_honored() {
    let mut app = quiet_app();
    app.router_mut()
        .post("/echo", |req| {
            Ok(Response::new(200, req.body.clone().unwrap_or_default()))
        })
        .expect("register");
    let mut server = serve(app);

    let mut stream = TcpStream::connect(("127.0.0.1", server.port())).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    stream
        .write_all(
            b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nExpect: 100-continue\r\n\r\n",
        )
        .expect("write headers");
    // Read the interim response head.
    let mut interim = Vec::new();
    let mut byte = [0u8; 1];
    while !interim.ends_with(b"\r\n\r\n") {
        let n = stream.read(&mut byte).expect("read interim");
        assert!(n > 0, "connection closed before 100 Continue");
        interim.extend_from_slice(&byte[..n]);
    }
    assert_eq!(
        String::from_utf8_lossy(&interim),
        "HTTP/1.1 100 Continue\r\n\r\n"
    );
    stream.write_all(b"hello").expect("write body");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read final");
    let res = parse_response(&raw);
    assert_eq!(res.status, 200);
    assert_eq!(res.body, "hello");
    server.stop().expect("stop");
}

#[test]
fn status_204_has_empty_body() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/empty", |_| Ok(Response::new(204, "ignored")))
        .expect("register");
    let mut server = serve(app);

    let res = raw_request(server.port(), b"GET /empty HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(res.status, 204);
    assert_eq!(res.body, "");
    assert_eq!(res.header("content-length"), Some("0"));
    server.stop().expect("stop");
}

#[test]
fn drop_releases_listening_port() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let server = serve(app);
    let port = server.port();
    drop(server);

    // The same port binds again immediately: Drop did not leak it.
    let mut app = quiet_app();
    app.router_mut()
        .get("/", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let mut server = serve_with(app, ServerConfig::default().with_port(port));
    let res = raw_request(port, b"GET / HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(res.status, 200);
    server.stop().expect("stop");
}

#[test]
fn logs_listening_and_stopped() {
    let sink = Arc::new(MemorySink::new());
    struct Shared(Arc<MemorySink>);
    impl kian_core::Sink for Shared {
        fn write(&self, record: &kian_core::LogRecord) {
            self.0.write(record);
        }
    }
    let mut app = App::with_logger(
        AppConfig::new("demo"),
        Logger::with_sink(LogLevel::Info, Box::new(Shared(Arc::clone(&sink)))),
    )
    .expect("valid config");
    app.router_mut()
        .get("/", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let mut server = serve(app);
    let port = server.port();
    server.stop().expect("stop");

    let records = sink.records();
    let listening = records
        .iter()
        .find(|r| r.message == "http listening")
        .expect("listening log");
    assert_eq!(listening.level, LogLevel::Info);
    assert!(listening
        .fields
        .contains(&("host".to_string(), "127.0.0.1".to_string())));
    assert!(listening
        .fields
        .contains(&("port".to_string(), port.to_string())));
    assert!(records.iter().any(|r| r.message == "http stopped"));
}
