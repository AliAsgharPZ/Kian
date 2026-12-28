#![allow(clippy::err_expect)] // App intentionally has no Debug impl

use kian_core::{
    App, AppConfig, AppState, ErrorCode, KianError, LogLevel, Logger, MemorySink, Method, Request,
    Response,
};
use std::sync::Arc;

fn quiet_app() -> App {
    App::with_logger(
        AppConfig::new("demo"),
        Logger::with_sink(LogLevel::Error, Box::new(MemorySink::new())),
    )
    .expect("valid config")
}

#[test]
fn lifecycle_transitions_in_order_defaults_applied() {
    let app = quiet_app();
    assert_eq!(app.config().log_level, LogLevel::Info);
    assert_eq!(app.config().shutdown_timeout_ms, 5000);
    app.start().expect("start");
    app.stop().expect("stop");
    assert_eq!(
        app.state_history(),
        &[
            AppState::Created,
            AppState::Configured,
            AppState::Running,
            AppState::Stopping,
            AppState::Stopped
        ]
    );
}

#[test]
fn invalid_config_names_the_key() {
    let err = App::new(AppConfig::new("")).err().expect("empty name");
    assert_eq!(err.code.as_str(), "config.invalid");
    assert_eq!(err.detail("key"), Some("name"));

    let err = App::new(AppConfig::new("x").with_shutdown_timeout_ms(0))
        .err()
        .expect("zero timeout");
    assert_eq!(err.code, ErrorCode::ConfigInvalid);
    assert_eq!(err.detail("key"), Some("shutdownTimeoutMs"));
}

#[test]
fn illegal_transitions_and_idempotent_stop() {
    let app = quiet_app();
    assert_eq!(
        app.stop().err().expect("stop before start").code.as_str(),
        "app.invalid_state"
    );
    app.start().expect("start");
    assert_eq!(
        app.start().err().expect("start twice").code.as_str(),
        "app.invalid_state"
    );
    app.stop().expect("stop");
    app.stop().expect("stop idempotent");
    assert_eq!(app.state(), AppState::Stopped);
}

#[test]
fn logger_filters_and_fields_reach_sink() {
    let sink = Arc::new(MemorySink::new());
    struct Shared(Arc<MemorySink>);
    impl kian_core::Sink for Shared {
        fn write(&self, record: &kian_core::LogRecord) {
            self.0.write(record);
        }
    }
    let logger = Logger::with_sink(LogLevel::Warn, Box::new(Shared(sink.clone())));
    logger.debug("hidden", &[]);
    logger.info("hidden", &[]);
    logger.warn("shown", &[("requestId", "r1"), ("count", "3")]);
    let records = sink.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].level, LogLevel::Warn);
    assert_eq!(
        records[0].fields,
        vec![
            ("requestId".to_string(), "r1".to_string()),
            ("count".to_string(), "3".to_string())
        ]
    );
}

#[test]
fn route_match_extracts_params() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/users/:id", |req| {
            Ok(Response::json(
                200,
                format!("{{\"id\":\"{}\"}}", req.param("id").unwrap_or("")),
            ))
        })
        .expect("register");
    app.start().expect("start");
    let res = app
        .dispatch(Request::new(Method::Get, "/users/42"))
        .expect("dispatch");
    assert_eq!(res.status, 200);
    assert_eq!(res.body, "{\"id\":\"42\"}");
    app.stop().expect("stop");
}

#[test]
fn unknown_path_and_wrong_method() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/users/:id", |_| Ok(Response::json(200, "{}")))
        .expect("register");
    app.start().expect("start");
    let err = app
        .dispatch(Request::new(Method::Get, "/nope"))
        .err()
        .expect("not found");
    assert_eq!(err.code.as_str(), "route.not_found");
    let err = app
        .dispatch(Request::new(Method::Post, "/users/42"))
        .err()
        .expect("method not allowed");
    assert_eq!(err.code.as_str(), "route.method_not_allowed");
    assert_eq!(err.detail("allowedMethods"), Some("GET"));
    app.stop().expect("stop");
}

