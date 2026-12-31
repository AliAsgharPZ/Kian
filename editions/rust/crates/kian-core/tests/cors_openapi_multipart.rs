//! Slices 14-16 vectors: CORS + security headers, OpenAPI 3.1
//! generation, multipart/form-data parsing. Vectors mirror the TS
//! suite; header sets/order and the OpenAPI JSON string are exact.

use std::cell::Cell;

use kian_core::{
    builtin_registry, cors_middleware, error_status, parse_multipart, safe_filename,
    schema_to_json_schema, security_headers_middleware, CorsOptions, ErrorCode, HstsOptions,
    KianError, Method, Multipart, MultipartOptions, OpenApiBuilder, OpenApiResponse, OpenApiRoute,
    Request, Response, Schema, SecurityHeadersOptions, UploadedFile, Value, BUILTIN_CAPABILITIES,
};

fn assert_invalid(err: &KianError, code: ErrorCode, area: &str, key: &str) {
    assert_eq!(err.code, code, "{err:?}");
    assert_eq!(err.detail("key"), Some(key), "{err:?}");
    assert!(
        err.message
            .starts_with(&format!("Invalid {area}: \"{key}\" must be "))
            && err.message.ends_with('.'),
        "{err:?}"
    );
    let expected = err
        .message
        .split_once(" must be ")
        .map(|(_, rest)| rest.trim_end_matches('.'))
        .expect("message shape");
    assert_eq!(
        err.remediation.as_deref(),
        Some(format!("Set \"{key}\" to {expected}.").as_str())
    );
}

fn request(method: Method, headers: &[(&str, &str)]) -> Request {
    let mut request = Request::new(method, "/x").with_request_id("req_test");
    request.headers = headers
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    request
}

