use std::sync::{Arc, Mutex};

use kian_core::{
    extract_headers, extract_json_body, extract_json_body_with, extract_params, extract_query,
    header, query, App, AppConfig, ErrorCode, HttpServer, KianError, LogLevel, Logger, MemorySink,
    Method, Request, Response, Router, Schema, ServerConfig, Value,
};
use std::io::{Read, Write};
use std::net::TcpStream;

fn req(path: &str) -> Request {
    Request::new(Method::Get, path)
}

#[test]
fn middleware_onion_order_context_and_mutation() {
    let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let mut router = Router::new();
    let log = Arc::clone(&order);
    router.use_middleware(move |r, next| {
        log.lock().unwrap().push("a-in");
        r.context_set("user", "soren");
        let mut res = next()?;
        log.lock().unwrap().push("a-out");
        res.headers.push(("x-a".into(), "1".into()));
        Ok(res)
    });
    let log = Arc::clone(&order);
    router.use_middleware(move |_r, next| {
        log.lock().unwrap().push("b-in");
        let res = next()?;
        log.lock().unwrap().push("b-out");
        Ok(res)
    });
    router
        .get("/me", |r| {
            Ok(Response::json(
                200,
                format!("{{\"user\":\"{}\"}}", r.context_get("user").unwrap()),
            ))
        })
        .unwrap();
    let res = router.dispatch(req("/me")).unwrap();
    assert_eq!(
        *order.lock().unwrap(),
        vec!["a-in", "b-in", "b-out", "a-out"]
    );
    assert_eq!(res.body, "{\"user\":\"soren\"}");
    assert!(res.headers.iter().any(|(k, v)| k == "x-a" && v == "1"));
}

#[test]
fn middleware_short_circuit_and_no_run_on_404() {
    let mut router = Router::new();
    router.use_middleware(|_r, _next| Ok(Response::json(401, "{\"error\":\"no\"}")));
    router
        .get("/x", |_r| panic!("handler must not run"))
        .unwrap();
    let res = router.dispatch(req("/x")).unwrap();
    assert_eq!(res.status, 401);
    let err = router.dispatch(req("/missing")).unwrap_err();
    assert_eq!(err.code, ErrorCode::RouteNotFound);
}

#[test]
fn next_twice_is_handler_error_and_kian_error_preserved() {
    let mut router = Router::new();
    router.use_middleware(|_r, next| {
        next()?;
        next()
    });
    router.get("/x", |_r| Ok(Response::new(200, ""))).unwrap();
    let err = router.dispatch(req("/x")).unwrap_err();
    assert_eq!(err.code, ErrorCode::HandlerError);
    assert_eq!(err.message, "next() called multiple times.");

    let mut router = Router::new();
    router.use_middleware(|_r, _next| Err(KianError::new(ErrorCode::RouteNotFound, "gone")));
    router.get("/x", |_r| Ok(Response::new(200, ""))).unwrap();
    let err = router.dispatch(req("/x")).unwrap_err();
    assert_eq!(err.code, ErrorCode::RouteNotFound);
}

#[test]
fn query_parsing_decoding_plus_duplicates_bare() {
    assert!(query(&req("/x")).unwrap().is_empty());
    let got = query(&req(
        "/x?a=1&b=hello+world&c=%D8%B3%D9%84%D8%A7%D9%85&a=2&bare&&d=",
    ))
    .unwrap();
    assert_eq!(
        got,
        vec![
            ("a".to_string(), "2".to_string()),
            ("b".to_string(), "hello world".to_string()),
            ("c".to_string(), "سلام".to_string()),
            ("bare".to_string(), "".to_string()),
            ("d".to_string(), "".to_string()),
        ]
    );
    // Invalid percent-encoding / UTF-8 is http.bad_request (msg-354 lock).
    for path in [
        "/x?a=%zz",
        "/x?a=%FF",
        "/x?a=%",
        "/x?a=%2",
        "/x?a=%C3%28",
        "/x?%zz=1",
    ] {
        let err = query(&req(path)).unwrap_err();
        assert_eq!(err.code, ErrorCode::HttpBadRequest, "{path}");
        assert_eq!(err.message, "Invalid query string.", "{path}");
    }
}

