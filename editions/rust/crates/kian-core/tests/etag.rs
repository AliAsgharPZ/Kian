//! Slice 16 vectors: ETag / conditional requests. The golden JSON is
//! byte-identical to the TypeScript edition test for the same input.

use kian_core::{
    builtin_registry, error_status, etag_for, etag_matches, etag_middleware, ErrorCode,
    EtagOptions, Method, Request, Response, Router, BUILTIN_CAPABILITIES,
};

fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

// Shared golden vector: byte-identical to the TypeScript edition test.
const GOLDEN: &str = r#"{
  "etag": "\"a430d84680aabd0b-5\"",
  "status": 304,
  "headers": {
    "cache-control": "public, max-age=60",
    "etag": "\"a430d84680aabd0b-5\""
  },
  "body": ""
}"#;

fn router() -> Router {
    let mut router = Router::new();
    router.use_middleware(
        etag_middleware(EtagOptions {
            cache_control: Some("public, max-age=60".to_string()),
        })
        .unwrap(),
    );
    router
        .add(Method::Get, "/hello", |_req: &Request| {
            Ok(Response {
                status: 200,
                headers: headers(&[("content-type", "text/plain")]),
                body: "hello".to_string(),
            })
        })
        .unwrap();
    router
}

#[test]
fn etag_golden_value_and_304_byte_identical() {
    let router = router();
    let first = router
        .dispatch(Request::new(Method::Get, "/hello"))
        .unwrap();
    assert_eq!(first.status, 200);
    assert!(first
        .headers
        .contains(&("etag".to_string(), "\"a430d84680aabd0b-5\"".to_string())));
    let mut req = Request::new(Method::Get, "/hello");
    req.headers = headers(&[("if-none-match", "\"a430d84680aabd0b-5\"")]);
    let second = router.dispatch(req).unwrap();
    let mut sorted = second.headers.clone();
    sorted.sort();
    let rows: Vec<String> = sorted
        .iter()
        .map(|(k, v)| format!("    \"{k}\": \"{}\"", v.replace('"', "\\\"")))
        .collect();
    let json = format!(
        "{{\n  \"etag\": \"{}\",\n  \"status\": {},\n  \"headers\": {{\n{}\n  }},\n  \"body\": \"{}\"\n}}",
        etag_for("hello").replace('"', "\\\""),
        second.status,
        rows.join(",\n"),
        second.body
    );
    assert_eq!(json, GOLDEN);
}

#[test]
fn etag_values_deterministic() {
    assert_eq!(etag_for(""), "\"cbf29ce484222325-0\"");
    assert_eq!(etag_for("{\"ok\":true}"), "\"1b4b9c59b3854dc5-11\"");
    assert_eq!(etag_for("سلام"), "\"c8636eb4851a0976-8\"");
    assert_ne!(etag_for("hello"), etag_for("hellp"));
}

#[test]
fn etag_matches_weak_list_star_malformed() {
    let etag = etag_for("hello");
    assert!(etag_matches(Some(&etag), &etag));
    assert!(etag_matches(Some(&format!("W/{etag}")), &etag));
    assert!(etag_matches(Some(&format!("\"other\", {etag}")), &etag));
    assert!(etag_matches(Some("*"), &etag));
    assert!(!etag_matches(Some("\"other\""), &etag));
    assert!(!etag_matches(Some(""), &etag));
    assert!(!etag_matches(None, &etag));
    assert!(!etag_matches(Some("garbage,,"), &etag));
}

#[test]
fn etag_middleware_passthrough_and_respected_headers() {
    let mut router = Router::new();
    router.use_middleware(
        etag_middleware(EtagOptions {
            cache_control: Some("public".to_string()),
        })
        .unwrap(),
    );
    router
        .add(Method::Post, "/x", |_req: &Request| {
            Ok(Response::new(200, "hi"))
        })
        .unwrap();
    router
        .add(Method::Get, "/custom", |_req: &Request| {
            Ok(Response {
                status: 200,
                headers: headers(&[("etag", "\"custom\""), ("cache-control", "private")]),
                body: "hi".to_string(),
            })
        })
        .unwrap();
    let mut req = Request::new(Method::Post, "/x");
    req.headers = headers(&[("if-none-match", "*")]);
    let post = router.dispatch(req).unwrap();
    assert_eq!(post.status, 200);
    assert!(!post.headers.iter().any(|(k, _)| k == "etag"));
    let mut req = Request::new(Method::Get, "/custom");
    req.headers = headers(&[("if-none-match", "W/\"custom\"")]);
    let res = router.dispatch(req).unwrap();
    assert_eq!(res.status, 304);
    assert!(res
        .headers
        .contains(&("etag".to_string(), "\"custom\"".to_string())));
    assert!(res
        .headers
        .contains(&("cache-control".to_string(), "private".to_string())));
}

#[test]
fn etag_invalid_cache_control_and_capability() {
    for value in ["", "  ", "a\r\nb"] {
        let err = etag_middleware(EtagOptions {
            cache_control: Some(value.to_string()),
        })
        .err()
        .unwrap();
        assert_eq!(err.code, ErrorCode::EtagInvalid);
        assert_eq!(err.detail("key"), Some("cacheControl"));
    }
    assert!(BUILTIN_CAPABILITIES.contains(&"http.etag"));
    assert!(builtin_registry().has("http.etag"));
    assert_eq!(error_status(ErrorCode::EtagInvalid), 400);
    assert_eq!(ErrorCode::EtagInvalid.as_str(), "etag.invalid");
}