fn headers_of(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

// ---------------------------------------------------------------------
// Slice 14: CORS
// ---------------------------------------------------------------------

#[test]
fn cors_no_origin_passes_through_untouched() {
    let mw = cors_middleware(CorsOptions::new()).unwrap();
    for headers in [&[][..], &[("Origin", "   ")][..]] {
        let calls = Cell::new(0);
        let next = || {
            calls.set(calls.get() + 1);
            Ok(Response {
                status: 200,
                headers: headers_of(&[("x-a", "1")]),
                body: "ok".to_string(),
            })
        };
        let response = mw(&request(Method::Get, headers), &next).unwrap();
        assert_eq!(calls.get(), 1);
        assert_eq!(response.headers, headers_of(&[("x-a", "1")]));
        assert_eq!(response.body, "ok");
    }
}

#[test]
fn cors_preflight_wildcard_exact_headers_next_not_called() {
    let mw = cors_middleware(CorsOptions::new()).unwrap();
    let calls = Cell::new(0);
    let next = || {
        calls.set(calls.get() + 1);
        Ok(Response::new(200, "ok"))
    };
    let response = mw(
        &request(
            Method::Options,
            &[
                ("Origin", "https://anything.example"),
                ("Access-Control-Request-Method", "post"),
            ],
        ),
        &next,
    )
    .unwrap();
    assert_eq!(calls.get(), 0);
    assert_eq!(response.status, 204);
    assert_eq!(response.body, "");
    assert_eq!(
        response.headers,
        headers_of(&[
            ("access-control-allow-origin", "*"),
            (
                "access-control-allow-methods",
                "GET, POST, PUT, PATCH, DELETE, OPTIONS"
            ),
            ("access-control-max-age", "600"),
            (
                "vary",
                "Origin, Access-Control-Request-Method, Access-Control-Request-Headers"
            ),
        ])
    );
}

#[test]
fn cors_preflight_configured_exact_headers() {
    let mw = cors_middleware(CorsOptions {
        origins: vec!["https://app.example.com".to_string()],
        credentials: true,
        methods: vec!["GET".to_string(), "POST".to_string(), "GET".to_string()],
        allowed_headers: vec![
            "X-Token".to_string(),
            "Content-Type".to_string(),
            "x-token".to_string(),
        ],
        exposed_headers: vec!["X-Total".to_string()],
        max_age_sec: 3600,
    })
    .unwrap();
    let next = || Ok(Response::new(200, "ok"));
    let response = mw(
        &request(
            Method::Options,
            &[
                ("origin", " https://app.example.com "),
                ("access-control-request-method", "POST"),
                ("access-control-request-headers", "x-token, Content-Type,,"),
            ],
        ),
        &next,
    )
    .unwrap();
    assert_eq!(response.status, 204);
    assert_eq!(
        response.headers,
        headers_of(&[
            ("access-control-allow-origin", "https://app.example.com"),
            ("access-control-allow-methods", "GET, POST"),
            ("access-control-allow-headers", "x-token, content-type"),
            ("access-control-max-age", "3600"),
            ("access-control-allow-credentials", "true"),
            (
                "vary",
                "Origin, Access-Control-Request-Method, Access-Control-Request-Headers"
            ),
        ])
    );
}

#[test]
fn cors_preflight_rejected_is_forbidden_problem_plus_vary() {
    let mw = cors_middleware(CorsOptions {
        origins: vec!["https://app.example.com".to_string()],
        methods: vec!["GET".to_string()],
        allowed_headers: vec!["x-token".to_string()],
        ..CorsOptions::default()
    })
    .unwrap();
    let cases: [&[(&str, &str)]; 3] = [
        // Disallowed origin.
        &[
            ("Origin", "https://evil.example"),
            ("Access-Control-Request-Method", "GET"),
        ],
        // Method not configured.
        &[
            ("Origin", "https://app.example.com"),
            ("Access-Control-Request-Method", "DELETE"),
        ],
        // Header not configured.
        &[
            ("Origin", "https://app.example.com"),
            ("Access-Control-Request-Method", "GET"),
            ("Access-Control-Request-Headers", "x-other"),
        ],
    ];
    for headers in cases {
        let calls = Cell::new(0);
        let next = || {
            calls.set(calls.get() + 1);
            Ok(Response::new(200, "ok"))
        };
        let response = mw(&request(Method::Options, headers), &next).unwrap();
        assert_eq!(calls.get(), 0);
        assert_eq!(response.status, 403);
        assert_eq!(
            response.body,
            "{\"type\":\"about:blank\",\"title\":\"Forbidden\",\"status\":403,\"detail\":\"CORS preflight rejected.\",\"code\":\"auth.forbidden\",\"requestId\":\"req_test\"}"
        );
        assert_eq!(
            response.headers,
            headers_of(&[
                ("content-type", "application/problem+json"),
                ("x-request-id", "req_test"),
                (
                    "vary",
                    "Origin, Access-Control-Request-Method, Access-Control-Request-Headers"
                ),
            ])
        );
    }
}

#[test]
fn cors_actual_allowed_overwrites_handler_and_merges_vary() {
    let mw = cors_middleware(CorsOptions {
        origins: vec!["https://app.example.com".to_string()],
        credentials: true,
        exposed_headers: vec!["X-Total".to_string(), "x-total".to_string()],
        ..CorsOptions::default()
    })
    .unwrap();
    let next = || {
        Ok(Response {
            status: 200,
            headers: headers_of(&[
                ("Access-Control-Allow-Origin", "https://evil.example"),
                ("Vary", "Accept-Encoding"),
                ("x-a", "1"),
            ]),
            body: "ok".to_string(),
        })
    };
    let response = mw(
        &request(Method::Get, &[("Origin", "https://app.example.com")]),
        &next,
    )
    .unwrap();
    assert_eq!(
        response.headers,
        headers_of(&[
            ("Vary", "Accept-Encoding, Origin"),
            ("x-a", "1"),
            ("access-control-allow-origin", "https://app.example.com"),
            ("access-control-expose-headers", "x-total"),
            ("access-control-allow-credentials", "true"),
        ])
    );
}

#[test]
fn cors_actual_disallowed_only_vary_merge() {
    let mw = cors_middleware(CorsOptions {
        origins: vec!["https://app.example.com".to_string()],
        ..CorsOptions::default()
    })
    .unwrap();
    // No vary yet: created.
    let next = || Ok(Response::new(200, "ok"));
    let response = mw(
        &request(Method::Get, &[("Origin", "https://evil.example")]),
        &next,
    )
    .unwrap();
    assert_eq!(response.headers, headers_of(&[("vary", "Origin")]));
    // Vary already listing Origin (any case): untouched.
    let next = || {
        Ok(Response {
            status: 200,
            headers: headers_of(&[("vary", "accept-encoding, ORIGIN")]),
            body: String::new(),
        })
    };
    let response = mw(
        &request(Method::Get, &[("Origin", "https://evil.example")]),
        &next,
    )
    .unwrap();
    assert_eq!(
        response.headers,
        headers_of(&[("vary", "accept-encoding, ORIGIN")])
    );
    // Handler vary: * stays.
    let next = || {
        Ok(Response {
            status: 200,
            headers: headers_of(&[("Vary", "*")]),
            body: String::new(),
        })
    };
    let response = mw(
        &request(Method::Get, &[("Origin", "https://app.example.com")]),
        &next,
    )
    .unwrap();
    assert_eq!(
        response.headers,
        headers_of(&[
            ("Vary", "*"),
            ("access-control-allow-origin", "https://app.example.com"),
        ])
    );
}

#[test]
fn cors_options_without_request_method_is_actual_and_errors_propagate() {
    let mw = cors_middleware(CorsOptions::new()).unwrap();
    let calls = Cell::new(0);
    let next = || {
        calls.set(calls.get() + 1);
        Ok(Response::new(200, "ok"))
    };
    let response = mw(
        &request(Method::Options, &[("Origin", "https://a.example")]),
        &next,
    )
    .unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(
        response.headers,
        headers_of(&[("access-control-allow-origin", "*"), ("vary", "Origin")])
    );
    let next = || Err(KianError::new(ErrorCode::HandlerError, "boom"));
    let err = mw(
        &request(Method::Get, &[("Origin", "https://a.example")]),
        &next,
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::HandlerError);
    assert_eq!(err.message, "boom");
}

#[test]
fn cors_invalid_options_per_key() {
    let cases: Vec<(CorsOptions, &str)> = vec![
        (
            CorsOptions {
                origins: vec![],
                ..CorsOptions::default()
            },
            "origins",
        ),
        (
            CorsOptions {
                origins: (0..101).map(|i| format!("https://h{i}.example")).collect(),
                ..CorsOptions::default()
            },
            "origins",
        ),
        (
            CorsOptions {
                origins: vec!["HTTPS://app.example.com".to_string()],
                ..CorsOptions::default()
            },
            "origins",
        ),
        (
            CorsOptions {
                origins: vec!["https://app.example.com/".to_string()],
                ..CorsOptions::default()
            },
            "origins",
        ),
        (
            CorsOptions {
                origins: vec!["https://user@app.example.com".to_string()],
                ..CorsOptions::default()
            },
            "origins",
        ),
        (
            CorsOptions {
                origins: vec!["https://app.example.com:0".to_string()],
                ..CorsOptions::default()
            },
            "origins",
        ),
        (
            CorsOptions {
                origins: vec!["https://app.example.com:65536".to_string()],
                ..CorsOptions::default()
            },
            "origins",
        ),
        (
            CorsOptions {
                origins: vec!["app.example.com".to_string()],
                ..CorsOptions::default()
            },
            "origins",
        ),
        (
            CorsOptions {
                credentials: true,
                ..CorsOptions::default()
            },
            "credentials",
        ),
        (
            CorsOptions {
                methods: vec![],
                ..CorsOptions::default()
            },
            "methods",
        ),
        (
            CorsOptions {
                methods: vec!["get".to_string()],
                ..CorsOptions::default()
            },
            "methods",
        ),
        (
            CorsOptions {
                methods: vec!["G".repeat(33)],
                ..CorsOptions::default()
            },
            "methods",
        ),
        (
            CorsOptions {
                allowed_headers: vec!["bad header".to_string()],
                ..CorsOptions::default()
            },
            "allowedHeaders",
        ),
        (
            CorsOptions {
                allowed_headers: (0..101).map(|i| format!("x-h{i}")).collect(),
                ..CorsOptions::default()
            },
            "allowedHeaders",
        ),
        (
            CorsOptions {
                exposed_headers: vec!["".to_string()],
                ..CorsOptions::default()
            },
            "exposedHeaders",
        ),
        (
            CorsOptions {
                max_age_sec: -1,
                ..CorsOptions::default()
            },
            "maxAgeSec",
        ),
        (
            CorsOptions {
                max_age_sec: 86401,
                ..CorsOptions::default()
            },
            "maxAgeSec",
        ),
    ];
    for (options, key) in cases {
        let err = cors_middleware(options).err().expect("invalid options");
        assert_invalid(&err, ErrorCode::CorsInvalid, "CORS", key);
    }
    // Valid edge origins: bracketed IPv6 with port, custom scheme.
    assert!(cors_middleware(CorsOptions {
        origins: vec![
            "http://[::1]:8080".to_string(),
            "a+b-c.d://host".to_string(),
            "https://app.example.com:65535".to_string(),
        ],
        max_age_sec: 0,
        ..CorsOptions::default()
    })
    .is_ok());
}

// ---------------------------------------------------------------------
// Slice 14: security headers
// ---------------------------------------------------------------------

#[test]
fn security_headers_defaults_exact_and_overwrite() {
    let mw = security_headers_middleware(SecurityHeadersOptions::new()).unwrap();
    let next = || {
        Ok(Response {
            status: 200,
            headers: headers_of(&[("Content-Security-Policy", "default-src *"), ("x-a", "1")]),
            body: "ok".to_string(),
        })
    };
    let response = mw(&request(Method::Get, &[]), &next).unwrap();
    assert_eq!(
        response.headers,
        headers_of(&[
            ("x-a", "1"),
            ("content-security-policy", "default-src 'self'"),
            ("x-frame-options", "DENY"),
            ("referrer-policy", "no-referrer"),
            (
                "permissions-policy",
                "camera=(), microphone=(), geolocation=()"
            ),
            ("cross-origin-opener-policy", "same-origin"),
            ("x-content-type-options", "nosniff"),
        ])
    );
}

#[test]
fn security_headers_hsts_and_disabled_options_untouched() {
    let mw = security_headers_middleware(SecurityHeadersOptions {
        content_security_policy: None,
        frame_options: Some("SAMEORIGIN".to_string()),
        referrer_policy: None,
        permissions_policy: Some("  camera=()  ".to_string()),
        cross_origin_opener_policy: None,
        content_type_options: false,
        hsts: Some(HstsOptions {
            max_age_sec: 31536000,
            include_sub_domains: true,
            preload: true,
        }),
    })
    .unwrap();
    let next = || {
        Ok(Response {
            status: 200,
            headers: headers_of(&[
                ("content-security-policy", "handler-csp"),
                ("referrer-policy", "handler-referrer"),
            ]),
            body: String::new(),
        })
    };
    let response = mw(&request(Method::Get, &[]), &next).unwrap();
    assert_eq!(
        response.headers,
        headers_of(&[
            ("content-security-policy", "handler-csp"),
            ("referrer-policy", "handler-referrer"),
            ("x-frame-options", "SAMEORIGIN"),
            ("permissions-policy", "camera=()"),
            (
                "strict-transport-security",
                "max-age=31536000; includeSubDomains; preload"
            ),
        ])
    );
    // HSTS without the flags.
    let mw = security_headers_middleware(SecurityHeadersOptions {
        hsts: Some(HstsOptions::new(0)),
        ..SecurityHeadersOptions::default()
    })
    .unwrap();
    let next = || Ok(Response::new(200, "ok"));
    let response = mw(&request(Method::Get, &[]), &next).unwrap();
    assert_eq!(
        response.headers.last(),
        Some(&(
            "strict-transport-security".to_string(),
            "max-age=0".to_string()
        ))
    );
}

#[test]
fn security_headers_invalid_options_and_next_error_propagates() {
    let cases: Vec<(SecurityHeadersOptions, &str)> = vec![
        (
            SecurityHeadersOptions {
                content_security_policy: Some("   ".to_string()),
                ..SecurityHeadersOptions::default()
            },
            "contentSecurityPolicy",
        ),
        (
            SecurityHeadersOptions {
                content_security_policy: Some("a".repeat(2049)),
                ..SecurityHeadersOptions::default()
            },
            "contentSecurityPolicy",
        ),
        (
            SecurityHeadersOptions {
                content_security_policy: Some("default-src 'self'\u{1}".to_string()),
                ..SecurityHeadersOptions::default()
            },
            "contentSecurityPolicy",
        ),
        (
            SecurityHeadersOptions {
                frame_options: Some("ALLOWALL".to_string()),
                ..SecurityHeadersOptions::default()
            },
            "frameOptions",
        ),
        (
            SecurityHeadersOptions {
                referrer_policy: Some("sometimes".to_string()),
                ..SecurityHeadersOptions::default()
            },
            "referrerPolicy",
        ),
        (
            SecurityHeadersOptions {
                permissions_policy: Some(String::new()),
                ..SecurityHeadersOptions::default()
            },
            "permissionsPolicy",
        ),
        (
            SecurityHeadersOptions {
                cross_origin_opener_policy: Some("same-site".to_string()),
                ..SecurityHeadersOptions::default()
            },
            "crossOriginOpenerPolicy",
        ),
        (
            SecurityHeadersOptions {
                hsts: Some(HstsOptions::new(-1)),
                ..SecurityHeadersOptions::default()
            },
            "hsts",
        ),
        (
            SecurityHeadersOptions {
                hsts: Some(HstsOptions::new(63_072_001)),
                ..SecurityHeadersOptions::default()
            },
            "hsts",
        ),
        (
            SecurityHeadersOptions {
                hsts: Some(HstsOptions {
                    max_age_sec: 31536000,
                    include_sub_domains: false,
                    preload: true,
                }),
                ..SecurityHeadersOptions::default()
            },
            "hsts",
        ),
        (
            SecurityHeadersOptions {
                hsts: Some(HstsOptions {
                    max_age_sec: 1000,
                    include_sub_domains: true,
                    preload: true,
                }),
                ..SecurityHeadersOptions::default()
            },
            "hsts",
        ),
    ];
    for (options, key) in cases {
        let err = security_headers_middleware(options)
            .err()
            .expect("invalid options");
        assert_invalid(&err, ErrorCode::SecurityInvalid, "security headers", key);
    }
    let mw = security_headers_middleware(SecurityHeadersOptions::new()).unwrap();
    let next = || Err(KianError::new(ErrorCode::HandlerError, "boom"));
    let err = mw(&request(Method::Get, &[]), &next).unwrap_err();
    assert_eq!(err.code, ErrorCode::HandlerError);
    assert_eq!(err.message, "boom");
}

// ---------------------------------------------------------------------
// Slice 15: OpenAPI
// ---------------------------------------------------------------------

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn s(value: &str) -> Value {
    Value::String(value.to_string())
}

#[test]
fn schema_to_json_schema_per_kind() {
    assert_eq!(
        schema_to_json_schema(
            &Schema::string()
                .min_length(1)
                .unwrap()
                .max_length(9)
                .unwrap()
        ),
        obj(vec![
            ("type", s("string")),
            ("minLength", Value::Number(1.0)),
            ("maxLength", Value::Number(9.0)),
        ])
    );
    assert_eq!(
        schema_to_json_schema(&Schema::number().min(0.5).unwrap().max(2.5).unwrap()),
        obj(vec![
            ("type", s("number")),
            ("minimum", Value::Number(0.5)),
            ("maximum", Value::Number(2.5)),
        ])
    );
    assert_eq!(
        schema_to_json_schema(&Schema::integer()),
        obj(vec![("type", s("integer"))])
    );
    assert_eq!(
        schema_to_json_schema(&Schema::boolean()),
        obj(vec![("type", s("boolean"))])
    );
    assert_eq!(
        schema_to_json_schema(&Schema::enumeration(&["b", "a"]).unwrap()),
        obj(vec![
            ("type", s("string")),
            ("enum", Value::Array(vec![s("b"), s("a")])),
        ])
    );
    assert_eq!(
        schema_to_json_schema(
            &Schema::array(Schema::boolean())
                .min_items(1)
                .unwrap()
                .max_items(3)
                .unwrap()
        ),
        obj(vec![
            ("type", s("array")),
            ("items", obj(vec![("type", s("boolean"))])),
            ("minItems", Value::Number(1.0)),
            ("maxItems", Value::Number(3.0)),
        ])
    );
    // Object: declaration order, required excludes optional/default,
    // additionalProperties false.
    let schema = Schema::object(vec![
        ("id", Schema::integer()),
        ("nick", Schema::string().optional()),
        (
            "role",
            Schema::enumeration(&["admin", "user"])
                .unwrap()
                .default(s("user"))
                .unwrap(),
        ),
    ])
    .unwrap();
    assert_eq!(
        schema_to_json_schema(&schema),
        obj(vec![
            ("type", s("object")),
            (
                "properties",
                obj(vec![
                    ("id", obj(vec![("type", s("integer"))])),
                    ("nick", obj(vec![("type", s("string"))])),
                    (
                        "role",
                        obj(vec![
                            ("type", s("string")),
                            ("enum", Value::Array(vec![s("admin"), s("user")])),
                            ("default", s("user")),
                        ]),
                    ),
                ]),
            ),
            ("required", Value::Array(vec![s("id")])),
            ("additionalProperties", Value::Bool(false)),
        ])
    );
    // Optional unwraps; nullable wraps in anyOf; default goes last,
    // after anyOf for a nullable inner.
    assert_eq!(
        schema_to_json_schema(&Schema::string().optional()),
        obj(vec![("type", s("string"))])
    );
    assert_eq!(
        schema_to_json_schema(&Schema::string().nullable()),
        obj(vec![(
            "anyOf",
            Value::Array(vec![
                obj(vec![("type", s("string"))]),
                obj(vec![("type", s("null"))]),
            ]),
        )])
    );
    assert_eq!(
        schema_to_json_schema(&Schema::string().nullable().default(Value::Null).unwrap()),
        obj(vec![
            (
                "anyOf",
                Value::Array(vec![
                    obj(vec![("type", s("string"))]),
                    obj(vec![("type", s("null"))]),
                ]),
            ),
            ("default", Value::Null),
        ])
    );
    // Empty object: no required key.
    assert_eq!(
        schema_to_json_schema(&Schema::object(vec![]).unwrap()),
        obj(vec![
            ("type", s("object")),
            ("properties", obj(vec![])),
            ("additionalProperties", Value::Bool(false)),
        ])
    );
}

#[test]
fn openapi_exact_json_two_routes() {
    // The exact document and JSON string asserted in the TypeScript
    // suite (openapi.test.ts VECTOR_OPTIONS / VECTOR_JSON): paths
    // sorted (/pets before /pets/{petId}), operation/parameter/
    // response key order normative, nullable/default/enum covered.
    let builder = OpenApiBuilder::new("Pet API", "1.0.0")
        .description("Pets.")
        .route(OpenApiRoute {
            summary: Some("Get pet".to_string()),
            operation_id: Some("getPet".to_string()),
            tags: vec!["pets".to_string()],
            params: Some(
                Schema::object(vec![("petId", Schema::integer().min(1.0).unwrap())]).unwrap(),
            ),
            query: Some(Schema::object(vec![("verbose", Schema::boolean().optional())]).unwrap()),
            responses: vec![
                OpenApiResponse::new(200, "A pet").with_schema(
                    Schema::object(vec![
                        ("name", Schema::string().min_length(1).unwrap()),
                        ("tag", Schema::enumeration(&["a", "b"]).unwrap().nullable()),
                        (
                            "score",
                            Schema::number()
                                .min(0.0)
                                .unwrap()
                                .max(9.5)
                                .unwrap()
                                .default(Value::Number(1.5))
                                .unwrap(),
                        ),
                    ])
                    .unwrap(),
                ),
                OpenApiResponse::new(404, "Not found"),
            ],
            ..OpenApiRoute::new("GET", "/pets/:petId")
        })
        .route(OpenApiRoute {
            operation_id: Some("createPet".to_string()),
            body: Some(Schema::object(vec![("name", Schema::string())]).unwrap()),
            responses: vec![OpenApiResponse::new(201, "Created")],
            ..OpenApiRoute::new("post", "/pets")
        });
    assert_eq!(
        builder.to_json().unwrap(),
        "{\"openapi\":\"3.1.0\",\"info\":{\"title\":\"Pet API\",\"version\":\"1.0.0\",\"description\":\"Pets.\"},\"paths\":{\"/pets\":{\"post\":{\"operationId\":\"createPet\",\"requestBody\":{\"required\":true,\"content\":{\"application/json\":{\"schema\":{\"type\":\"object\",\"properties\":{\"name\":{\"type\":\"string\"}},\"required\":[\"name\"],\"additionalProperties\":false}}}},\"responses\":{\"201\":{\"description\":\"Created\"}}}},\"/pets/{petId}\":{\"get\":{\"operationId\":\"getPet\",\"summary\":\"Get pet\",\"tags\":[\"pets\"],\"parameters\":[{\"name\":\"petId\",\"in\":\"path\",\"required\":true,\"schema\":{\"type\":\"integer\",\"minimum\":1}},{\"name\":\"verbose\",\"in\":\"query\",\"required\":false,\"schema\":{\"type\":\"boolean\"}}],\"responses\":{\"200\":{\"description\":\"A pet\",\"content\":{\"application/json\":{\"schema\":{\"type\":\"object\",\"properties\":{\"name\":{\"type\":\"string\",\"minLength\":1},\"tag\":{\"anyOf\":[{\"type\":\"string\",\"enum\":[\"a\",\"b\"]},{\"type\":\"null\"}]},\"score\":{\"type\":\"number\",\"minimum\":0,\"maximum\":9.5,\"default\":1.5}},\"required\":[\"name\",\"tag\"],\"additionalProperties\":false}}}},\"404\":{\"description\":\"Not found\"}}}}}}"
    );
}

#[test]
fn openapi_paths_sorted_methods_fixed_order_and_empty_document() {
    let route = |method: &str, path: &str| OpenApiRoute {
        responses: vec![OpenApiResponse::new(200, "OK")],
        ..OpenApiRoute::new(method, path)
    };
    let document = OpenApiBuilder::new("T", "1")
        .route(route("post", "/b"))
        .route(route("delete", "/a"))
        .route(route("get", "/a"))
        .route(route("put", "/a"))
        .route(route("get", "/"))
        .document()
        .unwrap();
    let paths = match document.get("paths") {
        Some(Value::Object(paths)) => paths.clone(),
        other => panic!("paths: {other:?}"),
    };
    let path_names: Vec<&str> = paths.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(path_names, ["/", "/a", "/b"]);
    let a_methods: Vec<&str> = match &paths[1].1 {
        Value::Object(operations) => operations.iter().map(|(name, _)| name.as_str()).collect(),
        other => panic!("operations: {other:?}"),
    };
    assert_eq!(a_methods, ["get", "put", "delete"]);
    // Empty routes, empty description omitted, optional body.
    assert_eq!(
        OpenApiBuilder::new(" T ", " 1 ")
            .description("")
            .to_json()
            .unwrap(),
        "{\"openapi\":\"3.1.0\",\"info\":{\"title\":\"T\",\"version\":\"1\"},\"paths\":{}}"
    );
    let json = OpenApiBuilder::new("T", "1")
        .route(OpenApiRoute {
            body: Some(
                Schema::number()
                    .default(Value::Number(0.0000001))
                    .unwrap()
                    .optional(),
            ),
            responses: vec![OpenApiResponse::new(200, "OK")],
            ..OpenApiRoute::new("post", "/x/:id")
        })
        .to_json()
        .unwrap();
    assert_eq!(
        json,
        "{\"openapi\":\"3.1.0\",\"info\":{\"title\":\"T\",\"version\":\"1\"},\"paths\":{\"/x/{id}\":{\"post\":{\"parameters\":[{\"name\":\"id\",\"in\":\"path\",\"required\":true,\"schema\":{\"type\":\"string\"}}],\"requestBody\":{\"required\":false,\"content\":{\"application/json\":{\"schema\":{\"type\":\"number\",\"default\":1e-7}}}},\"responses\":{\"200\":{\"description\":\"OK\"}}}}}}"
    );
}

#[test]
fn openapi_invalid_per_key_and_first_defect_order() {
    let ok_route = || OpenApiRoute {
        responses: vec![OpenApiResponse::new(200, "OK")],
        ..OpenApiRoute::new("get", "/x")
    };
    let cases: Vec<(OpenApiBuilder, &str)> = vec![
        (OpenApiBuilder::new("  ", "1"), "title"),
        (OpenApiBuilder::new("a".repeat(201), "1"), "title"),
        (OpenApiBuilder::new("T", "1\u{2}"), "version"),
        (
            OpenApiBuilder::new("T", "1").description("d".repeat(2001)),
            "description",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                ..OpenApiRoute::new("fetch", "/x")
            }),
            "method",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(200, "OK")],
                ..OpenApiRoute::new("get", "x")
            }),
            "path",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(200, "OK")],
                ..OpenApiRoute::new("get", "/x/")
            }),
            "path",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(200, "OK")],
                ..OpenApiRoute::new("get", "/x//y")
            }),
            "path",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(200, "OK")],
                ..OpenApiRoute::new("get", "/x?a=1")
            }),
            "path",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(200, "OK")],
                ..OpenApiRoute::new("get", "/x/{id}")
            }),
            "path",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(200, "OK")],
                ..OpenApiRoute::new("get", "/x/a:b")
            }),
            "path",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(200, "OK")],
                ..OpenApiRoute::new("get", "/x/:1id")
            }),
            "path",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(200, "OK")],
                ..OpenApiRoute::new("get", "/x/:id/:id")
            }),
            "path",
        ),
        (
            // Duplicate route: param names erased from the shape.
            OpenApiBuilder::new("T", "1")
                .route(OpenApiRoute {
                    responses: vec![OpenApiResponse::new(200, "OK")],
                    ..OpenApiRoute::new("get", "/users/:id")
                })
                .route(OpenApiRoute {
                    responses: vec![OpenApiResponse::new(200, "OK")],
                    ..OpenApiRoute::new("GET", "/users/:name")
                }),
            "routes",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                summary: Some(" ".to_string()),
                ..ok_route()
            }),
            "summary",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                operation_id: Some("1bad".to_string()),
                ..ok_route()
            }),
            "operationId",
        ),
        (
            OpenApiBuilder::new("T", "1")
                .route(OpenApiRoute {
                    operation_id: Some("same".to_string()),
                    ..ok_route()
                })
                .route(OpenApiRoute {
                    operation_id: Some("same".to_string()),
                    responses: vec![OpenApiResponse::new(200, "OK")],
                    ..OpenApiRoute::new("post", "/y")
                }),
            "operationId",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                tags: vec![" ".to_string()],
                ..ok_route()
            }),
            "tags",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                params: Some(Schema::string()),
                responses: vec![OpenApiResponse::new(200, "OK")],
                ..OpenApiRoute::new("get", "/x/:id")
            }),
            "params",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                params: Some(Schema::object(vec![("other", Schema::string())]).unwrap()),
                responses: vec![OpenApiResponse::new(200, "OK")],
                ..OpenApiRoute::new("get", "/x/:id")
            }),
            "params",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                query: Some(Schema::object(vec![]).unwrap().optional()),
                ..ok_route()
            }),
            "query",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                headers: Some(Schema::array(Schema::string())),
                ..ok_route()
            }),
            "headers",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute::new("get", "/x")),
            "responses",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(99, "Nope")],
                ..OpenApiRoute::new("get", "/x")
            }),
            "responses",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(600, "Nope")],
                ..OpenApiRoute::new("get", "/x")
            }),
            "responses",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![
                    OpenApiResponse::new(200, "OK"),
                    OpenApiResponse::new(200, "Again"),
                ],
                ..OpenApiRoute::new("get", "/x")
            }),
            "responses",
        ),
        (
            OpenApiBuilder::new("T", "1").route(OpenApiRoute {
                responses: vec![OpenApiResponse::new(200, " ")],
                ..OpenApiRoute::new("get", "/x")
            }),
            "responses",
        ),
    ];
    for (builder, key) in cases {
        let err = builder.document().unwrap_err();
        assert_invalid(&err, ErrorCode::OpenApiInvalid, "OpenAPI", key);
    }
    // Info validated before routes; routes in registration order.
    let err = OpenApiBuilder::new("", "1")
        .route(OpenApiRoute::new("fetch", "x"))
        .document()
        .unwrap_err();
    assert_eq!(err.detail("key"), Some("title"));
    let err = OpenApiBuilder::new("T", "1")
        .route(OpenApiRoute {
            summary: Some(String::new()),
            ..ok_route()
        })
        .route(OpenApiRoute::new("fetch", "x"))
        .document()
        .unwrap_err();
    assert_eq!(err.detail("key"), Some("summary"));
}

