use std::sync::{Arc, Mutex};

use kian_core::{
    extract_headers, extract_json_body, extract_json_body_with, extract_params, extract_query,
    header, query, ErrorCode, KianError, Method, Request, Response, Router, Schema, Value,
};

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
    assert!(query(&req("/x")).is_empty());
    let got = query(&req(
        "/x?a=1&b=hello+world&c=%D8%B3%D9%84%D8%A7%D9%85&a=2&bare&&d=",
    ));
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
    let got = query(&req("/x?a=%zz&b=%FF"));
    assert_eq!(got[0].1, "%zz");
    assert_eq!(got[1].1, "�");
}

#[test]
fn header_lookup_case_insensitive_first_wins() {
    let mut r = req("/");
    r.headers = vec![
        ("X-Token".into(), "first".into()),
        ("x-token".into(), "second".into()),
    ];
    assert_eq!(header(&r, "x-TOKEN"), Some("first"));
    assert_eq!(header(&r, "missing"), None);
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