#[test]
fn header_lookup_ascii_case_insensitive_duplicates_join() {
    let mut r = req("/");
    r.headers = vec![
        ("X-Token".into(), "first".into()),
        ("x-token".into(), "second".into()),
    ];
    assert_eq!(header(&r, "x-TOKEN").as_deref(), Some("first, second"));
    assert_eq!(header(&r, "missing"), None);
    // ASCII-only folding: Kelvin sign does not fold to k (parity pin).
    r.headers = vec![("\u{212a}".into(), "kelvin".into())];
    assert_eq!(header(&r, "k"), None);
    assert_eq!(header(&r, "\u{212a}").as_deref(), Some("kelvin"));
}

#[test]
fn schema_extractors_no_coercion() {
    let mut r = req("/users/42?tab=posts");
    r.params = vec![("id".into(), "42".into())];
    r.headers = vec![("X-Token".into(), "abc".into())];
    let params = Schema::object(vec![("id", Schema::string())]).unwrap();
    assert_eq!(
        extract_params(&r, &params).unwrap(),
        Value::Object(vec![("id".into(), Value::String("42".into()))])
    );
    let q = Schema::object(vec![(
        "tab",
        Schema::enumeration(&["posts", "likes"]).unwrap(),
    )])
    .unwrap();
    assert!(extract_query(&r, &q).is_ok());
    let h = Schema::object(vec![("x-token", Schema::string())]).unwrap();
    assert!(extract_headers(&r, &h).is_ok());
    let bad = Schema::object(vec![("id", Schema::integer())]).unwrap();
    assert_eq!(
        extract_params(&r, &bad).unwrap_err().code,
        ErrorCode::ValidationFailed
    );
}

#[test]
fn duplicate_param_name_collapses_last_wins() {
    // Kiwi re-review: `/:id/:id` on `/first/second` must extract
    // `second` (TS record assignment), not fail validation on a
    // duplicate key. Mirrored in the TS suite.
    let schema = Schema::object(vec![("id", Schema::string())]).unwrap();
    let mut r = req("/first/second");
    r.params = vec![
        ("id".into(), "first".into()),
        ("id".into(), "second".into()),
    ];
    assert_eq!(
        extract_params(&r, &schema).unwrap(),
        Value::Object(vec![("id".into(), Value::String("second".into()))])
    );
    // Same through real routing.
    let mut router = Router::new();
    let schema = Schema::object(vec![("id", Schema::string())]).unwrap();
    router
        .get("/:id/:id", move |r| {
            let value = extract_params(r, &schema)?;
            let Value::Object(entries) = value else {
                panic!("object expected");
            };
            let Value::String(id) = &entries[0].1 else {
                panic!("string expected");
            };
            Ok(Response::json(200, format!("{{\"id\":\"{id}\"}}")))
        })
        .unwrap();
    let res = router.dispatch(req("/first/second")).unwrap();
    assert_eq!(res.body, "{\"id\":\"second\"}");
}