// ---------------------------------------------------------------------
// Slice 16: multipart
// ---------------------------------------------------------------------

fn assert_upload_invalid(err: &KianError, key: &str) {
    assert_invalid(err, ErrorCode::UploadInvalid, "upload", key);
}

fn assert_too_large(err: &KianError, key: &str) {
    assert_eq!(err.code, ErrorCode::UploadTooLarge, "{err:?}");
    assert_eq!(err.detail("key"), Some(key), "{err:?}");
}

#[test]
fn multipart_fields_and_files_exact() {
    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(
        b"--AaB03x\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nHello\r\n",
    );
    body.extend_from_slice(
        "--AaB03x\r\nContent-Disposition: form-data; name=\"note\"\r\nContent-Type: Text/Plain; charset=utf-8\r\n\r\nسلام\r\n"
            .as_bytes(),
    );
    // File content carries CRLF and boundary-like lines that are not
    // full delimiter lines.
    let file_bytes: &[u8] = b"line1\r\n--AaB03xNotADelimiter\r\n--AaB03x junk\r\n\x00\x01\xffend";
    body.extend_from_slice(
        b"--AaB03x\r\nContent-Disposition: form-data; name=\"upload\"; filename=\"a b.txt\"\r\nContent-Type: application/octet-stream\r\nContent-Transfer-Encoding: binary\r\n\r\n",
    );
    body.extend_from_slice(file_bytes);
    body.extend_from_slice(b"\r\n--AaB03x--\r\n");
    let parsed = parse_multipart(
        &body,
        "multipart/form-data; boundary=AaB03x",
        MultipartOptions::new(),
    )
    .unwrap();
    assert_eq!(
        parsed,
        Multipart {
            fields: vec![
                ("title".to_string(), "Hello".to_string()),
                ("note".to_string(), "سلام".to_string()),
            ],
            files: vec![UploadedFile {
                name: "upload".to_string(),
                filename: "a b.txt".to_string(),
                content_type: "application/octet-stream".to_string(),
                size: file_bytes.len(),
                data: file_bytes.to_vec(),
            }],
        }
    );
}

