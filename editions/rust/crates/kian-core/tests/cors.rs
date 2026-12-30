//! Slice 15 vectors: CORS policy. The golden JSON is byte-identical
//! to the TypeScript edition test for the same input.

use kian_core::{
    builtin_registry, cors_middleware, error_status, CorsOptions, CorsPolicy, ErrorCode,
    Method, Request, Response, Router, BUILTIN_CAPABILITIES,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn policy() -> CorsPolicy {
    CorsPolicy::new(CorsOptions {
        origins: vec![
            "https://app.example.com".to_string(),
            "https://admin.example.com".to_string(),
        ],
        credentials: true,
        methods: Some(vec!["POST".to_string(), "GET".to_string()]),
        allowed_headers: vec!["X-Token".to_string(), "Content-Type".to_string()],
        exposed_headers: vec!["X-Total".to_string()],
        max_age_seconds: Some(3600),
    })
    .unwrap()
}

fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn json_headers(headers: &[(String, String)], indent: &str) -> String {
    let inner = format!("{indent}  ");
    let rows: Vec<String> = headers
        .iter()
        .map(|(k, v)| format!("{inner}\"{k}\": \"{v}\""))
        .collect();
    format!("{{\n{}\n{indent}}}", rows.join(",\n"))
}

// Shared golden vector: byte-identical to the TypeScript edition test.
const GOLDEN: &str = r#"{
  "preflight": {
    "status": 204,
    "headers": {
      "access-control-allow-credentials": "true",
      "access-control-allow-headers": "content-type, x-token",
      "access-control-allow-methods": "GET, POST",
      "access-control-allow-origin": "https://app.example.com",
      "access-control-max-age": "3600",
      "vary": "Origin, Access-Control-Request-Method, Access-Control-Request-Headers"
    },
    "body": ""
  },
  "actual": {
    "access-control-allow-credentials": "true",
    "access-control-allow-origin": "https://app.example.com",
    "access-control-expose-headers": "x-total",
    "vary": "Origin"
  }
}"#;

#[test]
fn cors_golden_preflight_and_actual_byte_identical() {
    let policy = policy();
    let preflight = policy
        .preflight_response(
            "OPTIONS",
            &headers(&[
                ("Origin", "https://app.example.com"),
                ("Access-Control-Request-Method", "POST"),
                (
                    "Access-Control-Request-Headers",
                    "content-type, x-token",
                ),
            ]),
        )
        .unwrap();
    let actual = policy.actual_headers(&headers(&[("origin", "https://app.example.com")]));
    let json = format!(
        "{{\n  \"preflight\": {{\n    \"status\": {},\n    \"headers\": {},\n    \"body\": \"{}\"\n  }},\n  \"actual\": {}\n}}",
        preflight.status,
        json_headers(&preflight.headers, "    "),
        preflight.body,
        json_headers(&actual, "  "),
    );
    assert_eq!(json, GOLDEN);
}

#[test]
fn cors_defaults_sorted_methods_max_age_600() {
    let policy =
        CorsPolicy::new(CorsOptions::new(vec!["https://a.example".to_string()])).unwrap();
    assert_eq!(
        policy.methods(),
        ["DELETE", "GET", "HEAD", "PATCH", "POST", "PUT"]
    );
    assert_eq!(policy.max_age_seconds(), 600);
    assert!(!policy.credentials());
    let res = policy
        .preflight_response(
            "options",
            &headers(&[
                ("origin", "https://a.example"),
                ("access-control-request-method", "patch"),
            ]),
        )
        .unwrap();
    assert_eq!(res.status, 204);
    assert!(res
        .headers
        .contains(&("access-control-max-age".to_string(), "600".to_string())));
    assert!(!res
        .headers
        .iter()
        .any(|(k, _)| k == "access-control-allow-credentials"));
}

#[test]
fn cors_wildcard_and_disallowed_and_no_origin() {
    let wildcard = CorsPolicy::new(CorsOptions {
        origins: vec!["*".to_string()],
        exposed_headers: vec!["X-Total".to_string()],
        ..CorsOptions::default()
    })
    .unwrap();
    assert_eq!(
        wildcard.actual_headers(&headers(&[("origin", "https://x.example")])),
        headers(&[
            ("access-control-allow-origin", "*"),
            ("access-control-expose-headers", "x-total"),
            ("vary", "Origin"),
        ])
    );
    let policy = policy();
    assert!(policy.actual_headers(&[]).is_empty());
    assert!(!policy.is_preflight("OPTIONS", &[]));
    assert_eq!(
        policy.actual_headers(&headers(&[("origin", "https://evil.example")])),
        headers(&[("vary", "Origin")])
    );
    let denied = policy
        .preflight_response(
            "OPTIONS",
            &headers(&[
                ("origin", "https://evil.example"),
                ("access-control-request-method", "GET"),
            ]),
        )
        .unwrap();
    assert_eq!(denied.status, 204);
    assert_eq!(
        denied.headers,
        headers(&[(
            "vary",
            "Origin, Access-Control-Request-Method, Access-Control-Request-Headers"
        )])
    );
    // Method / header not allowed also denies.
    for req in [
        headers(&[
            ("origin", "https://app.example.com"),
            ("access-control-request-method", "DELETE"),
        ]),
        headers(&[
            ("origin", "https://app.example.com"),
            ("access-control-request-method", "GET"),
            ("access-control-request-headers", "x-secret"),
        ]),
    ] {
        let res = policy.preflight_response("OPTIONS", &req).unwrap();
        assert!(!res
            .headers
            .iter()
            .any(|(k, _)| k == "access-control-allow-origin"));
    }
}