#[test]
fn json_body_valid_empty_invalid_schema() {
    let mut r = req("/");
    r.body = Some("{\"a\":1}".into());
    assert_eq!(
        extract_json_body(&r).unwrap(),
        Value::Object(vec![("a".into(), Value::Number(1.0))])
    );
    let schema = Schema::object(vec![("name", Schema::string())]).unwrap();
    r.body = Some("{\"name\":\"x\"}".into());
    assert!(extract_json_body_with(&r, &schema).is_ok());
    r.body = Some("{\"name\":1}".into());
    assert_eq!(
        extract_json_body_with(&r, &schema).unwrap_err().code,
        ErrorCode::ValidationFailed
    );
    for body in [None, Some(String::new()), Some("  \n ".into())] {
        r.body = body;
        let err = extract_json_body(&r).unwrap_err();
        assert_eq!(err.code, ErrorCode::HttpBadRequest);
        assert_eq!(err.detail("reason"), Some("empty"));
    }
    for body in [
        "{".to_string(),
        "{\"a\":1} extra".to_string(),
        "{\"a\":\"\\ud800\"}".to_string(),
        "[".repeat(200) + &"]".repeat(200),
        "{\"a\":01}".to_string(),
        "{\"a\":1,}".to_string(),
    ] {
        r.body = Some(body);
        let err = extract_json_body(&r).unwrap_err();
        assert_eq!(err.code, ErrorCode::HttpBadRequest);
        assert_eq!(err.detail("reason"), Some("invalid"));
    }
    // Duplicate keys last-wins; surrogate pair decodes.
    r.body = Some("{\"a\":1,\"a\":2,\"b\":\"\\ud83d\\ude00\"}".into());
    assert_eq!(
        extract_json_body(&r).unwrap(),
        Value::Object(vec![
            ("a".into(), Value::Number(2.0)),
            ("b".into(), Value::String("😀".into())),
        ])
    );
}

#[test]
fn prototype_keys_survive_in_query_headers_context_params() {
    let got = query(&req("/x?__proto__=x&constructor=y&toString=z")).unwrap();
    assert_eq!(
        got,
        vec![
            ("__proto__".to_string(), "x".to_string()),
            ("constructor".to_string(), "y".to_string()),
            ("toString".to_string(), "z".to_string()),
        ]
    );
    let schema = Schema::object(vec![("__proto__", Schema::string())]).unwrap();
    assert_eq!(
        extract_query(&req("/x?__proto__=x"), &schema).unwrap(),
        Value::Object(vec![("__proto__".into(), Value::String("x".into()))])
    );
    let mut r = req("/");
    r.headers = vec![
        ("Constructor".into(), "c".into()),
        ("__proto__".into(), "p".into()),
        ("X-A".into(), "1".into()),
        ("x-a".into(), "2".into()),
    ];
    let schema = Schema::object(vec![
        ("constructor", Schema::string()),
        ("__proto__", Schema::string()),
        ("x-a", Schema::string()),
    ])
    .unwrap();
    assert_eq!(
        extract_headers(&r, &schema).unwrap(),
        Value::Object(vec![
            ("constructor".into(), Value::String("c".into())),
            ("__proto__".into(), Value::String("p".into())),
            ("x-a".into(), Value::String("1, 2".into())),
        ])
    );
    let mut router = Router::new();
    router.use_middleware(|r, next| {
        r.context_set("__proto__", "ctx");
        next()
    });
    router
        .get("/u/:__proto__", |r| {
            Ok(Response::json(
                200,
                format!(
                    "{{\"ctx\":\"{}\",\"param\":\"{}\"}}",
                    r.context_get("__proto__").unwrap(),
                    r.params.iter().find(|(k, _)| k == "__proto__").unwrap().1
                ),
            ))
        })
        .unwrap();
    let res = router.dispatch(req("/u/val")).unwrap();
    assert_eq!(res.body, "{\"ctx\":\"ctx\",\"param\":\"val\"}");
}

#[test]
fn query_raw_non_bmp_preserved_in_key_and_value() {
    assert_eq!(
        query(&req("/x?😀=🎉&q=😀")).unwrap(),
        vec![
            ("😀".to_string(), "🎉".to_string()),
            ("q".to_string(), "😀".to_string()),
        ]
    );
    assert_eq!(
        query(&req("/x?q=%F0%9F%98%80")).unwrap(),
        vec![("q".to_string(), "😀".to_string())]
    );
}

#[test]
fn query_bom_preserved_in_key_and_value_percent_encoded_and_raw() {
    // U+FEFF is data, never stripped (Cue, msg 364).
    assert_eq!(
        query(&req("/x?q=%EF%BB%BFx")).unwrap(),
        vec![("q".to_string(), "\u{FEFF}x".to_string())]
    );
    assert_eq!(
        query(&req("/x?%EF%BB%BFk=v")).unwrap(),
        vec![("\u{FEFF}k".to_string(), "v".to_string())]
    );
    assert_eq!(
        query(&req("/x?q=\u{FEFF}x&\u{FEFF}k=v")).unwrap(),
        vec![
            ("q".to_string(), "\u{FEFF}x".to_string()),
            ("\u{FEFF}k".to_string(), "v".to_string()),
        ]
    );
}