#[test]
fn multipart_quoted_boundary_preamble_epilogue_padding_and_zero_parts() {
    let body = b"preamble junk\r\nmore preamble\r\n------=_Part_42 \t\r\nContent-Disposition: form-data; name=field1\r\n\r\nvalue\r\n------=_Part_42-- \r\nepilogue --ignored\r\n";
    let parsed = parse_multipart(
        body,
        "Multipart/Form-Data; boundary=\"----=_Part_42\"",
        MultipartOptions::new(),
    )
    .unwrap();
    assert_eq!(
        parsed.fields,
        vec![("field1".to_string(), "value".to_string())]
    );
    assert!(parsed.files.is_empty());
    // Immediate final delimiter: zero parts, with or without CRLF.
    for body in [&b"--b--\r\n"[..], &b"--b--"[..], &b"junk\r\n--b--  "[..]] {
        let parsed = parse_multipart(
            body,
            "multipart/form-data; boundary=b",
            MultipartOptions::new(),
        )
        .unwrap();
        assert_eq!(parsed, Multipart::default());
    }
    // Empty filename is still a file; empty content; default types.
    let body = b"--b\r\nContent-Disposition: form-data; name=\"f\"; filename=\"\"\r\n\r\n\r\n--b\r\nContent-Disposition: form-data; name=\"g\"\r\n\r\n\r\n--b--";
    let parsed = parse_multipart(
        body,
        "multipart/form-data; boundary=b",
        MultipartOptions::new(),
    )
    .unwrap();
    assert_eq!(
        parsed.files,
        vec![UploadedFile {
            name: "f".to_string(),
            filename: String::new(),
            content_type: "application/octet-stream".to_string(),
            size: 0,
            data: Vec::new(),
        }]
    );
    assert_eq!(parsed.fields, vec![("g".to_string(), String::new())]);
    // Escaped quotes inside a quoted filename.
    let body = b"--b\r\nContent-Disposition: form-data; name=\"f\"; filename=\"a\\\"b.txt\"\r\n\r\nx\r\n--b--\r\n";
    let parsed = parse_multipart(
        body,
        "multipart/form-data; boundary=b",
        MultipartOptions::new(),
    )
    .unwrap();
    assert_eq!(parsed.files[0].filename, "a\"b.txt");
}