#[test]
fn cors_middleware_merges_and_wins() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let mut router = Router::new();
    router.use_middleware(cors_middleware(policy()));
    router
        .add(Method::Get, "/items", move |_req: &Request| {
        seen.fetch_add(1, Ordering::SeqCst);
        Ok(Response {
            status: 200,
            headers: headers(&[
                ("Access-Control-Allow-Origin", "https://wrong.example"),
                ("x-keep", "1"),
            ]),
            body: "items".to_string(),
        })
        })
        .unwrap();
    let mut req = Request::new(Method::Get, "/items");
    req.headers = headers(&[("origin", "https://app.example.com")]);
    let res = router.dispatch(req).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(res.headers.contains(&(
        "access-control-allow-origin".to_string(),
        "https://app.example.com".to_string()
    )));
    assert!(!res
        .headers
        .iter()
        .any(|(k, _)| k == "Access-Control-Allow-Origin"));
    assert!(res
        .headers
        .contains(&("x-keep".to_string(), "1".to_string())));
}

#[test]
fn cors_invalid_config_keys() {
    let base = |mutate: &dyn Fn(&mut CorsOptions)| {
        let mut options = CorsOptions::new(vec!["https://a.example".to_string()]);
        mutate(&mut options);
        CorsPolicy::new(options).unwrap_err()
    };
    let cases: Vec<(CorsOptions, &str)> = vec![
        (CorsOptions::default(), "origins"),
        (
            CorsOptions::new(vec!["https://a.example/path".to_string()]),
            "origins",
        ),
        (
            CorsOptions::new(vec!["ftp://a.example".to_string()]),
            "origins",
        ),
        (
            CorsOptions::new(vec![
                "https://a.example".to_string(),
                "https://A.example".to_string(),
            ]),
            "origins",
        ),
        (
            CorsOptions {
                origins: vec!["*".to_string()],
                credentials: true,
                ..CorsOptions::default()
            },
            "origins",
        ),
    ];
    for (options, key) in cases {
        let err = CorsPolicy::new(options).unwrap_err();
        assert_eq!(err.code, ErrorCode::CorsInvalid);
        assert_eq!(err.detail("key"), Some(key));
    }
    assert_eq!(
        base(&|o| o.methods = Some(Vec::new())).detail("key"),
        Some("methods")
    );
    assert_eq!(
        base(&|o| o.methods = Some(vec!["get".to_string(), "GET".to_string()]))
            .detail("key"),
        Some("methods")
    );
    assert_eq!(
        base(&|o| o.allowed_headers = vec!["x token".to_string()]).detail("key"),
        Some("allowedHeaders")
    );
    assert_eq!(
        base(&|o| o.exposed_headers = vec!["x-a".to_string(), "X-A".to_string()])
            .detail("key"),
        Some("exposedHeaders")
    );
    assert_eq!(
        base(&|o| o.max_age_seconds = Some(86401)).detail("key"),
        Some("maxAgeSeconds")
    );
}

#[test]
fn cors_null_origin_and_capability() {
    let denied =
        CorsPolicy::new(CorsOptions::new(vec!["https://a.example".to_string()])).unwrap();
    assert_eq!(
        denied.actual_headers(&headers(&[("origin", "null")])),
        headers(&[("vary", "Origin")])
    );
    let allowed = CorsPolicy::new(CorsOptions::new(vec!["null".to_string()])).unwrap();
    assert!(allowed
        .actual_headers(&headers(&[("origin", "null")]))
        .contains(&(
            "access-control-allow-origin".to_string(),
            "null".to_string()
        )));
    assert!(BUILTIN_CAPABILITIES.contains(&"cors.middleware"));
    assert!(builtin_registry().has("cors.middleware"));
    assert_eq!(error_status(ErrorCode::CorsInvalid), 400);
    assert_eq!(ErrorCode::CorsInvalid.as_str(), "cors.invalid");
}
