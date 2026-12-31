#![allow(clippy::err_expect)] // App/HttpServer bind errors checked via .err()

use kian_core::{
    cors_middleware, App, AppConfig, CorsOptions, ErrorCode, HttpServer, KianError, LogLevel,
    Logger, MemorySink, Method, Response, ServerConfig, ServerState,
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

fn serve_with(app: App, config: ServerConfig) -> HttpServer {
    app.start().expect("start");
    HttpServer::bind(Arc::new(app), config).expect("bind")
}

struct HttpResponse {
    status: u16,
    status_line: String,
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
        status_line: status_line.to_string(),
        headers,
        body: body.to_string(),
    }
}

/// Replace the generated request id with a placeholder so exact problem
/// bodies can be asserted (slice 5).
fn normalize_problem(body: &str) -> String {
    let Some(start) = body.find("\"requestId\":\"") else {
        return body.to_string();
    };
    let value_start = start + "\"requestId\":\"".len();
    let Some(end) = body[value_start..].find('"') else {
        return body.to_string();
    };
    format!(
        "{}req_test{}",
        &body[..value_start],
        &body[value_start + end..]
    )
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

fn raw_request_host(host: &str, port: u16, bytes: &[u8]) -> HttpResponse {
    let mut stream = TcpStream::connect((host, port)).expect("connect");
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
    let server = serve(app);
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
    assert_eq!(res.header("date"), None);
    // Wire order: handler headers, then content-length, then connection.
    let names: Vec<&str> = res.headers.iter().map(|(n, _)| n.as_str()).collect();
    let pos = |name: &str| names.iter().position(|n| *n == name).expect(name);
    assert!(pos("x-custom") < pos("content-length"));
    assert!(pos("content-length") < pos("connection"));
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
                    "{{\"body\":{:?},\"xThing\":{:?},\"xDup\":{:?},\"cookie\":{:?}}}",
                    req.body.as_deref().unwrap_or("<none>"),
                    header("x-thing"),
                    header("x-dup"),
                    header("cookie")
                ),
            ))
        })
        .expect("register");
    let server = serve(app);

    let res = raw_request(
        server.port(),
        b"POST /echo?tab=a HTTP/1.1\r\nHost: localhost\r\nX-Thing: Hello\r\nX-Dup: one\r\nX-Dup: two\r\nCookie: a=1\r\nCookie: b=2\r\nContent-Length: 5\r\n\r\nhello",
    );
    assert_eq!(res.status, 200);
    assert_eq!(
        res.body,
        "{\"body\":\"hello\",\"xThing\":\"Hello\",\"xDup\":\"one, two\",\"cookie\":\"a=1, b=2\"}"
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
    let server = serve(app);

    let res = raw_request(server.port(), b"GET /nope HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(res.status, 404);
    assert_eq!(res.header("content-type"), Some("application/problem+json"));
    assert_eq!(
        normalize_problem(&res.body),
        "{\"type\":\"about:blank\",\"title\":\"Not Found\",\"status\":404,\"detail\":\"No route for GET /nope.\",\"code\":\"route.not_found\",\"requestId\":\"req_test\"}"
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
    let server = serve(app);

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
    let server = serve(app);

    let res = raw_request(
        server.port(),
        b"POST /validate HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(res.status, 422);
    assert_eq!(
        normalize_problem(&res.body),
        "{\"type\":\"about:blank\",\"title\":\"Unprocessable Entity\",\"status\":422,\"detail\":\"Bad input.\",\"code\":\"validation.failed\",\"requestId\":\"req_test\"}"
    );

    for path in ["/fail", "/panic"] {
        let res = raw_request(
            server.port(),
            format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes(),
        );
        assert_eq!(res.status, 500, "{path}");
        assert_eq!(
            normalize_problem(&res.body), "{\"type\":\"about:blank\",\"title\":\"Internal Server Error\",\"status\":500,\"detail\":\"Handler failed.\",\"code\":\"handler.error\",\"requestId\":\"req_test\"}",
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
    let server = serve(app);

    let res = raw_request(
        server.port(),
        b"TRACE /thing HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(res.status, 501);
    assert_eq!(
        normalize_problem(&res.body),
        "{\"type\":\"about:blank\",\"title\":\"Not Implemented\",\"status\":501,\"detail\":\"Method TRACE is not supported.\",\"code\":\"http.method_not_supported\",\"requestId\":\"req_test\"}"
    );
    // HEAD is 501 with the error body present on the wire (locked).
    let head = raw_request(server.port(), b"HEAD /thing HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(head.status, 501);
    assert_eq!(
        head.header("content-length"),
        Some(head.body.len().to_string().as_str())
    );
    assert!(head.body.contains("Method HEAD is not supported."));
    server.stop().expect("stop");
}

// Checklist 7: malformed request, chunked body, invalid UTF-8 body -> 400.
#[test]
fn malformed_chunked_and_invalid_utf8_are_400() {
    let mut app = quiet_app();
    app.router_mut()
        .post("/echo", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let server = serve(app);
    let port = server.port();

    let res = raw_request(port, b"HELLO\r\n\r\n");
    assert_eq!(res.status, 400);
    assert_eq!(
        normalize_problem(&res.body),
        "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Malformed HTTP request.\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}"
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
    let server = serve_with(app, ServerConfig::default().with_max_body_bytes(8));

    // Declare an oversized body but never send it: the 413 must not wait.
    let res = raw_request(
        server.port(),
        b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 100\r\n\r\n",
    );
    assert_eq!(res.status, 413);
    assert!(res.body.contains("\"code\":\"http.payload_too_large\""));
    // Exactly at the limit is accepted.
    let ok = raw_request(
        server.port(),
        b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 8\r\n\r\n12345678",
    );
    assert_eq!(ok.status, 200);
    server.stop().expect("stop");
}

// Checklist 9: oversized header block -> 431.
#[test]
fn oversized_headers_are_431() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let server = serve(app);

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
    let server = serve(app);
    let port = server.port();

    // Second bind on the same port.
    let other = quiet_app();
    other.start().expect("start other");
    let err = HttpServer::bind(Arc::new(other), ServerConfig::default().with_port(port))
        .err()
        .expect("port in use");
    assert_eq!(err.code, ErrorCode::HttpBindFailed);
    assert_eq!(err.code.as_str(), "http.bind_failed");
    assert_eq!(err.message, format!("Failed to bind 127.0.0.1:{port}."));
    assert_eq!(err.detail("host"), Some("127.0.0.1"));
    assert_eq!(err.detail("port"), Some(port.to_string().as_str()));
    assert_eq!(
        err.remediation.as_deref(),
        Some("Choose a free host and port.")
    );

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
        let running = quiet_app();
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
    let server = serve(app);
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
    let server = serve(app);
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
    let server = serve_with(app, ServerConfig::default().with_request_timeout_ms(150));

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
    let server = serve(app);

    for path in ["/low-status", "/high-status", "/crlf", "/bad-name"] {
        let res = raw_request(
            server.port(),
            format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes(),
        );
        assert_eq!(res.status, 500, "{path}");
        assert_eq!(
            normalize_problem(&res.body), "{\"type\":\"about:blank\",\"title\":\"Internal Server Error\",\"status\":500,\"detail\":\"Handler failed.\",\"code\":\"handler.error\",\"requestId\":\"req_test\"}",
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
    let server = serve(app);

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
    let server = serve(app);

    let res = raw_request(server.port(), b"GET /empty HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(res.status, 204);
    assert_eq!(res.body, "");
    assert_eq!(res.header("content-length"), Some("0"));
    server.stop().expect("stop");

    let mut app = quiet_app();
    app.router_mut()
        .get("/not-modified", |_| Ok(Response::new(304, "ignored")))
        .expect("register");
    let server = serve(app);
    let res = raw_request(
        server.port(),
        b"GET /not-modified HTTP/1.1\r\nHost: x\r\n\r\n",
    );
    assert_eq!(res.status, 304);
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
    let server = serve_with(app, ServerConfig::default().with_port(port));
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
    let server = serve(app);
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

// FireFox parity locks (2026-12-18 amendment).

#[test]
fn locks_option_caps_whitespace_host_and_validation_order() {
    for (config, key) in [
        (
            ServerConfig::default().with_max_body_bytes(2_147_483_648),
            "maxBodyBytes",
        ),
        (
            ServerConfig::default().with_request_timeout_ms(2_147_483_648),
            "requestTimeoutMs",
        ),
        (ServerConfig::default().with_host("   "), "host"),
    ] {
        let running = quiet_app();
        running.start().expect("start");
        let err = HttpServer::bind(Arc::new(running), config)
            .err()
            .expect("invalid options");
        assert_eq!(err.code.as_str(), "config.invalid");
        assert_eq!(err.detail("key"), Some(key));
        if key != "host" {
            assert_eq!(
                err.detail("expected"),
                Some("an integer between 1 and 2147483647")
            );
        }
    }
    // The cap itself is accepted.
    let mut app = quiet_app();
    app.router_mut()
        .get("/", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let server = serve_with(
        app,
        ServerConfig::default()
            .with_max_body_bytes(2_147_483_647)
            .with_request_timeout_ms(2_147_483_647),
    );
    server.stop().expect("stop");

    // Invalid options beat a non-running app (config -> app state -> bind).
    let err = HttpServer::bind(
        Arc::new(quiet_app()),
        ServerConfig::default().with_max_body_bytes(0),
    )
    .err()
    .expect("config first");
    assert_eq!(err.code.as_str(), "config.invalid");
}

#[test]
fn locks_host_is_configured_verbatim_ipv6_and_getters_survive_stop() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/x", |_| Ok(Response::json(200, "{\"ok\":true}")))
        .expect("register");
    let server = serve_with(app, ServerConfig::default().with_host("::1"));
    assert_eq!(server.host(), "::1");
    assert_ne!(server.port(), 0);
    let res = raw_request_host("::1", server.port(), b"GET /x HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(res.status, 200);
    let (host, port) = (server.host().to_string(), server.port());
    server.stop().expect("stop");
    assert_eq!(server.state(), ServerState::Stopped);
    assert_eq!(server.host(), host);
    assert_eq!(server.port(), port);
}

#[test]
fn locks_strict_parser() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/x", |_| Ok(Response::json(200, "{\"ok\":true}")))
        .expect("get");
    app.router_mut()
        .post("/echo", |req| {
            Ok(Response::json(
                200,
                format!("{{\"body\":{:?}}}", req.body.as_deref().unwrap_or("<none>")),
            ))
        })
        .expect("post");
    let server = serve(app);
    let port = server.port();
    let malformed =
        "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Malformed HTTP request.\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}";
    let cases: Vec<(&str, Vec<u8>, u16, &str)> = vec![
        (
            "HTTP/1.0",
            b"GET /x HTTP/1.0\r\nHost: a\r\n\r\n".to_vec(),
            400,
            malformed,
        ),
        (
            "LF only",
            b"GET /x HTTP/1.1\nHost: a\n\n".to_vec(),
            400,
            malformed,
        ),
        (
            "space before colon",
            b"GET /x HTTP/1.1\r\nHost: a\r\nX-A : v\r\n\r\n".to_vec(),
            400,
            malformed,
        ),
        (
            "missing Host",
            b"GET /x HTTP/1.1\r\nX-A: v\r\n\r\n".to_vec(),
            400,
            malformed,
        ),
        (
            "OPTIONS *",
            b"OPTIONS * HTTP/1.1\r\nHost: a\r\n\r\n".to_vec(),
            400,
            "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Request target must start with \\\"/\\\".\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}",
        ),
        (
            "lowercase method",
            b"get /x HTTP/1.1\r\nHost: a\r\n\r\n".to_vec(),
            501,
            "{\"type\":\"about:blank\",\"title\":\"Not Implemented\",\"status\":501,\"detail\":\"Method get is not supported.\",\"code\":\"http.method_not_supported\",\"requestId\":\"req_test\"}",
        ),
        (
            "non-ASCII header value",
            b"GET /x HTTP/1.1\r\nHost: a\r\nX-A: caf\xe9\r\n\r\n".to_vec(),
            400,
            malformed,
        ),
        (
            "transfer-encoding with content-length",
            b"POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\nContent-Length: 3\r\n\r\nabc"
                .to_vec(),
            400,
            "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Chunked transfer-encoding is not supported.\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}",
        ),
    ];
    for (name, raw, status, body) in cases {
        let res = raw_request(port, &raw);
        assert_eq!(res.status, status, "{name}");
        assert_eq!(normalize_problem(&res.body), body, "{name}");
    }

    // Exactly 100 headers accepted, 101 -> 431.
    let headers = |n: usize| {
        let mut raw = b"GET /x HTTP/1.1\r\nHost: a\r\n".to_vec();
        for i in 0..n {
            raw.extend_from_slice(format!("X-H{i}: v\r\n").as_bytes());
        }
        raw.extend_from_slice(b"\r\n");
        raw
    };
    assert_eq!(raw_request(port, &headers(99)).status, 200);
    let too_many = raw_request(port, &headers(100));
    assert_eq!(too_many.status, 431);
    assert!(too_many
        .body
        .contains("\"code\":\"http.headers_too_large\""));

    // Header block at exactly 16384 accepted; Content-Length at exactly
    // maxBodyBytes accepted, leading zeros are a single valid value.
    let prefix = "GET /x HTTP/1.1\r\nHost: a\r\nX-Pad: ";
    let suffix = "\r\n\r\n";
    let at_limit = format!(
        "{prefix}{}{suffix}",
        "a".repeat(16384 - prefix.len() - suffix.len())
    );
    assert_eq!(at_limit.len(), 16384);
    assert_eq!(raw_request(port, at_limit.as_bytes()).status, 200);

    let leading = raw_request(
        port,
        b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 0003\r\n\r\nabc",
    );
    assert_eq!(leading.status, 200);
    assert_eq!(leading.body, "{\"body\":\"abc\"}");

    // A bare LF inside the body is fine (CRLF rule is headers-only).
    let lf_body = raw_request(
        port,
        b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\n\r\na\nb",
    );
    assert_eq!(lf_body.status, 200);
    assert_eq!(lf_body.body, "{\"body\":\"a\\nb\"}");

    // Other Expect values are ignored.
    let expect_other = raw_request(
        port,
        b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\nExpect: banana\r\n\r\nabc",
    );
    assert_eq!(expect_other.status, 200);

    // A pipelined second request is ignored: exactly one response.
    let pipelined = raw_request(
        port,
        b"GET /x HTTP/1.1\r\nHost: a\r\n\r\nGET /x HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert_eq!(pipelined.status, 200);
    assert_eq!(pipelined.body, "{\"ok\":true}");
    server.stop().expect("stop");
}

#[test]
fn locks_handler_status_range_reason_phrases_and_message_normalization() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/s100", |_| Ok(Response::new(100, "x")))
        .expect("s100");
    app.router_mut()
        .get("/s199", |_| Ok(Response::new(199, "x")))
        .expect("s199");
    app.router_mut()
        .get("/teapot", |_| Ok(Response::new(418, "tea")))
        .expect("teapot");
    app.router_mut()
        .get("/s599", |_| Ok(Response::new(599, "edge")))
        .expect("s599");
    app.router_mut()
        .get("/custom-handler-error", |_| {
            Err(KianError::new(
                ErrorCode::HandlerError,
                "secret cause detail",
            ))
        })
        .expect("custom");
    app.router_mut()
        .get("/config-error", |_| {
            Err(KianError::new(
                ErrorCode::ConfigInvalid,
                "Invalid config: \"x\" must be y.",
            ))
        })
        .expect("config");
    app.router_mut()
        .post("/echo", |req| {
            Ok(Response::new(200, req.body.clone().unwrap_or_default()))
        })
        .expect("echo");
    let server = serve(app);
    let port = server.port();

    for path in ["/s100", "/s199"] {
        let res = raw_request(
            port,
            format!("GET {path} HTTP/1.1\r\nHost: a\r\n\r\n").as_bytes(),
        );
        assert_eq!(res.status, 500, "{path}");
        assert_eq!(
            normalize_problem(&res.body),
            "{\"type\":\"about:blank\",\"title\":\"Internal Server Error\",\"status\":500,\"detail\":\"Handler failed.\",\"code\":\"handler.error\",\"requestId\":\"req_test\"}"
        );
    }
    let teapot = raw_request(port, b"GET /teapot HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(teapot.status_line, "HTTP/1.1 418 I'm a Teapot");
    let edge = raw_request(port, b"GET /s599 HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(edge.status_line, "HTTP/1.1 599 Unknown");

    let custom = raw_request(
        port,
        b"GET /custom-handler-error HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert_eq!(custom.status, 500);
    assert_eq!(
        normalize_problem(&custom.body),
        "{\"type\":\"about:blank\",\"title\":\"Internal Server Error\",\"status\":500,\"detail\":\"Handler failed.\",\"code\":\"handler.error\",\"requestId\":\"req_test\"}"
    );
    let config = raw_request(port, b"GET /config-error HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(config.status, 500);
    assert_eq!(
        normalize_problem(&config.body),
        "{\"type\":\"about:blank\",\"title\":\"Internal Server Error\",\"status\":500,\"detail\":\"Invalid config: \\\"x\\\" must be y.\",\"code\":\"config.invalid\",\"requestId\":\"req_test\"}"
    );

    // Non-ASCII body round-trips; content-length counts bytes.
    let body = "héllo 🍑";
    let raw = format!(
        "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let echo = raw_request(port, raw.as_bytes());
    assert_eq!(echo.status, 200);
    assert_eq!(echo.body, body);
    assert_eq!(
        echo.header("content-length"),
        Some(body.len().to_string().as_str())
    );
    server.stop().expect("stop");
}

#[test]
fn locks_app_stopped_after_bind_is_503() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/x", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    app.start().expect("start");
    let app = Arc::new(app);
    let server = HttpServer::bind(Arc::clone(&app), ServerConfig::default()).expect("bind");
    assert_eq!(
        raw_request(server.port(), b"GET /x HTTP/1.1\r\nHost: a\r\n\r\n").status,
        200
    );
    // Interior mutability: the shared app stops from this thread while
    // the server holds its own Arc.
    app.stop().expect("stop app");
    let res = raw_request(server.port(), b"GET /x HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(res.status, 503);
    assert!(res.body.contains("\"code\":\"app.invalid_state\""));
    server.stop().expect("stop server");
}

#[test]
fn locks_concurrent_stop_stopping_observable_and_single_stopped_log() {
    let sink = Arc::new(MemorySink::new());
    struct Shared(Arc<MemorySink>);
    impl kian_core::Sink for Shared {
        fn write(&self, record: &kian_core::LogRecord) {
            self.0.write(record);
        }
    }
    let started = Arc::new(AtomicBool::new(false));
    let mut app = App::with_logger(
        AppConfig::new("demo").with_shutdown_timeout_ms(5000),
        Logger::with_sink(LogLevel::Info, Box::new(Shared(Arc::clone(&sink)))),
    )
    .expect("valid config");
    {
        let started = Arc::clone(&started);
        app.router_mut()
            .get("/slow", move |_| {
                started.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(400));
                Ok(Response::json(200, "{\"slow\":true}"))
            })
            .expect("register");
    }
    let server = Arc::new(serve(app));
    let port = server.port();
    let client =
        std::thread::spawn(move || raw_request(port, b"GET /slow HTTP/1.1\r\nHost: a\r\n\r\n"));
    wait_until(&started);

    let first = {
        let server = Arc::clone(&server);
        std::thread::spawn(move || server.stop().expect("first stop"))
    };
    // "stopping" is observable from another thread while draining.
    let deadline = Instant::now() + Duration::from_secs(5);
    while server.state() != ServerState::Stopping {
        assert!(Instant::now() < deadline, "stopping never observed");
        std::thread::sleep(Duration::from_millis(2));
    }
    // A concurrent stop waits, then returns as a no-op.
    server.stop().expect("concurrent stop");
    first.join().expect("first stop thread");
    assert_eq!(server.state(), ServerState::Stopped);
    assert_eq!(client.join().expect("client").status, 200);
    server.stop().expect("second stop");
    let stopped: Vec<_> = sink
        .records()
        .into_iter()
        .filter(|r| r.message == "http stopped")
        .collect();
    assert_eq!(stopped.len(), 1, "exactly one stopped log");
    assert!(stopped[0]
        .fields
        .contains(&("host".to_string(), "127.0.0.1".to_string())));
    assert!(stopped[0]
        .fields
        .contains(&("port".to_string(), port.to_string())));
}

#[test]
fn locks_slow_handler_does_not_block_second_request_and_idle_gets_408() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/slow", |_| {
            std::thread::sleep(Duration::from_millis(400));
            Ok(Response::json(200, "{\"slow\":true}"))
        })
        .expect("slow");
    app.router_mut()
        .get("/fast", |_| Ok(Response::json(200, "{\"fast\":true}")))
        .expect("fast");
    let server = serve_with(app, ServerConfig::default().with_request_timeout_ms(2000));
    let port = server.port();
    let slow =
        std::thread::spawn(move || raw_request(port, b"GET /slow HTTP/1.1\r\nHost: a\r\n\r\n"));
    std::thread::sleep(Duration::from_millis(50));
    let fast_started = Instant::now();
    let fast = raw_request(port, b"GET /fast HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(fast.status, 200);
    assert!(
        fast_started.elapsed() < Duration::from_millis(300),
        "fast request blocked behind slow handler"
    );
    assert_eq!(slow.join().expect("slow thread").status, 200);
    server.stop().expect("stop");

    // Idle connection (no bytes at all): 408 attempt, then close.
    let mut app = quiet_app();
    app.router_mut()
        .get("/", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let server = serve_with(app, ServerConfig::default().with_request_timeout_ms(150));
    let mut stream = TcpStream::connect(("127.0.0.1", server.port())).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read idle response");
    assert_eq!(parse_response(&raw).status, 408);
    server.stop().expect("stop");
}

#[test]
fn locks_failed_bind_logs_nothing() {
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
    let server = serve(app);
    let other = quiet_app();
    other.start().expect("start other");
    let _ = HttpServer::bind(
        Arc::new(other),
        ServerConfig::default().with_port(server.port()),
    )
    .err()
    .expect("bind fails");
    assert_eq!(
        sink.records()
            .iter()
            .filter(|r| r.message == "http listening")
            .count(),
        1,
        "failed bind must not log listening"
    );
    server.stop().expect("stop");
}

// Locks 9-10: pre-header-block rejection mapping (diagnosable causes
// keep their locked code/message; undiagnosable -> generic malformed)
// and raw non-ASCII bytes in the request-target.
#[test]
fn locks_9_10_pre_header_block_mapping_and_non_ascii_target() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/x", |_| Ok(Response::json(200, "{\"ok\":true}")))
        .expect("register");
    let server = serve(app);
    let malformed =
        "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Malformed HTTP request.\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}";
    let too_large =
        "{\"type\":\"about:blank\",\"title\":\"Request Header Fields Too Large\",\"status\":431,\"detail\":\"Request headers are too large.\",\"code\":\"http.headers_too_large\",\"requestId\":\"req_test\"}";

    // Lock 9: header overflow before CRLFCRLF -> its own locked 431,
    // exact body, without waiting for the blank line or the timeout.
    let mut overflow = b"GET /x HTTP/1.1\r\nHost: a\r\nX-Pad: ".to_vec();
    overflow.extend(std::iter::repeat_n(b'a', 20_000));
    let res = raw_request(server.port(), &overflow);
    assert_eq!(res.status, 431, "overflow before CRLFCRLF");
    assert_eq!(
        normalize_problem(&res.body),
        too_large,
        "overflow before CRLFCRLF"
    );

    // Lock 9: the 101st complete header line before CRLFCRLF -> 431.
    let mut many = b"GET /x HTTP/1.1\r\nHost: a\r\n".to_vec();
    for i in 0..100 {
        many.extend_from_slice(format!("X-H{i}: v\r\n").as_bytes());
    }
    let res = raw_request(server.port(), &many);
    assert_eq!(res.status, 431, "101st header before CRLFCRLF");
    assert_eq!(
        normalize_problem(&res.body),
        too_large,
        "101st header before CRLFCRLF"
    );

    // Lock 9: broken request line before CRLFCRLF -> generic malformed,
    // exact body, answered immediately (socket stays open on our side).
    let res = raw_request(server.port(), b"GARBAGE\r\nHost: a\r\n");
    assert_eq!(res.status, 400, "broken request line before CRLFCRLF");
    assert_eq!(
        normalize_problem(&res.body),
        malformed,
        "broken request line before CRLFCRLF"
    );

    // Lock 10: raw UTF-8 bytes in the target -> exact malformed, both
    // with a complete head and before CRLFCRLF; an unknown method does
    // not outrank it. Percent-encoded target is unaffected (404 here).
    let res = raw_request(
        server.port(),
        "GET /café HTTP/1.1\r\nHost: a\r\n\r\n".as_bytes(),
    );
    assert_eq!(res.status, 400, "raw UTF-8 target");
    assert_eq!(normalize_problem(&res.body), malformed, "raw UTF-8 target");

    let res = raw_request(
        server.port(),
        "GET /café HTTP/1.1\r\nHost: a\r\n".as_bytes(),
    );
    assert_eq!(res.status, 400, "raw UTF-8 target before CRLFCRLF");
    assert_eq!(
        normalize_problem(&res.body),
        malformed,
        "raw UTF-8 target before CRLFCRLF"
    );

    let res = raw_request(server.port(), b"GET /caf\xe9 HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(res.status, 400, "raw 0xe9 target byte");
    assert_eq!(
        normalize_problem(&res.body),
        malformed,
        "raw 0xe9 target byte"
    );

    let res = raw_request(
        server.port(),
        "BREW /café HTTP/1.1\r\nHost: a\r\n\r\n".as_bytes(),
    );
    assert_eq!(res.status, 400, "unknown method + raw UTF-8 target");
    assert_eq!(
        normalize_problem(&res.body),
        malformed,
        "unknown method + raw UTF-8 target"
    );

    let res = raw_request(server.port(), b"GET /caf%C3%A9 HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(res.status, 404, "percent-encoded target unaffected");
    server.stop().expect("stop");
}

#[test]
fn amendment_3_wire_order_precedence_semantic_stall_app_stop_exact_bodies() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/x", |_| Ok(Response::json(200, "{\"ok\":true}")))
        .expect("get");
    app.router_mut()
        .post("/echo", |req| {
            let cookie = req
                .headers
                .iter()
                .find(|(name, _)| name == "cookie")
                .map(|(_, value)| value.as_str())
                .unwrap_or("<none>");
            Ok(Response::json(
                200,
                format!(
                    "{{\"body\":{:?},\"cookie\":{:?}}}",
                    req.body.as_deref().unwrap_or("<none>"),
                    cookie
                ),
            ))
        })
        .expect("post");
    app.router_mut()
        .get("/framing", |_| {
            let mut res = Response::new(200, "hi");
            res.headers
                .push(("Content-Length".to_string(), "999".to_string()));
            res.headers
                .push(("CONNECTION".to_string(), "keep-alive".to_string()));
            res.headers
                .push(("Transfer-Encoding".to_string(), "chunked".to_string()));
            res.headers.push(("x-kept".to_string(), "yes".to_string()));
            Ok(res)
        })
        .expect("framing");
    app.router_mut()
        .get("/not-modified", |_| Ok(Response::new(304, "ignored")))
        .expect("304");
    let server = serve_with(app, ServerConfig::default().with_max_body_bytes(8));
    let port = server.port();
    let malformed =
        "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Malformed HTTP request.\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}";
    let too_large =
        "{\"type\":\"about:blank\",\"title\":\"Request Header Fields Too Large\",\"status\":431,\"detail\":\"Request headers are too large.\",\"code\":\"http.headers_too_large\",\"requestId\":\"req_test\"}";
    let invalid_cl =
        "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Invalid Content-Length.\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}";
    let payload =
        "{\"type\":\"about:blank\",\"title\":\"Payload Too Large\",\"status\":413,\"detail\":\"Request body is too large.\",\"code\":\"http.payload_too_large\",\"requestId\":\"req_test\"}";
    let check = |name: &str, raw: &[u8], status: u16, body: &str| {
        let res = raw_request(port, raw);
        assert_eq!(res.status, status, "{name}");
        assert_eq!(normalize_problem(&res.body), body, "{name}");
    };

    // 1) Count vs malformed: sequential in both complete and partial
    // heads. Malformed within the first 100 -> 400 even with 101 total;
    // the 101st line itself malformed -> 431 before its syntax.
    let valid = |n: usize, from: usize| -> String {
        (0..n).map(|i| format!("X-H{}: v\r\n", from + i)).collect()
    };
    let malformed_early = format!(
        "GET /x HTTP/1.1\r\nHost: a\r\n{}Bad Header: v\r\n{}",
        valid(49, 0),
        valid(50, 49)
    );
    check(
        "malformed in first 100, complete",
        format!("{malformed_early}\r\n").as_bytes(),
        400,
        malformed,
    );
    check(
        "malformed in first 100, partial",
        malformed_early.as_bytes(),
        400,
        malformed,
    );
    let malformed_101 = format!(
        "GET /x HTTP/1.1\r\nHost: a\r\n{}Bad Header: v\r\n",
        valid(99, 0)
    );
    check(
        "101st malformed, complete",
        format!("{malformed_101}\r\n").as_bytes(),
        431,
        too_large,
    );
    check(
        "101st malformed, partial",
        malformed_101.as_bytes(),
        431,
        too_large,
    );

    // 2) Semantic defects judged when their line completes, no blank
    // line, no waiting for the timeout (read timeout would fail).
    check(
        "unknown method stall",
        b"TRACE /x HTTP/1.1\r\n",
        501,
        "{\"type\":\"about:blank\",\"title\":\"Not Implemented\",\"status\":501,\"detail\":\"Method TRACE is not supported.\",\"code\":\"http.method_not_supported\",\"requestId\":\"req_test\"}",
    );
    check(
        "bad CL stall",
        b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: abc\r\n",
        400,
        invalid_cl,
    );
    check(
        "duplicate CL stall",
        b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nContent-Length: 1\r\n",
        400,
        invalid_cl,
    );
    check(
        "CL over limit stall, exact 413 body",
        b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 100\r\n",
        413,
        payload,
    );
    check(
        "chunked TE stall",
        b"POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n",
        400,
        "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Chunked transfer-encoding is not supported.\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}",
    );

    // 3) Method/target outrank bad CL; first defect in wire order wins.
    check(
        "TRACE + bad CL",
        b"TRACE /x HTTP/1.1\r\nHost: a\r\nContent-Length: abc\r\n\r\n",
        501,
        "{\"type\":\"about:blank\",\"title\":\"Not Implemented\",\"status\":501,\"detail\":\"Method TRACE is not supported.\",\"code\":\"http.method_not_supported\",\"requestId\":\"req_test\"}",
    );
    check(
        "OPTIONS * + bad CL",
        b"OPTIONS * HTTP/1.1\r\nHost: a\r\nContent-Length: abc\r\n\r\n",
        400,
        "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Request target must start with \\\"/\\\".\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}",
    );
    check(
        "bad CL before malformed header",
        b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: abc\r\nBad Header: v\r\n\r\n",
        400,
        invalid_cl,
    );
    check(
        "malformed header before bad CL",
        b"POST /echo HTTP/1.1\r\nHost: a\r\nBad Header: v\r\nContent-Length: abc\r\n\r\n",
        400,
        malformed,
    );

    // 4) Bare LF + byte overflow in one chunk -> 431 (overflow first).
    let mut bare_overflow = b"GET /x HTTP/1.1\nHost: a\r\nX-Pad: ".to_vec();
    bare_overflow.extend(std::iter::repeat_n(b'a', 20_000));
    bare_overflow.extend_from_slice(b"\r\n\r\n");
    check(
        "bare LF + overflow same chunk",
        &bare_overflow,
        431,
        too_large,
    );

    // Smaller gaps: CL grammar edges.
    for value in ["+3", "3.0", "-1", "", "3 3", "0x3"] {
        check(
            &format!("CL grammar {value:?}"),
            format!("POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: {value}\r\n\r\n").as_bytes(),
            400,
            invalid_cl,
        );
    }
    check(
        "huge CL digits",
        b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 999999999999999999999999\r\n\r\n",
        413,
        payload,
    );
    let res = raw_request(
        port,
        b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: \t 3 \t\r\n\r\nabc",
    );
    assert_eq!(res.status, 200, "CL OWS-trimmed valid");

    // Duplicate Cookie joined ", ".
    let res = raw_request(
        port,
        b"POST /echo HTTP/1.1\r\nHost: a\r\nCookie: a=1\r\nCookie: b=2\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(res.status, 200);
    assert!(res.body.contains("\"cookie\":\"a=1, b=2\""), "{}", res.body);

    // Handler case-variant framing headers stripped; ours exactly once.
    let res = raw_request(port, b"GET /framing HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(res.status, 200);
    assert_eq!(res.body, "hi");
    let count = |name: &str| res.headers.iter().filter(|(n, _)| n == name).count();
    assert_eq!(count("content-length"), 1);
    assert_eq!(count("connection"), 1);
    assert_eq!(count("transfer-encoding"), 0);
    assert_eq!(res.header("x-kept"), Some("yes"));
    assert_eq!(res.header("content-length"), Some("2"));
    assert_eq!(res.header("connection"), Some("close"));

    // 304: empty body, content-length 0.
    let res = raw_request(port, b"GET /not-modified HTTP/1.1\r\nHost: a\r\n\r\n");
    assert_eq!(res.status, 304);
    assert_eq!(res.body, "");
    assert_eq!(res.header("content-length"), Some("0"));
    server.stop().expect("stop");

    // Exact 408 body (valid partial head, no earlier defect).
    let mut slow_app = quiet_app();
    slow_app
        .router_mut()
        .get("/x", |_| Ok(Response::json(200, "{\"ok\":true}")))
        .expect("get");
    let slow = serve_with(
        slow_app,
        ServerConfig::default().with_request_timeout_ms(60),
    );
    let res = raw_request(slow.port(), b"GET /x HTTP/1.1\r\nHost: a\r\n");
    assert_eq!(res.status, 408);
    assert_eq!(
        normalize_problem(&res.body),
        "{\"type\":\"about:blank\",\"title\":\"Request Timeout\",\"status\":408,\"detail\":\"Request timed out.\",\"code\":\"http.request_timeout\",\"requestId\":\"req_test\"}"
    );
    slow.stop().expect("stop");

    // 5) Concurrent App stop: all succeed, one stopping->stopped.
    let stop_app = Arc::new(quiet_app());
    stop_app.start().expect("start");
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let app = Arc::clone(&stop_app);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                app.stop()
            })
        })
        .collect();
    barrier.wait();
    for thread in threads {
        thread
            .join()
            .expect("stop thread")
            .expect("concurrent app stop succeeds");
    }
    stop_app.stop().expect("stop after stopped");
    assert_eq!(stop_app.state().as_str(), "stopped");
    let transitions: Vec<&str> = stop_app
        .state_history()
        .iter()
        .map(|state| state.as_str())
        .filter(|state| matches!(*state, "stopping" | "stopped"))
        .collect();
    assert_eq!(transitions, ["stopping", "stopped"]);
}

// Kiwi review: a half-open (idle/partial) connection is not in-flight;
// stop must not wait out the shutdown timeout for it (TS parity).
#[test]
fn stop_does_not_wait_for_half_open_connection() {
    let mut app = app_with_shutdown(5000);
    app.router_mut()
        .get("/", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    let server = serve(app);
    let mut stream = TcpStream::connect(("127.0.0.1", server.port())).expect("connect");
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n")
        .expect("partial head");
    std::thread::sleep(Duration::from_millis(100));
    let started = Instant::now();
    server.stop().expect("stop");
    assert!(
        started.elapsed() < Duration::from_millis(2000),
        "stop waited for a half-open connection: {:?}",
        started.elapsed()
    );
    drop(stream);
}

#[test]
fn options_preflight_and_patch_dispatch_on_the_wire() {
    let mut app = quiet_app();
    app.router_mut().use_middleware(
        cors_middleware(CorsOptions {
            origins: vec!["https://app.example.com".to_string()],
            methods: vec![
                "GET".to_string(),
                "PATCH".to_string(),
                "OPTIONS".to_string(),
            ],
            allowed_headers: vec!["x-api-key".to_string()],
            ..CorsOptions::default()
        })
        .expect("cors options"),
    );
    app.router_mut()
        .options("/thing", |_| {
            Ok(Response::json(200, "{\"handler\":\"options\"}"))
        })
        .expect("options route");
    app.router_mut()
        .patch("/thing", |req| {
            Ok(Response::json(
                200,
                format!(
                    "{{\"method\":\"{}\",\"body\":{}}}",
                    req.method.as_str(),
                    match &req.body {
                        Some(body) => body.clone(),
                        None => "null".to_string(),
                    }
                ),
            ))
        })
        .expect("patch route");
    let server = serve(app);

    let preflight = raw_request(
        server.port(),
        b"OPTIONS /thing HTTP/1.1\r\nHost: a\r\nOrigin: https://app.example.com\r\nAccess-Control-Request-Method: PATCH\r\nAccess-Control-Request-Headers: x-api-key\r\n\r\n",
    );
    assert_eq!(preflight.status, 204);
    assert_eq!(preflight.body, "");
    assert_eq!(
        preflight.header("access-control-allow-origin"),
        Some("https://app.example.com")
    );
    assert_eq!(
        preflight.header("access-control-allow-methods"),
        Some("GET, PATCH, OPTIONS")
    );
    assert_eq!(
        preflight.header("access-control-allow-headers"),
        Some("x-api-key")
    );
    assert_eq!(
        preflight.header("vary"),
        Some("Origin, Access-Control-Request-Method, Access-Control-Request-Headers")
    );

    let patched = raw_request(
        server.port(),
        b"PATCH /thing HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert_eq!(patched.status, 200);
    assert_eq!(patched.body, "{\"method\":\"PATCH\",\"body\":{}}");
    server.stop().expect("stop");
}