#[test]
fn multipart_limits_and_invalid_options() {
    let two_fields = b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n12345\r\n--b\r\nContent-Disposition: form-data; name=\"c\"\r\n\r\nx\r\n--b--\r\n";
    let ct = "multipart/form-data; boundary=b";
    let err = parse_multipart(
        two_fields,
        ct,
        MultipartOptions {
            max_parts: 1,
            ..MultipartOptions::default()
        },
    )
    .unwrap_err();
    assert_too_large(&err, "maxParts");
    let err = parse_multipart(
        two_fields,
        ct,
        MultipartOptions {
            max_field_bytes: 4,
            ..MultipartOptions::default()
        },
    )
    .unwrap_err();
    assert_too_large(&err, "maxFieldBytes");
    let err = parse_multipart(
        two_fields,
        ct,
        MultipartOptions {
            max_total_bytes: 10,
            ..MultipartOptions::default()
        },
    )
    .unwrap_err();
    assert_too_large(&err, "maxTotalBytes");
    let file = b"--b\r\nContent-Disposition: form-data; name=\"f\"; filename=\"x\"\r\n\r\n123456\r\n--b--\r\n";
    let err = parse_multipart(
        file,
        ct,
        MultipartOptions {
            max_file_bytes: 5,
            ..MultipartOptions::default()
        },
    )
    .unwrap_err();
    assert_too_large(&err, "maxFileBytes");
    // Exactly at the limits passes.
    assert!(parse_multipart(
        two_fields,
        ct,
        MultipartOptions {
            max_parts: 2,
            max_field_bytes: 5,
            max_total_bytes: two_fields.len() as i64,
            ..MultipartOptions::default()
        },
    )
    .is_ok());
    for (options, key) in [
        (
            MultipartOptions {
                max_parts: 0,
                ..MultipartOptions::default()
            },
            "maxParts",
        ),
        (
            MultipartOptions {
                max_parts: 1001,
                ..MultipartOptions::default()
            },
            "maxParts",
        ),
        (
            MultipartOptions {
                max_field_bytes: -1,
                ..MultipartOptions::default()
            },
            "maxFieldBytes",
        ),
        (
            MultipartOptions {
                max_file_bytes: 268_435_457,
                ..MultipartOptions::default()
            },
            "maxFileBytes",
        ),
        (
            MultipartOptions {
                max_total_bytes: 536_870_913,
                ..MultipartOptions::default()
            },
            "maxTotalBytes",
        ),
    ] {
        let err = parse_multipart(two_fields, ct, options).unwrap_err();
        assert_upload_invalid(&err, key);
    }
}

