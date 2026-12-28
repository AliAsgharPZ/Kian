use kian_core::{
    error_status, generate_request_id, is_valid_request_id, problem_response, resolve_request_id,
    App, AppConfig, ErrorCode, HttpServer, KianError, LogLevel, Logger, MemorySink, Method,
    Request, Response, Router, ServerConfig,
};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

fn is_generated(id: &str) -> bool {
    id.len() == 36
        && id.starts_with("req_")
        && id[4..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[test]
fn problem_1_status_mapping_is_complete_for_every_code() {
    let expected = [
        (ErrorCode::ConfigInvalid, 500),
        (ErrorCode::RouteNotFound, 404),
        (ErrorCode::RouteMethodNotAllowed, 405),
        (ErrorCode::RouteDuplicate, 500),
        (ErrorCode::AppInvalidState, 503),
        (ErrorCode::HandlerError, 500),
        (ErrorCode::ValidationFailed, 422),
        (ErrorCode::SchemaInvalid, 500),
        (ErrorCode::HttpBadRequest, 400),
        (ErrorCode::HttpMethodNotSupported, 501),
        (ErrorCode::HttpPayloadTooLarge, 413),
        (ErrorCode::HttpHeadersTooLarge, 431),
        (ErrorCode::HttpRequestTimeout, 408),
        (ErrorCode::HttpBindFailed, 500),
        (ErrorCode::CapabilityUnsupported, 501),
        (ErrorCode::CapabilityDuplicate, 500),
        (ErrorCode::CapabilityInvalid, 500),
        (ErrorCode::DataInvalid, 500),
        (ErrorCode::DataOpenFailed, 500),
        (ErrorCode::DataQueryFailed, 500),
        (ErrorCode::DataConstraint, 409),
        (ErrorCode::DataClosed, 503),
        (ErrorCode::DataPoolExhausted, 503),
    ];
    for (code, status) in expected {
        assert_eq!(error_status(code), status, "{}", code.as_str());
    }
}

#[test]
fn problem_2_problem_response_exact_shape_details_never() {
    let err = KianError::new(ErrorCode::ValidationFailed, "Bad input.")
        .with_remediation("Fix it.")
        .with_detail("field", "name")
        .with_detail("reason", "secret");
    let res = problem_response(&err, Some("abc-123"));
    assert_eq!(res.status, 422);
    assert_eq!(
        res.headers,
        vec![
            (
                "content-type".to_string(),
                "application/problem+json".to_string()
            ),
            ("x-request-id".to_string(), "abc-123".to_string()),
        ]
    );
    assert_eq!(
        res.body,
        "{\"type\":\"about:blank\",\"title\":\"Unprocessable Entity\",\"status\":422,\
         \"detail\":\"Bad input.\",\"code\":\"validation.failed\",\"requestId\":\"abc-123\"}"
    );
    let handler = problem_response(
        &KianError::new(ErrorCode::HandlerError, "secret internals"),
        Some("abc-123"),
    );
    assert_eq!(handler.status, 500);
    assert_eq!(
        handler.body,
        "{\"type\":\"about:blank\",\"title\":\"Internal Server Error\",\"status\":500,\
         \"detail\":\"Handler failed.\",\"code\":\"handler.error\",\"requestId\":\"abc-123\"}"
    );
    let not_allowed = problem_response(
        &KianError::new(ErrorCode::RouteMethodNotAllowed, "Nope.")
            .with_detail("allowedMethods", "GET,DELETE"),
        Some("abc-123"),
    );
    assert_eq!(
        not_allowed
            .headers
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        vec!["content-type", "allow", "x-request-id"]
    );
    assert_eq!(not_allowed.headers[1].1, "GET, DELETE");
}

#[test]
fn problem_3_request_id_validity_generation_resolution() {
    assert!(is_valid_request_id("a"));
    assert!(is_valid_request_id("A-z_0.9~x"));
    assert!(is_valid_request_id(&"a".repeat(128)));
    assert!(!is_valid_request_id(""));
    assert!(!is_valid_request_id(&"a".repeat(129)));
    assert!(!is_valid_request_id("has space"));
    assert!(!is_valid_request_id("slash/id"));
    assert!(!is_valid_request_id("colon:id"));
    assert!(is_generated(&generate_request_id()));
    assert_ne!(generate_request_id(), generate_request_id());
    assert_eq!(resolve_request_id(Some("keep-me")), "keep-me");
    assert!(is_generated(&resolve_request_id(Some("bad id"))));
    assert!(is_generated(&resolve_request_id(None)));
}

#[test]
fn problem_4_in_memory_dispatch_resolution() {
    let mut router = Router::new();
    router
        .get("/x", |req| {
            Ok(Response::json(
                200,
                format!("{{\"id\":\"{}\"}}", req.request_id),
            ))
        })
        .unwrap();
    let mut explicit = Request::new(Method::Get, "/x").with_request_id("explicit-id");
    explicit
        .headers
        .push(("x-request-id".to_string(), "header-id".to_string()));
    assert_eq!(
        router.dispatch(explicit).unwrap().body,
        "{\"id\":\"explicit-id\"}"
    );
    let mut from_header = Request::new(Method::Get, "/x");
    from_header
        .headers
        .push(("X-Request-Id".to_string(), "header-id".to_string()));
    assert_eq!(
        router.dispatch(from_header).unwrap().body,
        "{\"id\":\"header-id\"}"
    );
    let generated = router
        .dispatch(Request::new(Method::Get, "/x"))
        .unwrap()
        .body;
    let id = generated
        .trim_start_matches("{\"id\":\"")
        .trim_end_matches("\"}");
    assert!(is_generated(id), "{generated}");
}

fn raw_exchange(port: u16, bytes: &[u8]) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(bytes).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    String::from_utf8_lossy(&raw).into_owned()
}

fn problem_app() -> App {
    let mut app = App::with_logger(
        AppConfig::new("problem-wire"),
        Logger::with_sink(LogLevel::Error, Box::new(MemorySink::new())),
    )
    .unwrap();
    app.router_mut()
        .get("/x", |req| {
            Ok(Response {
                status: 200,
                headers: vec![
                    ("content-type".to_string(), "application/json".to_string()),
                    ("X-Request-Id".to_string(), "handler-set".to_string()),
                ],
                body: format!("{{\"id\":\"{}\"}}", req.request_id),
            })
        })
        .unwrap();
    app.router_mut()
        .get("/ctrl", |_| {
            Err(KianError::new(
                ErrorCode::ValidationFailed,
                "a\u{8}b\u{c}c\u{1}d\"e",
            ))
        })
        .unwrap();
    app.start().unwrap();
    app
}

#[test]
fn problem_5_wire_supplied_id_echoed_handler_id_stripped_error_exact() {
    let server = HttpServer::bind(Arc::new(problem_app()), ServerConfig::default()).unwrap();
    let port = server.port();

    let ok = raw_exchange(
        port,
        b"GET /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: trace-1\r\n\r\n",
    );
    assert!(ok.contains("\r\nx-request-id: trace-1\r\n"), "{ok}");
    assert!(!ok.contains("handler-set"), "{ok}");
    assert!(ok.ends_with("{\"id\":\"trace-1\"}"), "{ok}");

    let generated = raw_exchange(port, b"GET /x HTTP/1.1\r\nHost: a\r\n\r\n");
    let generated_id = generated
        .lines()
        .find_map(|line| line.strip_prefix("x-request-id: "))
        .unwrap()
        .to_string();
    assert!(is_generated(&generated_id), "{generated}");
    let generated2 = raw_exchange(port, b"GET /x HTTP/1.1\r\nHost: a\r\n\r\n");
    assert!(
        !generated2.contains(&format!("x-request-id: {generated_id}\r\n")),
        "{generated2}"
    );

    let invalid = raw_exchange(
        port,
        b"GET /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: bad id!\r\n\r\n",
    );
    let invalid_id = invalid
        .lines()
        .find_map(|line| line.strip_prefix("x-request-id: "))
        .unwrap();
    assert!(is_generated(invalid_id), "{invalid}");

    let missing = raw_exchange(
        port,
        b"GET /nope HTTP/1.1\r\nHost: a\r\nX-Request-Id: trace-2\r\n\r\n",
    );
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");
    assert!(
        missing.contains("\r\ncontent-type: application/problem+json\r\n"),
        "{missing}"
    );
    assert!(
        missing.contains("\r\nx-request-id: trace-2\r\n"),
        "{missing}"
    );
    assert!(
        missing.ends_with(
            "{\"type\":\"about:blank\",\"title\":\"Not Found\",\"status\":404,\
             \"detail\":\"No route for GET /nope.\",\"code\":\"route.not_found\",\
             \"requestId\":\"trace-2\"}"
        ),
        "{missing}"
    );

    let ctrl = raw_exchange(
        port,
        b"GET /ctrl HTTP/1.1\r\nHost: a\r\nX-Request-Id: trace-3\r\n\r\n",
    );
    assert!(
        ctrl.ends_with(
            "{\"type\":\"about:blank\",\"title\":\"Unprocessable Entity\",\"status\":422,\
             \"detail\":\"a\\bb\\fc\\u0001d\\\"e\",\"code\":\"validation.failed\",\
             \"requestId\":\"trace-3\"}"
        ),
        "{ctrl}"
    );

    // Duplicate x-request-id: first wins; first invalid -> generated.
    let dup = raw_exchange(
        port,
        b"GET /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: first-id\r\nX-Request-Id: second-id\r\n\r\n",
    );
    assert!(dup.contains("\r\nx-request-id: first-id\r\n"), "{dup}");
    assert!(!dup.contains("second-id"), "{dup}");
    let dup_invalid = raw_exchange(
        port,
        b"GET /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: bad id\r\nX-Request-Id: second-id\r\n\r\n",
    );
    let dup_id = dup_invalid
        .lines()
        .find_map(|line| line.strip_prefix("x-request-id: "))
        .unwrap();
    assert!(is_generated(dup_id), "{dup_invalid}");
    assert!(!dup_invalid.contains("second-id"), "{dup_invalid}");

    // 405 header order: content-type, allow, x-request-id, content-length.
    let not_allowed = raw_exchange(
        port,
        b"POST /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: trace-4\r\nContent-Length: 0\r\n\r\n",
    );
    let head = not_allowed.split("\r\n\r\n").next().unwrap();
    let names: Vec<&str> = head
        .lines()
        .skip(1)
        .map(|line| line.split(':').next().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "content-type",
            "allow",
            "x-request-id",
            "content-length",
            "connection"
        ]
    );

    // Pre-header error after a complete id line: id propagates.
    let malformed = raw_exchange(port, b"GET /x HTTP/1.0\r\nX-Request-Id: trace-5\r\n");
    assert!(malformed.starts_with("HTTP/1.1 400"), "{malformed}");
    assert!(
        malformed.contains("\r\nx-request-id: trace-5\r\n"),
        "{malformed}"
    );
    assert!(
        malformed.contains("\"requestId\":\"trace-5\""),
        "{malformed}"
    );

    // 431 overflow: id line before the cap propagates, after it does not.
    let pad = "a".repeat(17000);
    let id_first = raw_exchange(
        port,
        format!("GET /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: trace-7\r\nX-Pad: {pad}\r\n\r\n")
            .as_bytes(),
    );
    assert!(id_first.starts_with("HTTP/1.1 431"), "{id_first}");
    assert!(
        id_first.contains("\r\nx-request-id: trace-7\r\n"),
        "{id_first}"
    );
    let id_late = raw_exchange(
        port,
        format!("GET /x HTTP/1.1\r\nHost: a\r\nX-Pad: {pad}\r\nX-Request-Id: trace-8\r\n\r\n")
            .as_bytes(),
    );
    assert!(id_late.starts_with("HTTP/1.1 431"), "{id_late}");
    let late_id = id_late
        .lines()
        .find_map(|line| line.strip_prefix("x-request-id: "))
        .unwrap();
    assert!(is_generated(late_id), "{id_late}");
    assert!(!id_late.contains("trace-8"), "{id_late}");

    server.stop().unwrap();
}

