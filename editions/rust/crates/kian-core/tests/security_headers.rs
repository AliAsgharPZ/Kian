//! Slice 17 vectors: security-headers middleware. The golden JSON is
//! byte-identical to the TypeScript edition test for the same input.

use kian_core::{
    builtin_registry, error_status, security_headers, security_headers_middleware, ErrorCode,
    Method, Request, Response, Router, SecurityHeadersOptions, BUILTIN_CAPABILITIES,
};

fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn some(value: &str) -> Option<Option<String>> {
    Some(Some(value.to_string()))
}

// Shared golden vector: byte-identical to the TypeScript edition test.
const GOLDEN: &str = r#"{
  "content-security-policy": "frame-ancestors 'none'",
  "cross-origin-opener-policy": "same-origin",
  "cross-origin-resource-policy": "same-origin",
  "referrer-policy": "no-referrer",
  "x-content-type-options": "nosniff",
  "x-frame-options": "DENY"
}"#;

#[test]
fn security_headers_golden_defaults_byte_identical() {
    let resolved = security_headers(&SecurityHeadersOptions::default()).unwrap();
    let rows: Vec<String> = resolved
        .iter()
        .map(|(k, v)| format!("  \"{k}\": \"{v}\""))
        .collect();
    assert_eq!(format!("{{\n{}\n}}", rows.join(",\n")), GOLDEN);
}

#[test]
fn security_headers_middleware_any_method_status() {
    let mut router = Router::new();
    router.use_middleware(
        security_headers_middleware(SecurityHeadersOptions::default()).unwrap(),
    );
    router
        .add(Method::Post, "/x", |_req: &Request| {
            Ok(Response::new(201, "hi"))
        })
        .unwrap();
    router
        .add(Method::Get, "/missing-ish", |_req: &Request| {
            Ok(Response::new(404, "no"))
        })
        .unwrap();
    let post = router.dispatch(Request::new(Method::Post, "/x")).unwrap();
    assert_eq!(post.status, 201);
    assert!(post
        .headers
        .contains(&("x-content-type-options".to_string(), "nosniff".to_string())));
    assert!(post
        .headers
        .contains(&("x-frame-options".to_string(), "DENY".to_string())));
    assert!(!post
        .headers
        .iter()
        .any(|(k, _)| k == "strict-transport-security"));
    let get = router
        .dispatch(Request::new(Method::Get, "/missing-ish"))
        .unwrap();
    assert_eq!(get.status, 404);
    assert!(get
        .headers
        .contains(&("referrer-policy".to_string(), "no-referrer".to_string())));
}

#[test]
fn security_headers_handler_set_never_overwritten() {
    let mut router = Router::new();
    router.use_middleware(
        security_headers_middleware(SecurityHeadersOptions::default()).unwrap(),
    );
    router
        .add(Method::Get, "/x", |_req: &Request| {
            Ok(Response {
                status: 200,
                headers: headers(&[
                    ("X-Frame-Options", "SAMEORIGIN"),
                    ("referrer-policy", "origin"),
                ]),
                body: "hi".to_string(),
            })
        })
        .unwrap();
    let res = router.dispatch(Request::new(Method::Get, "/x")).unwrap();
    assert!(res
        .headers
        .contains(&("X-Frame-Options".to_string(), "SAMEORIGIN".to_string())));
    assert!(!res.headers.iter().any(|(k, _)| k == "x-frame-options"));
    assert!(res
        .headers
        .contains(&("referrer-policy".to_string(), "origin".to_string())));
    assert!(res
        .headers
        .contains(&("x-content-type-options".to_string(), "nosniff".to_string())));
}

#[test]
fn security_headers_configure_omit_opt_in_extra() {
    let options = SecurityHeadersOptions {
        x_frame_options: some("SAMEORIGIN"),
        content_security_policy: some("default-src 'self'; frame-ancestors 'self'"),
        referrer_policy: Some(None),
        strict_transport_security: some("max-age=63072000; includeSubDomains"),
        permissions_policy: some("camera=(), microphone=()"),
        extra_headers: headers(&[("X-Custom-Flag", "on")]),
        ..Default::default()
    };
    let resolved = security_headers(&options).unwrap();
    let get = |name: &str| {
        resolved
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(get("x-frame-options"), Some("SAMEORIGIN"));
    assert_eq!(
        get("content-security-policy"),
        Some("default-src 'self'; frame-ancestors 'self'")
    );
    assert_eq!(get("referrer-policy"), None);
    assert_eq!(
        get("strict-transport-security"),
        Some("max-age=63072000; includeSubDomains")
    );
    assert_eq!(get("permissions-policy"), Some("camera=(), microphone=()"));
    assert_eq!(get("x-custom-flag"), Some("on"));
    let names: Vec<&str> = resolved.iter().map(|(k, _)| k.as_str()).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
}

#[test]
fn security_headers_invalid_and_capability() {
    let cases: Vec<(SecurityHeadersOptions, &str)> = vec![
        (
            SecurityHeadersOptions {
                x_frame_options: some("ALLOWALL"),
                ..Default::default()
            },
            "xFrameOptions",
        ),
        (
            SecurityHeadersOptions {
                x_content_type_options: some("sniff"),
                ..Default::default()
            },
            "xContentTypeOptions",
        ),
        (
            SecurityHeadersOptions {
                referrer_policy: some("sometimes"),
                ..Default::default()
            },
            "referrerPolicy",
        ),
        (
            SecurityHeadersOptions {
                cross_origin_opener_policy: some("cross-origin"),
                ..Default::default()
            },
            "crossOriginOpenerPolicy",
        ),
        (
            SecurityHeadersOptions {
                content_security_policy: some("a\r\nb"),
                ..Default::default()
            },
            "contentSecurityPolicy",
        ),
        (
            SecurityHeadersOptions {
                strict_transport_security: some(""),
                ..Default::default()
            },
            "strictTransportSecurity",
        ),
        (
            SecurityHeadersOptions {
                extra_headers: headers(&[("bad name", "v")]),
                ..Default::default()
            },
            "extraHeaders",
        ),
        (
            SecurityHeadersOptions {
                extra_headers: headers(&[("X-Frame-Options", "DENY")]),
                ..Default::default()
            },
            "extraHeaders",
        ),
        (
            SecurityHeadersOptions {
                extra_headers: headers(&[("x-a", "1"), ("X-A", "2")]),
                ..Default::default()
            },
            "extraHeaders",
        ),
    ];
    for (options, key) in cases {
        let err = security_headers_middleware(options).err().unwrap();
        assert_eq!(err.code, ErrorCode::SecurityHeadersInvalid);
        assert_eq!(err.detail("key"), Some(key));
    }
    assert!(BUILTIN_CAPABILITIES.contains(&"http.security_headers"));
    assert!(builtin_registry().has("http.security_headers"));
    assert_eq!(error_status(ErrorCode::SecurityHeadersInvalid), 400);
    assert_eq!(
        ErrorCode::SecurityHeadersInvalid.as_str(),
        "security_headers.invalid"
    );
}