#[test]
fn multipart_malformed_per_key() {
    let ok_body: &[u8] = b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nx\r\n--b--\r\n";
    let ct = "multipart/form-data; boundary=b";
    // contentType defects.
    for bad_ct in [
        "text/plain; boundary=b",
        "multipart/form-data",
        "multipart/form-data; boundary=",
        "multipart/form-data; boundary=b; boundary=c",
        "multipart/form-data; boundary=\"b c \"",
        "multipart/form-data; boundary=\"b#c\"",
        "multipart/form-data; boundary",
    ] {
        let err = parse_multipart(ok_body, bad_ct, MultipartOptions::new()).unwrap_err();
        assert_upload_invalid(&err, "contentType");
    }
    let long_boundary = format!("multipart/form-data; boundary={}", "b".repeat(71));
    let err = parse_multipart(ok_body, &long_boundary, MultipartOptions::new()).unwrap_err();
    assert_upload_invalid(&err, "contentType");
    // Body defects: no delimiter, no final delimiter, field not UTF-8.
    for body in [
        &b"no delimiters here"[..],
        &b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nx\r\n"[..],
        &b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n\xff\xfe\r\n--b--\r\n"[..],
    ] {
        let err = parse_multipart(body, ct, MultipartOptions::new()).unwrap_err();
        assert_upload_invalid(&err, "body");
    }
    // Header defects.
    let header_cases: Vec<Vec<u8>> = vec![
        // Header line without colon.
        b"--b\r\nNotAHeader\r\n\r\nx\r\n--b--\r\n".to_vec(),
        // Duplicate header name.
        b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\ncontent-disposition: form-data; name=\"b\"\r\n\r\nx\r\n--b--\r\n".to_vec(),
        // Missing disposition.
        b"--b\r\nContent-Type: text/plain\r\n\r\nx\r\n--b--\r\n".to_vec(),
        // Disposition not form-data.
        b"--b\r\nContent-Disposition: attachment; name=\"a\"\r\n\r\nx\r\n--b--\r\n".to_vec(),
        // Missing name.
        b"--b\r\nContent-Disposition: form-data; filename=\"x\"\r\n\r\nx\r\n--b--\r\n".to_vec(),
        // Empty name.
        b"--b\r\nContent-Disposition: form-data; name=\"\"\r\n\r\nx\r\n--b--\r\n".to_vec(),
        // filename* without filename.
        b"--b\r\nContent-Disposition: form-data; name=\"a\"; filename*=UTF-8''x.txt\r\n\r\nx\r\n--b--\r\n".to_vec(),
        // Duplicate disposition parameter.
        b"--b\r\nContent-Disposition: form-data; name=\"a\"; name=\"b\"\r\n\r\nx\r\n--b--\r\n".to_vec(),
        // Bad part content type.
        b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\nContent-Type: not-a-media-type\r\n\r\nx\r\n--b--\r\n".to_vec(),
        // Unsupported transfer encoding.
        b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\nContent-Transfer-Encoding: base64\r\n\r\nx\r\n--b--\r\n".to_vec(),
        // Header block over 16384 bytes.
        format!(
            "--b\r\nContent-Disposition: form-data; name=\"a\"\r\nX-Pad: {}\r\n\r\nx\r\n--b--\r\n",
            "p".repeat(16400)
        )
        .into_bytes(),
    ];
    for body in header_cases {
        let err = parse_multipart(&body, ct, MultipartOptions::new()).unwrap_err();
        assert_upload_invalid(&err, "headers");
    }
}

#[test]
fn safe_filename_vectors() {
    let cases: &[(&str, &str)] = &[
        ("report.pdf", "report.pdf"),
        ("/home/user/report.pdf", "report.pdf"),
        ("C:\\Users\\x\\report.pdf", "report.pdf"),
        ("../../etc/passwd", "passwd"),
        ("..\\..\\windows\\win.ini", "win.ini"),
        ("  spaced   name .txt ", "spaced name .txt"),
        ("...hidden...", "hidden"),
        (". . .", "file"),
        ("", "file"),
        ("/", "file"),
        ("a/b/", "file"),
        ("na\u{1}me\u{7f}.txt", "name.txt"),
        ("tab\tname.txt", "tabname.txt"),
        ("سلام دنیا.txt", "سلام دنیا.txt"),
    ];
    for (input, expected) in cases {
        assert_eq!(safe_filename(input), *expected, "{input:?}");
    }
    // Truncation to 255 chars, trailing dots/spaces re-trimmed.
    let long = format!("{}.txt", "a".repeat(300));
    assert_eq!(safe_filename(&long).chars().count(), 255);
    let dotted = format!("{}...", "a".repeat(254));
    assert_eq!(safe_filename(&dotted), "a".repeat(254));
}