#[test]
fn json_body_deep_nesting_primitives_and_no_content_type() {
    let mut r = req("/");
    // ~12k nested arrays: http.bad_request, never a crash/500.
    for n in [129usize, 5000, 12000] {
        r.body = Some("[".repeat(n) + &"]".repeat(n));
        let err = extract_json_body(&r).unwrap_err();
        assert_eq!(err.code, ErrorCode::HttpBadRequest, "depth {n}");
        assert_eq!(err.detail("reason"), Some("invalid"), "depth {n}");
    }
    r.body = Some("[".repeat(128) + &"]".repeat(128));
    assert!(extract_json_body(&r).is_ok());
    // Primitive JSON accepted; no Content-Type needed (Cue, msg 355).
    for (body, want) in [
        ("42", Value::Number(42.0)),
        ("\"x\"", Value::String("x".into())),
        ("true", Value::Bool(true)),
        ("null", Value::Null),
    ] {
        r.body = Some(body.into());
        assert_eq!(extract_json_body(&r).unwrap(), want, "{body}");
    }
    r.headers = vec![("content-type".into(), "text/plain".into())];
    r.body = Some("{\"a\":1}".into());
    assert!(extract_json_body(&r).is_ok());
}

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

#[test]
fn extractor_errors_on_the_wire_problem_shape_details_never() {
    let mut app = App::with_logger(
        AppConfig::new("extract-wire"),
        Logger::with_sink(LogLevel::Error, Box::new(MemorySink::new())),
    )
    .unwrap();
    let empty = Schema::object(vec![]).unwrap();
    app.router_mut()
        .get("/q", move |r| {
            extract_query(r, &empty)?;
            Ok(Response::json(200, "{}"))
        })
        .unwrap();
    let name = Schema::object(vec![("name", Schema::string())]).unwrap();
    app.router_mut()
        .post("/j", move |r| {
            extract_json_body_with(r, &name)?;
            Ok(Response::json(200, "{}"))
        })
        .unwrap();
    app.start().unwrap();
    let server = HttpServer::bind(Arc::new(app), ServerConfig::default()).unwrap();
    let raw = |bytes: &[u8]| -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        stream.write_all(bytes).unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).unwrap();
        let text = String::from_utf8_lossy(&buf).into_owned();
        let status: u16 = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap();
        let body = text.split_once("\r\n\r\n").unwrap().1.to_string();
        (status, body)
    };
    let (status, body) = raw(b"GET /q?a=%zz HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(status, 400);
    assert_eq!(
        normalize_problem(&body),
        "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Invalid query string.\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}"
    );
    let (status, body) = raw(b"POST /j HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\n\r\n{");
    assert_eq!(status, 400);
    assert_eq!(
        normalize_problem(&body),
        "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Request body must be valid JSON.\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}"
    );
    // BOM body: preserved, rejected as invalid JSON, exactly like TS
    // (Cue, msg 368; FireFox, msg 366).
    let (status, body) =
        raw(b"POST /j HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\n\xEF\xBB\xBF{}");
    assert_eq!(status, 400);
    assert_eq!(
        normalize_problem(&body),
        "{\"type\":\"about:blank\",\"title\":\"Bad Request\",\"status\":400,\"detail\":\"Request body must be valid JSON.\",\"code\":\"http.bad_request\",\"requestId\":\"req_test\"}"
    );
    let payload = "{\"name\":1}";
    let (status, body) = raw(format!(
        "POST /j HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    )
    .as_bytes());
    assert_eq!(status, 422);
    assert!(body.contains("\"code\":\"validation.failed\""), "{body}");
    assert!(!body.contains("details"), "{body}");
    assert!(!body.contains("reason"), "{body}");
    server.stop().unwrap();
}