#[test]
fn problem_6_idle_timeout_after_complete_id_line_propagates_it() {
    let server = HttpServer::bind(
        Arc::new(problem_app()),
        ServerConfig::default().with_request_timeout_ms(200),
    )
    .unwrap();
    let raw = raw_exchange(
        server.port(),
        b"GET /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: trace-6\r\n",
    );
    assert!(raw.starts_with("HTTP/1.1 408"), "{raw}");
    assert!(raw.contains("\r\nx-request-id: trace-6\r\n"), "{raw}");
    assert!(raw.contains("\"requestId\":\"trace-6\""), "{raw}");
    server.stop().unwrap();
}

#[test]
fn problem_7_request_id_in_body_is_not_a_header_and_allow_cannot_inject() {
    // Kiwi review: scan must stop at the blank line ending headers.
    let server = HttpServer::bind(Arc::new(problem_app()), ServerConfig::default()).unwrap();
    let port = server.port();
    let body = "x-request-id: body-id\r\n";
    let raw = raw_exchange(
        port,
        format!(
            "POST /x HTTP/1.1\r\nHost: a\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
    assert!(!raw.contains("body-id"), "{raw}");
    let id = raw
        .lines()
        .find_map(|line| line.strip_prefix("x-request-id: "))
        .unwrap();
    assert!(is_generated(id), "{raw}");
    // A real header still wins over a body line.
    let raw = raw_exchange(
        port,
        format!(
            "POST /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: head-id\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
    assert!(raw.contains("\r\nx-request-id: head-id\r\n"), "{raw}");
    server.stop().unwrap();

    // Crafted allowedMethods detail cannot inject CRLF headers.
    let err = KianError::new(ErrorCode::RouteMethodNotAllowed, "no")
        .with_detail("allowedMethods", "GET\r\nx-evil: 1, POST, BAD METHOD");
    let res = problem_response(&err, Some("abc-123"));
    let allow = res
        .headers
        .iter()
        .find(|(name, _)| name == "allow")
        .map(|(_, value)| value.as_str());
    assert_eq!(allow, Some("POST"));
}