// ---------------------------------------------------------------------
// Capabilities + error statuses (slices 14-16)
// ---------------------------------------------------------------------

#[test]
fn slices_14_16_capabilities_and_error_statuses() {
    assert_eq!(BUILTIN_CAPABILITIES.len(), 14);
    assert_eq!(
        &BUILTIN_CAPABILITIES[BUILTIN_CAPABILITIES.len() - 4..],
        [
            "http.cors",
            "http.security_headers",
            "docs.openapi",
            "upload.multipart"
        ]
    );
    let registry = builtin_registry();
    for name in [
        "http.cors",
        "http.security_headers",
        "docs.openapi",
        "upload.multipart",
    ] {
        assert!(registry.has(name), "{name}");
    }
    assert_eq!(error_status(ErrorCode::CorsInvalid), 400);
    assert_eq!(error_status(ErrorCode::SecurityInvalid), 400);
    assert_eq!(error_status(ErrorCode::OpenApiInvalid), 400);
    assert_eq!(error_status(ErrorCode::UploadInvalid), 400);
    assert_eq!(error_status(ErrorCode::UploadTooLarge), 413);
    assert_eq!(ErrorCode::CorsInvalid.as_str(), "cors.invalid");
    assert_eq!(ErrorCode::SecurityInvalid.as_str(), "security.invalid");
    assert_eq!(ErrorCode::OpenApiInvalid.as_str(), "openapi.invalid");
    assert_eq!(ErrorCode::UploadInvalid.as_str(), "upload.invalid");
    assert_eq!(ErrorCode::UploadTooLarge.as_str(), "upload.too_large");
}

// ---------------------------------------------------------------------
// Parity reconciliation: exact messages identical to the TS edition
// ---------------------------------------------------------------------

#[test]
fn exact_invalid_messages_mirror_typescript() {
    // CORS origins + credentials.
    let err = cors_middleware(CorsOptions {
        origins: vec![],
        ..CorsOptions::default()
    })
    .err()
    .expect("invalid origins");
    assert_eq!(
        err.message,
        "Invalid CORS: \"origins\" must be a non-empty list of at most 100 origins (\"*\" or scheme://host[:port])."
    );
    assert_eq!(
        err.remediation.as_deref(),
        Some("Set \"origins\" to a non-empty list of at most 100 origins (\"*\" or scheme://host[:port]).")
    );
    assert_eq!(err.detail("key"), Some("origins"));
    let err = cors_middleware(CorsOptions {
        credentials: true,
        ..CorsOptions::default()
    })
    .err()
    .expect("credentials with wildcard");
    assert_eq!(
        err.message,
        "Invalid CORS: \"credentials\" must be false when origins contains \"*\"."
    );
    assert_eq!(
        err.remediation.as_deref(),
        Some("Set \"credentials\" to false when origins contains \"*\".")
    );
    assert_eq!(err.detail("key"), Some("credentials"));

    // Security frameOptions (+ the other enum/string/hsts strings).
    let err = security_headers_middleware(SecurityHeadersOptions {
        frame_options: Some("ALLOWALL".to_string()),
        ..SecurityHeadersOptions::default()
    })
    .err()
    .expect("invalid frameOptions");
    assert_eq!(
        err.message,
        "Invalid security headers: \"frameOptions\" must be \"DENY\", \"SAMEORIGIN\" or false."
    );
    assert_eq!(
        err.remediation.as_deref(),
        Some("Set \"frameOptions\" to \"DENY\", \"SAMEORIGIN\" or false.")
    );
    assert_eq!(err.detail("key"), Some("frameOptions"));
    let err = security_headers_middleware(SecurityHeadersOptions {
        referrer_policy: Some("sometimes".to_string()),
        ..SecurityHeadersOptions::default()
    })
    .err()
    .expect("invalid referrerPolicy");
    assert_eq!(
        err.message,
        "Invalid security headers: \"referrerPolicy\" must be one of no-referrer, no-referrer-when-downgrade, origin, origin-when-cross-origin, same-origin, strict-origin, strict-origin-when-cross-origin, unsafe-url or false."
    );
    let err = security_headers_middleware(SecurityHeadersOptions {
        cross_origin_opener_policy: Some("same-site".to_string()),
        ..SecurityHeadersOptions::default()
    })
    .err()
    .expect("invalid crossOriginOpenerPolicy");
    assert_eq!(
        err.message,
        "Invalid security headers: \"crossOriginOpenerPolicy\" must be \"same-origin\", \"same-origin-allow-popups\", \"unsafe-none\" or false."
    );
    let err = security_headers_middleware(SecurityHeadersOptions {
        content_security_policy: Some("   ".to_string()),
        ..SecurityHeadersOptions::default()
    })
    .err()
    .expect("invalid contentSecurityPolicy");
    assert_eq!(
        err.message,
        "Invalid security headers: \"contentSecurityPolicy\" must be a non-empty string of at most 2048 characters without control characters, or false."
    );
    let err = security_headers_middleware(SecurityHeadersOptions {
        hsts: Some(HstsOptions::new(63_072_001)),
        ..SecurityHeadersOptions::default()
    })
    .err()
    .expect("invalid hsts range");
    assert_eq!(
        err.message,
        "Invalid security headers: \"hsts\" must be false or an object {maxAgeSec, includeSubDomains?, preload?} with maxAgeSec an integer between 0 and 63072000."
    );
    let err = security_headers_middleware(SecurityHeadersOptions {
        hsts: Some(HstsOptions {
            max_age_sec: 31536000,
            include_sub_domains: false,
            preload: true,
        }),
        ..SecurityHeadersOptions::default()
    })
    .err()
    .expect("invalid hsts preload");
    assert_eq!(
        err.message,
        "Invalid security headers: \"hsts\" must be preload only with includeSubDomains true and maxAgeSec at least 31536000."
    );

    // OpenAPI path + responses (+ method/operationId/params/tags).
    let err = OpenApiBuilder::new("T", "1")
        .route(OpenApiRoute {
            responses: vec![OpenApiResponse::new(200, "OK")],
            ..OpenApiRoute::new("get", "/x/")
        })
        .document()
        .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid OpenAPI: \"path\" must be a path starting with \"/\" (max 512 characters, non-empty segments, :param segments, no query, fragment or trailing slash)."
    );
    assert_eq!(
        err.remediation.as_deref(),
        Some("Set \"path\" to a path starting with \"/\" (max 512 characters, non-empty segments, :param segments, no query, fragment or trailing slash).")
    );
    assert_eq!(err.detail("key"), Some("path"));
    let err = OpenApiBuilder::new("T", "1")
        .route(OpenApiRoute::new("get", "/x"))
        .document()
        .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid OpenAPI: \"responses\" must be a non-empty map of status codes (100-599) to {description, schema?}."
    );
    assert_eq!(
        err.remediation.as_deref(),
        Some("Set \"responses\" to a non-empty map of status codes (100-599) to {description, schema?}.")
    );
    assert_eq!(err.detail("key"), Some("responses"));
    let err = OpenApiBuilder::new("T", "1")
        .route(OpenApiRoute {
            responses: vec![OpenApiResponse::new(200, " ")],
            ..OpenApiRoute::new("get", "/x")
        })
        .document()
        .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid OpenAPI: \"responses\" must be a non-empty string of at most 500 characters without control characters."
    );
    let err = OpenApiBuilder::new("T", "1")
        .route(OpenApiRoute {
            responses: vec![OpenApiResponse::new(200, "OK")],
            ..OpenApiRoute::new("fetch", "/x")
        })
        .document()
        .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid OpenAPI: \"method\" must be one of get, put, post, delete, options, head, patch, trace."
    );
    let err = OpenApiBuilder::new("T", "1")
        .route(OpenApiRoute {
            operation_id: Some("1bad".to_string()),
            responses: vec![OpenApiResponse::new(200, "OK")],
            ..OpenApiRoute::new("get", "/x")
        })
        .document()
        .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid OpenAPI: \"operationId\" must be a string matching [A-Za-z][A-Za-z0-9_-]*, at most 128 characters."
    );
    let err = OpenApiBuilder::new("T", "1")
        .route(OpenApiRoute {
            params: Some(Schema::object(vec![("other", Schema::string())]).unwrap()),
            responses: vec![OpenApiResponse::new(200, "OK")],
            ..OpenApiRoute::new("get", "/x/:id")
        })
        .document()
        .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid OpenAPI: \"params\" must be an object schema declaring only path parameters."
    );
    let err = OpenApiBuilder::new("T", "1")
        .route(OpenApiRoute {
            tags: vec![" ".to_string()],
            responses: vec![OpenApiResponse::new(200, "OK")],
            ..OpenApiRoute::new("get", "/x")
        })
        .document()
        .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid OpenAPI: \"tags\" must be a non-empty string of at most 64 characters without control characters."
    );

    // Multipart contentType + headers (+ disposition/part CT/CTE/body).
    let err =
        parse_multipart(b"--b--", "text/plain; boundary=b", MultipartOptions::new()).unwrap_err();
    assert_eq!(
        err.message,
        "Invalid upload: \"contentType\" must be multipart/form-data with exactly one boundary parameter (1-70 boundary characters)."
    );
    assert_eq!(
        err.remediation.as_deref(),
        Some("Set \"contentType\" to multipart/form-data with exactly one boundary parameter (1-70 boundary characters).")
    );
    assert_eq!(err.detail("key"), Some("contentType"));
    let ct = "multipart/form-data; boundary=b";
    let err = parse_multipart(
        b"--b\r\nNotAHeader\r\n\r\nv\r\n--b--",
        ct,
        MultipartOptions::new(),
    )
    .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid upload: \"headers\" must be part header lines \"Name: value\" (block at most 16384 bytes, no duplicates)."
    );
    assert_eq!(
        err.remediation.as_deref(),
        Some("Set \"headers\" to part header lines \"Name: value\" (block at most 16384 bytes, no duplicates).")
    );
    assert_eq!(err.detail("key"), Some("headers"));
    let err = parse_multipart(
        b"--b\r\nContent-Type: text/plain\r\n\r\nv\r\n--b--",
        ct,
        MultipartOptions::new(),
    )
    .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid upload: \"headers\" must be a Content-Disposition: form-data header with a name parameter (max 256 characters, no control characters)."
    );
    let err = parse_multipart(
        b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\nContent-Type: not-a-media-type\r\n\r\nv\r\n--b--",
        ct,
        MultipartOptions::new(),
    )
    .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid upload: \"headers\" must be a valid token/token Content-Type."
    );
    let err = parse_multipart(
        b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\nContent-Transfer-Encoding: base64\r\n\r\nv\r\n--b--",
        ct,
        MultipartOptions::new(),
    )
    .unwrap_err();
    assert_eq!(
        err.message,
        "Invalid upload: \"headers\" must be binary, 7bit or 8bit Content-Transfer-Encoding."
    );
    let err = parse_multipart(b"no boundary here", ct, MultipartOptions::new()).unwrap_err();
    assert_eq!(
        err.message,
        "Invalid upload: \"body\" must be a multipart body with a final boundary delimiter."
    );

    // upload.too_large shape: message, remediation, details.
    let err = parse_multipart(
        b"--b\r\nContent-Disposition: form-data; name=\"f\"; filename=\"a\"\r\n\r\n12345\r\n--b--",
        ct,
        MultipartOptions {
            max_file_bytes: 4,
            ..MultipartOptions::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::UploadTooLarge);
    assert_eq!(
        err.message,
        "Invalid upload: \"maxFileBytes\" must be at most 4 bytes."
    );
    assert_eq!(
        err.remediation.as_deref(),
        Some("Set \"maxFileBytes\" to at most 4 bytes.")
    );
    assert_eq!(err.detail("key"), Some("maxFileBytes"));
}