#[test]
fn duplicate_route_rejected() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/a", |_| Ok(Response::json(200, "{}")))
        .expect("first");
    let err = app
        .router_mut()
        .get("/a", |_| Ok(Response::json(200, "{}")))
        .err()
        .expect("duplicate");
    assert_eq!(err.code.as_str(), "route.duplicate");
}

#[test]
fn handler_error_propagates_code_preserved() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/boom", |_| {
            Err(KianError::new(ErrorCode::RouteNotFound, "gone"))
        })
        .expect("register");
    app.start().expect("start");
    let err = app
        .dispatch(Request::new(Method::Get, "/boom"))
        .err()
        .expect("handler error");
    assert_eq!(err.code.as_str(), "route.not_found");
    app.stop().expect("stop");
}

#[test]
fn static_route_beats_param_and_param_name_duplicate() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/users/:id", |req| {
            Ok(Response::json(
                200,
                format!("{{\"who\":\"{}\"}}", req.param("id").unwrap_or("")),
            ))
        })
        .expect("param route");
    app.router_mut()
        .get("/users/me", |_| {
            Ok(Response::json(200, "{\"who\":\"me-static\"}"))
        })
        .expect("static route");
    let err = app
        .router_mut()
        .get("/users/:userId", |_| Ok(Response::json(200, "{}")))
        .err()
        .expect("param-name duplicate");
    assert_eq!(err.code.as_str(), "route.duplicate");
    app.start().expect("start");
    let res = app
        .dispatch(Request::new(Method::Get, "/users/me"))
        .expect("dispatch");
    assert_eq!(res.body, "{\"who\":\"me-static\"}");
    app.stop().expect("stop");
}

#[test]
fn path_normalization_slashes_query_percent_decoding() {
    let mut app = quiet_app();
    app.router_mut()
        .get("/users/:id", |req| {
            Ok(Response::json(
                200,
                format!("{{\"id\":\"{}\"}}", req.param("id").unwrap_or("")),
            ))
        })
        .expect("register");
    app.start().expect("start");
    for path in ["/users/42/", "//users//42", "/users/42?tab=a"] {
        let res = app
            .dispatch(Request::new(Method::Get, path))
            .expect("dispatch");
        assert_eq!(res.body, "{\"id\":\"42\"}", "{path}");
    }
    let res = app
        .dispatch(Request::new(Method::Get, "/users/a%20b"))
        .expect("dispatch");
    assert_eq!(res.body, "{\"id\":\"a b\"}");
    app.stop().expect("stop");
}

#[test]
fn panicking_log_sink_is_isolated() {
    struct PanicSink;
    impl kian_core::Sink for PanicSink {
        fn write(&self, _record: &kian_core::LogRecord) {
            panic!("sink down");
        }
    }
    let logger = Logger::with_sink(LogLevel::Debug, Box::new(PanicSink));
    logger.error("still fine", &[]);
}

#[test]
fn param_decoding_and_duplicate_name_parity() {
    // Kiwi review: percent-decoding matches TS decodeURIComponent
    // fallback (malformed/invalid-UTF8 stays literal, never lossy);
    // a duplicate param name resolves to the last occurrence.
    let mut app = quiet_app();
    app.router_mut()
        .get("/p/:id/:id", |req| {
            Ok(Response::json(
                200,
                format!("{{\"id\":\"{}\"}}", req.param("id").unwrap_or("")),
            ))
        })
        .expect("register");
    app.start().expect("start");
    for (path, expected) in [
        ("/p/first/second", "{\"id\":\"second\"}"),
        ("/p/x/%41%42", "{\"id\":\"AB\"}"),
        ("/p/x/%FF", "{\"id\":\"%FF\"}"),
        ("/p/x/%41%zz", "{\"id\":\"%41%zz\"}"),
        ("/p/x/%C3%A9", "{\"id\":\"é\"}"),
        ("/p/x/%", "{\"id\":\"%\"}"),
    ] {
        let res = app
            .dispatch(Request::new(Method::Get, path))
            .expect("dispatch");
        assert_eq!(res.body, expected, "{path}");
    }
    app.stop().expect("stop");
}