#[test]
fn multipart_parity_size_before_utf8_strict_headers_parameter_tokens() {
    let ct = "multipart/form-data; boundary=b";
    // Field over the size limit AND not valid UTF-8: too_large wins.
    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n");
    body.extend_from_slice(&[0xff, 0xfe, 0xff, 0xfe, 0xff]);
    body.extend_from_slice(b"\r\n--b--");
    let err = parse_multipart(
        &body,
        ct,
        MultipartOptions {
            max_field_bytes: 4,
            ..MultipartOptions::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::UploadTooLarge);
    assert_eq!(err.detail("key"), Some("maxFieldBytes"));
    // Within the limit, invalid UTF-8 is the body defect.
    let err = parse_multipart(&body, ct, MultipartOptions::new()).unwrap_err();
    assert_eq!(err.code, ErrorCode::UploadInvalid);
    assert_eq!(
        err.message,
        "Invalid upload: \"body\" must be valid UTF-8 in field parts."
    );

    // Header block must be valid UTF-8.
    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\nX-Custom: ");
    body.push(0xff);
    body.extend_from_slice(b"\r\n\r\nv\r\n--b--");
    let err = parse_multipart(&body, ct, MultipartOptions::new()).unwrap_err();
    assert_upload_invalid(&err, "headers");
    // Control characters in a header line (except tab) are rejected.
    let err = parse_multipart(
        b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\nX-Custom: a\x01b\r\n\r\nv\r\n--b--",
        ct,
        MultipartOptions::new(),
    )
    .unwrap_err();
    assert_upload_invalid(&err, "headers");
    // Tab in a header value is fine.
    let parsed = parse_multipart(
        b"--b\r\nContent-Disposition: form-data; name=\"a\"\r\nX-Custom: a\tb\r\n\r\nv\r\n--b--",
        ct,
        MultipartOptions::new(),
    )
    .unwrap();
    assert_eq!(parsed.fields, vec![("a".to_string(), "v".to_string())]);

    // Unquoted boundary is loose (spaces and '=' allowed, trimmed);
    // a trailing ';' ends the parameter list.
    let parsed = parse_multipart(
        b"--a b=c\r\nContent-Disposition: form-data; name=\"x\"\r\n\r\nv\r\n--a b=c--",
        "multipart/form-data; boundary= a b=c ;",
        MultipartOptions::new(),
    )
    .unwrap();
    assert_eq!(parsed.fields, vec![("x".to_string(), "v".to_string())]);
    // Every other unquoted parameter value must be an RFC token.
    let err = parse_multipart(
        b"--b--",
        "multipart/form-data; boundary=b; charset=utf/8",
        MultipartOptions::new(),
    )
    .unwrap_err();
    assert_upload_invalid(&err, "contentType");
    let err = parse_multipart(
        b"--b\r\nContent-Disposition: form-data; name=\"a\"; size=1/2\r\n\r\nv\r\n--b--",
        ct,
        MultipartOptions::new(),
    )
    .unwrap_err();
    assert_upload_invalid(&err, "headers");
}
