//! Slice 13 vectors: event bus + metrics registry. Vectors mirror
//! the TS suite.

use std::sync::{Arc, Mutex};

use kian_core::{
    builtin_registry, error_status, metrics_middleware, BucketBound, BucketSnapshot, ErrorCode,
    EventBus, KianError, Method, MetricType, MetricsRegistry, Request, Response, SeriesSnapshot,
    Value, BUILTIN_CAPABILITIES,
};

fn assert_invalid(err: &KianError, code: ErrorCode, message: &str, key: &str) {
    assert_eq!(err.code, code, "{err:?}");
    assert_eq!(err.message, message, "{err:?}");
    assert_eq!(err.details, vec![("key".to_string(), key.to_string())]);
    let expected = message
        .split_once(" must be ")
        .map(|(_, rest)| rest.trim_end_matches('.'))
        .expect("message shape");
    assert_eq!(
        err.remediation.as_deref(),
        Some(format!("Set \"{key}\" to {expected}.").as_str())
    );
}

type Handler = Box<dyn Fn(&Value) -> kian_core::Result<()> + Send + Sync>;

fn recorder() -> (Arc<Mutex<Vec<String>>>, impl Fn(&str) -> Handler) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let make = {
        let log = Arc::clone(&log);
        move |label: &str| -> Handler {
            let log = Arc::clone(&log);
            let label = label.to_string();
            Box::new(move |payload: &Value| {
                let suffix = match payload {
                    Value::String(text) => format!(":{text}"),
                    _ => String::new(),
                };
                log.lock().unwrap().push(format!("{label}{suffix}"));
                Ok(())
            })
        }
    };
    (log, make)
}

// ---------------------------------------------------------------------
// EventBus
// ---------------------------------------------------------------------

#[test]
fn events_on_emit_order_and_payload() {
    let bus = EventBus::new();
    let (log, make) = recorder();
    bus.on("user.created", make("first")).unwrap();
    bus.on("user.created", make("second")).unwrap();
    bus.on("user.deleted", make("other")).unwrap();
    let result = bus
        .emit("user.created", &Value::String("u1".to_string()))
        .unwrap();
    assert_eq!(result.delivered, 2);
    assert!(result.failures.is_empty());
    assert_eq!(*log.lock().unwrap(), vec!["first:u1", "second:u1"]);
    let result = bus.emit("nothing.here", &Value::Null).unwrap();
    assert_eq!(result.delivered, 0);
    assert!(result.failures.is_empty());
}

#[test]
fn events_once_removed_before_handler_reentrant_emit() {
    let bus = Arc::new(EventBus::new());
    let calls = Arc::new(Mutex::new(0));
    let inner_bus = Arc::clone(&bus);
    let inner_calls = Arc::clone(&calls);
    bus.once("ping", move |_| {
        *inner_calls.lock().unwrap() += 1;
        // Re-entrant emit must not retrigger this once listener.
        let result = inner_bus.emit("ping", &Value::Null)?;
        assert_eq!(result.delivered, 0);
        Ok(())
    })
    .unwrap();
    let result = bus.emit("ping", &Value::Null).unwrap();
    assert_eq!(result.delivered, 1);
    assert_eq!(*calls.lock().unwrap(), 1);
    assert_eq!(bus.listener_count(None).unwrap(), 0);
    let result = bus.emit("ping", &Value::Null).unwrap();
    assert_eq!(result.delivered, 0);
}

#[test]
fn events_wildcard_matches_exactly_one_segment() {
    let bus = EventBus::new();
    let (log, make) = recorder();
    bus.on("user.*", make("user")).unwrap();
    bus.on("*", make("single")).unwrap();
    bus.on("*.created", make("created")).unwrap();
    assert_eq!(bus.emit("user.created", &Value::Null).unwrap().delivered, 2);
    assert_eq!(
        bus.emit("user.profile.updated", &Value::Null)
            .unwrap()
            .delivered,
        0
    );
    assert_eq!(bus.emit("user", &Value::Null).unwrap().delivered, 1);
    assert_eq!(
        bus.emit("order.created", &Value::Null).unwrap().delivered,
        1
    );
    assert_eq!(
        *log.lock().unwrap(),
        vec!["user", "created", "single", "created"]
    );
}

#[test]
fn events_off_unknown_known_and_ids_never_reused() {
    let bus = EventBus::new();
    let (_, make) = recorder();
    let first = bus.on("a.b", make("x")).unwrap();
    let second = bus.on("a.b", make("y")).unwrap();
    assert_eq!((first, second), (1, 2));
    assert!(bus.off(first));
    assert!(!bus.off(first));
    assert!(!bus.off(999));
    let third = bus.on("a.b", make("z")).unwrap();
    assert_eq!(third, 3);
    assert_eq!(bus.listener_count(Some("a.b")).unwrap(), 2);
}

#[test]
fn events_max_listeners_per_pattern() {
    let bus = EventBus::with_max_listeners(2).unwrap();
    let (_, make) = recorder();
    bus.on("a.b", make("x")).unwrap();
    bus.once("a.b", make("y")).unwrap();
    let err = bus.on("a.b", make("z")).unwrap_err();
    assert_invalid(
        &err,
        ErrorCode::EventInvalid,
        "Invalid event: \"maxListeners\" must be at most 2 listeners per event.",
        "maxListeners",
    );
    bus.on("a.c", make("other pattern")).unwrap(); // per exact pattern
    for bad in [0, 10_001, -1] {
        assert_invalid(
            &EventBus::with_max_listeners(bad).err().unwrap(),
            ErrorCode::EventInvalid,
            "Invalid event: \"maxListeners\" must be an integer between 1 and 10000.",
            "maxListeners",
        );
    }
}

#[test]
fn events_invalid_names() {
    let bus = EventBus::new();
    let (_, make) = recorder();
    let message = "Invalid event: \"event\" must be a dotted lowercase name like \
                   \"user.created\" (segments of [a-z0-9_-] starting with a letter, \
                   or \"*\", max 128 chars).";
    for bad in [
        "User.created",
        "user..created",
        "user.",
        ".user",
        "1user.created",
        "",
        "user.c*",
        "user.cre ated",
        &"a".repeat(129),
    ] {
        assert_invalid(
            &bus.on(bad, make("x")).unwrap_err(),
            ErrorCode::EventInvalid,
            message,
            "event",
        );
    }
    // Emit names must not contain '*'.
    for bad in ["user.*", "*", "User.created"] {
        assert_invalid(
            &bus.emit(bad, &Value::Null).unwrap_err(),
            ErrorCode::EventInvalid,
            message,
            "event",
        );
    }
    assert_eq!(
        bus.listener_count(Some("Bad")).unwrap_err().code,
        ErrorCode::EventInvalid
    );
    assert_eq!(
        bus.clear(Some("Bad")).unwrap_err().code,
        ErrorCode::EventInvalid
    );
    // Valid edge names.
    bus.on(&"a".repeat(128), make("long")).unwrap();
    bus.on("a-1_b.c2", make("chars")).unwrap();
}

#[test]
fn events_handler_failures_collected_others_still_run() {
    let bus = EventBus::new();
    let (log, make) = recorder();
    bus.on("job.done", make("before")).unwrap();
    bus.on("job.done", |_| {
        Err(KianError::new(ErrorCode::AuthForbidden, "No."))
    })
    .unwrap();
    bus.on("job.done", make("after")).unwrap();
    bus.on("job.done", |_| {
        Err(KianError::new(ErrorCode::HandlerError, "Handler failed."))
    })
    .unwrap();
    let result = bus.emit("job.done", &Value::Null).unwrap();
    assert_eq!(result.delivered, 2);
    assert_eq!(result.failures.len(), 2);
    assert_eq!(result.failures[0].code, "auth.forbidden");
    assert_eq!(result.failures[0].message, "No.");
    assert_eq!(result.failures[1].code, "handler.error");
    assert_eq!(result.failures[1].message, "Handler failed.");
    assert_eq!(*log.lock().unwrap(), vec!["before", "after"]);
}

#[test]
fn events_snapshot_semantics_add_and_remove_during_emit() {
    // Added during emit: not called this emit, called next emit.
    let bus = Arc::new(EventBus::new());
    let (log, make) = recorder();
    let adder_bus = Arc::clone(&bus);
    bus.on("tick", move |_| {
        adder_bus.on("tick", make("late"))?;
        Ok(())
    })
    .unwrap();
    bus.emit("tick", &Value::Null).unwrap();
    assert!(log.lock().unwrap().is_empty());
    bus.emit("tick", &Value::Null).unwrap();
    assert_eq!(*log.lock().unwrap(), vec!["late"]);

    // Removed during emit: still called from the snapshot.
    let bus = Arc::new(EventBus::new());
    let (log, make) = recorder();
    let victim_id = Arc::new(Mutex::new(0u64));
    let remover_bus = Arc::clone(&bus);
    let victim_ref = Arc::clone(&victim_id);
    bus.on("tock", move |_| {
        remover_bus.off(*victim_ref.lock().unwrap());
        Ok(())
    })
    .unwrap();
    *victim_id.lock().unwrap() = bus.on("tock", make("victim")).unwrap();
    let result = bus.emit("tock", &Value::Null).unwrap();
    assert_eq!(result.delivered, 2);
    assert_eq!(*log.lock().unwrap(), vec!["victim"]);
    let result = bus.emit("tock", &Value::Null).unwrap();
    assert_eq!(result.delivered, 1); // only the remover remains
}

#[test]
fn events_listener_count_names_and_clear() {
    let bus = EventBus::new();
    let (_, make) = recorder();
    bus.on("user.created", make("a")).unwrap();
    bus.on("user.created", make("b")).unwrap();
    bus.on("order.*", make("c")).unwrap();
    bus.once("audit", make("d")).unwrap();
    assert_eq!(bus.listener_count(None).unwrap(), 4);
    assert_eq!(bus.listener_count(Some("user.created")).unwrap(), 2);
    assert_eq!(bus.listener_count(Some("order.created")).unwrap(), 0); // exact pattern
    assert_eq!(bus.event_names(), vec!["audit", "order.*", "user.created"]);
    assert_eq!(bus.clear(Some("user.created")).unwrap(), 2);
    assert_eq!(bus.clear(Some("user.created")).unwrap(), 0);
    assert_eq!(bus.event_names(), vec!["audit", "order.*"]);
    assert_eq!(bus.clear(None).unwrap(), 2);
    assert_eq!(bus.listener_count(None).unwrap(), 0);
    assert!(bus.event_names().is_empty());
}

// ---------------------------------------------------------------------
// MetricsRegistry
// ---------------------------------------------------------------------

#[test]
fn metrics_counter_increment_amount_and_label_series() {
    let registry = MetricsRegistry::new();
    registry.increment("requests_total", 1.0, &[]).unwrap();
    registry.increment("requests_total", 2.5, &[]).unwrap();
    registry
        .increment(
            "requests_total",
            1.0,
            &[("method", "GET"), ("status", "200")],
        )
        .unwrap();
    registry
        .increment(
            "requests_total",
            1.0,
            &[("status", "200"), ("method", "GET")],
        )
        .unwrap(); // same series: label order does not matter
    registry
        .increment(
            "requests_total",
            1.0,
            &[("method", "POST"), ("status", "200")],
        )
        .unwrap();
    let snapshot = registry.snapshot();
    assert_eq!(snapshot.len(), 1);
    let metric = &snapshot[0];
    assert_eq!(metric.name, "requests_total");
    assert_eq!(metric.metric_type, MetricType::Counter);
    assert_eq!(metric.help, None);
    assert_eq!(
        metric.series,
        vec![
            SeriesSnapshot::Value {
                labels: vec![],
                value: 3.5
            },
            SeriesSnapshot::Value {
                labels: vec![
                    ("method".to_string(), "GET".to_string()),
                    ("status".to_string(), "200".to_string()),
                ],
                value: 2.0,
            },
            SeriesSnapshot::Value {
                labels: vec![
                    ("method".to_string(), "POST".to_string()),
                    ("status".to_string(), "200".to_string()),
                ],
                value: 1.0,
            },
        ]
    );
}

#[test]
fn metrics_gauge_set_add_negative() {
    let registry = MetricsRegistry::new();
    registry
        .set_gauge("temperature", -2.5, &[("room", "a")])
        .unwrap();
    registry
        .add_gauge("temperature", -1.25, &[("room", "a")])
        .unwrap();
    registry.add_gauge("temperature", 10.0, &[]).unwrap();
    let snapshot = registry.snapshot();
    assert_eq!(snapshot[0].metric_type, MetricType::Gauge);
    assert_eq!(
        snapshot[0].series,
        vec![
            SeriesSnapshot::Value {
                labels: vec![],
                value: 10.0
            },
            SeriesSnapshot::Value {
                labels: vec![("room".to_string(), "a".to_string())],
                value: -3.75,
            },
        ]
    );
    registry
        .set_gauge("temperature", 0.0, &[("room", "a")])
        .unwrap();
    assert_eq!(
        registry.snapshot()[0].series[1],
        SeriesSnapshot::Value {
            labels: vec![("room".to_string(), "a".to_string())],
            value: 0.0,
        }
    );
}

#[test]
fn metrics_histogram_cumulative_buckets_sum_count() {
    let registry = MetricsRegistry::new();
    registry
        .register_histogram("latency_seconds", None, Some(&[0.25, 0.5]))
        .unwrap();
    for value in [0.125, 0.25, 0.375, 2.0] {
        registry.observe("latency_seconds", value, &[]).unwrap();
    }
    let snapshot = registry.snapshot();
    assert_eq!(snapshot[0].metric_type, MetricType::Histogram);
    assert_eq!(
        snapshot[0].series,
        vec![SeriesSnapshot::Histogram {
            labels: vec![],
            buckets: vec![
                BucketSnapshot {
                    le: BucketBound::Finite(0.25),
                    count: 2
                },
                BucketSnapshot {
                    le: BucketBound::Finite(0.5),
                    count: 3
                },
                BucketSnapshot {
                    le: BucketBound::PositiveInfinity,
                    count: 4
                },
            ],
            sum: 2.75,
            count: 4,
        }]
    );
}

#[test]
fn metrics_auto_register_then_explicit_help_once_and_conflicts() {
    let registry = MetricsRegistry::new();
    registry.increment("jobs_total", 1.0, &[]).unwrap(); // auto-register, no help
    registry
        .register_counter("jobs_total", Some("Jobs done."))
        .unwrap(); // help set once
    registry
        .register_counter("jobs_total", Some("Jobs done."))
        .unwrap(); // identical: no-op
    registry.register_counter("jobs_total", None).unwrap(); // no help given: kept
    assert_eq!(registry.snapshot()[0].help.as_deref(), Some("Jobs done."));
    let conflict = "Invalid metric: \"name\" must be a name not already registered \
                    with a different type, help, or buckets.";
    assert_invalid(
        &registry
            .register_counter("jobs_total", Some("Other."))
            .unwrap_err(),
        ErrorCode::MetricInvalid,
        conflict,
        "name",
    );
    assert_invalid(
        &registry.register_gauge("jobs_total", None).unwrap_err(),
        ErrorCode::MetricInvalid,
        conflict,
        "name",
    );
    assert_invalid(
        &registry.set_gauge("jobs_total", 1.0, &[]).unwrap_err(),
        ErrorCode::MetricInvalid,
        conflict,
        "name",
    );
    // Histogram: auto-registered default buckets conflict with explicit others.
    registry.observe("dur", 0.1, &[]).unwrap();
    registry
        .register_histogram("dur", Some("Duration."), None)
        .unwrap();
    assert_invalid(
        &registry
            .register_histogram("dur", None, Some(&[1.0]))
            .unwrap_err(),
        ErrorCode::MetricInvalid,
        conflict,
        "name",
    );
    registry
        .register_histogram("dur", None, Some(&kian_core::DEFAULT_HISTOGRAM_BUCKETS))
        .unwrap(); // identical buckets: no-op
                   // Explicit custom buckets, then re-register identical / different.
    registry
        .register_histogram("size", None, Some(&[1.0, 2.0]))
        .unwrap();
    registry
        .register_histogram("size", None, Some(&[1.0, 2.0]))
        .unwrap();
    assert_invalid(
        &registry
            .register_histogram("size", None, Some(&[1.0, 3.0]))
            .unwrap_err(),
        ErrorCode::MetricInvalid,
        conflict,
        "name",
    );
    assert_invalid(
        &registry.increment("size", 1.0, &[]).unwrap_err(),
        ErrorCode::MetricInvalid,
        conflict,
        "name",
    );
}

#[test]
fn metrics_invalid_name_labels_amount_value_buckets_help() {
    let registry = MetricsRegistry::new();
    let name_msg =
        "Invalid metric: \"name\" must be a metric name matching ^[a-zA-Z_:][a-zA-Z0-9_:]{0,127}$.";
    for bad in ["", "1abc", "a-b", "a.b", &"a".repeat(129)] {
        assert_invalid(
            &registry.increment(bad, 1.0, &[]).unwrap_err(),
            ErrorCode::MetricInvalid,
            name_msg,
            "name",
        );
    }
    registry.increment("_ok:name9", 1.0, &[]).unwrap();
    registry.increment(&"a".repeat(128), 1.0, &[]).unwrap();

    let labels_msg = "Invalid metric: \"labels\" must be at most 10 labels with names \
                      matching ^[a-zA-Z_:][a-zA-Z0-9_:]{0,127}$ and string values up \
                      to 256 characters without control characters.";
    let eleven: Vec<(&str, &str)> = (0..11)
        .map(|i| {
            (
                ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k"][i],
                "v",
            )
        })
        .collect();
    for labels in [
        eleven.as_slice(),
        &[("bad-name", "v")],
        &[("ok", &"v".repeat(257))],
        &[("ok", "a\u{1}b")],
        &[("dup", "1"), ("dup", "2")],
    ] {
        assert_invalid(
            &registry.increment("m", 1.0, labels).unwrap_err(),
            ErrorCode::MetricInvalid,
            labels_msg,
            "labels",
        );
    }
    registry
        .increment("m", 1.0, &[("ok", &"v".repeat(256))])
        .unwrap();

    assert_invalid(
        &registry.increment("m", -1.0, &[]).unwrap_err(),
        ErrorCode::MetricInvalid,
        "Invalid metric: \"amount\" must be a finite number greater than or equal to 0.",
        "amount",
    );
    assert_eq!(
        registry
            .increment("m", f64::NAN, &[])
            .unwrap_err()
            .detail("key"),
        Some("amount")
    );
    assert_eq!(
        registry
            .increment("m", f64::INFINITY, &[])
            .unwrap_err()
            .detail("key"),
        Some("amount")
    );
    assert_invalid(
        &registry.set_gauge("g", f64::NAN, &[]).unwrap_err(),
        ErrorCode::MetricInvalid,
        "Invalid metric: \"value\" must be a finite number.",
        "value",
    );
    assert_invalid(
        &registry.add_gauge("g", f64::INFINITY, &[]).unwrap_err(),
        ErrorCode::MetricInvalid,
        "Invalid metric: \"amount\" must be a finite number.",
        "amount",
    );
    assert_invalid(
        &registry.observe("h", -0.5, &[]).unwrap_err(),
        ErrorCode::MetricInvalid,
        "Invalid metric: \"value\" must be a finite number greater than or equal to 0.",
        "value",
    );

    let buckets_msg = "Invalid metric: \"buckets\" must be 1 to 64 strictly increasing \
                       finite numbers greater than 0.";
    for buckets in [
        &[][..],
        &[0.0][..],
        &[-1.0][..],
        &[1.0, 1.0][..],
        &[2.0, 1.0][..],
        &[f64::NAN][..],
        &[f64::INFINITY][..],
    ] {
        assert_invalid(
            &registry
                .register_histogram("h2", None, Some(buckets))
                .unwrap_err(),
            ErrorCode::MetricInvalid,
            buckets_msg,
            "buckets",
        );
    }
    let sixty_five: Vec<f64> = (1..=65).map(|i| i as f64).collect();
    assert_eq!(
        registry
            .register_histogram("h2", None, Some(&sixty_five))
            .unwrap_err()
            .detail("key"),
        Some("buckets")
    );

    let help_msg = "Invalid metric: \"help\" must be a string of at most 256 characters \
                    without control characters.";
    assert_invalid(
        &registry
            .register_counter("c", Some(&"h".repeat(257)))
            .unwrap_err(),
        ErrorCode::MetricInvalid,
        help_msg,
        "help",
    );
    assert_invalid(
        &registry
            .register_counter("c", Some("line\nbreak"))
            .unwrap_err(),
        ErrorCode::MetricInvalid,
        help_msg,
        "help",
    );
    registry
        .register_counter("c", Some(&"h".repeat(256)))
        .unwrap();
}

#[test]
fn metrics_snapshot_sorting_by_name_and_labels() {
    let registry = MetricsRegistry::new();
    registry.increment("zeta", 1.0, &[("b", "2")]).unwrap();
    registry.increment("alpha", 1.0, &[("b", "2")]).unwrap();
    registry.increment("alpha", 1.0, &[("a", "1")]).unwrap();
    registry.increment("alpha", 1.0, &[]).unwrap();
    let snapshot = registry.snapshot();
    let names: Vec<&str> = snapshot.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, vec!["alpha", "zeta"]);
    let label_sets: Vec<Vec<(String, String)>> = snapshot[0]
        .series
        .iter()
        .map(|s| match s {
            SeriesSnapshot::Value { labels, .. } => labels.clone(),
            _ => panic!("value series"),
        })
        .collect();
    assert_eq!(
        label_sets,
        vec![
            vec![],
            vec![("a".to_string(), "1".to_string())],
            vec![("b".to_string(), "2".to_string())],
        ]
    );
}

#[test]
fn metrics_prometheus_exact_text() {
    let registry = MetricsRegistry::new();
    assert_eq!(registry.prometheus(), "");
    registry
        .register_counter("requests_total", Some("Total \\ requests."))
        .unwrap();
    registry.increment("requests_total", 3.0, &[]).unwrap();
    registry
        .increment(
            "requests_total",
            1.0,
            &[("method", "GET"), ("status", "200")],
        )
        .unwrap();
    registry
        .set_gauge("temperature", -2.5, &[("room", "a\"b\\c")])
        .unwrap();
    registry.set_gauge("zero_gauge", -0.0, &[]).unwrap();
    registry
        .register_histogram("latency_seconds", Some("Latency."), Some(&[0.25, 0.5]))
        .unwrap();
    for value in [0.125, 0.375, 2.0] {
        registry
            .observe("latency_seconds", value, &[("path", "/x")])
            .unwrap();
    }
    let expected = "\
# HELP latency_seconds Latency.
# TYPE latency_seconds histogram
latency_seconds_bucket{le=\"0.25\",path=\"/x\"} 1
latency_seconds_bucket{le=\"0.5\",path=\"/x\"} 2
latency_seconds_bucket{le=\"+Inf\",path=\"/x\"} 3
latency_seconds_sum{path=\"/x\"} 2.5
latency_seconds_count{path=\"/x\"} 3
# HELP requests_total Total \\\\ requests.
# TYPE requests_total counter
requests_total 3
requests_total{method=\"GET\",status=\"200\"} 1
# TYPE temperature gauge
temperature{room=\"a\\\"b\\\\c\"} -2.5
# TYPE zero_gauge gauge
zero_gauge 0
";
    assert_eq!(registry.prometheus(), expected);
}

#[test]
fn metrics_reset_and_clear() {
    let registry = MetricsRegistry::new();
    registry.register_counter("c", Some("See.")).unwrap();
    registry.increment("c", 5.0, &[("a", "1")]).unwrap();
    registry.observe("h", 0.3, &[]).unwrap();
    registry.reset();
    let snapshot = registry.snapshot();
    assert_eq!(snapshot.len(), 2); // registrations kept
    assert_eq!(
        snapshot[0].series,
        vec![SeriesSnapshot::Value {
            labels: vec![("a".to_string(), "1".to_string())],
            value: 0.0,
        }]
    );
    match &snapshot[1].series[0] {
        SeriesSnapshot::Histogram {
            buckets,
            sum,
            count,
            ..
        } => {
            assert!(buckets.iter().all(|b| b.count == 0));
            assert_eq!(*sum, 0.0);
            assert_eq!(*count, 0);
        }
        other => panic!("histogram series, got {other:?}"),
    }
    registry.increment("c", 1.0, &[("a", "1")]).unwrap();
    registry.clear();
    assert!(registry.snapshot().is_empty());
    assert_eq!(registry.prometheus(), "");
    // After clear, the name can be re-registered as another type.
    registry.register_gauge("c", None).unwrap();
}

#[test]
fn metrics_middleware_records_success_and_thrown_error() {
    let registry = Arc::new(MetricsRegistry::new());
    let mw = metrics_middleware(Arc::clone(&registry));
    let request = Request::new(Method::Post, "/submit");
    let response = mw(&request, &|| Ok(Response::new(201, "created"))).unwrap();
    assert_eq!(response.status, 201);
    let err = mw(&request, &|| {
        Err(KianError::new(ErrorCode::AuthForbidden, "No."))
    })
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::AuthForbidden); // rethrown unchanged
    assert_eq!(err.message, "No.");
    let err = mw(&request, &|| {
        Err(KianError::new(ErrorCode::HandlerError, "boom"))
    })
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::HandlerError);

    let snapshot = registry.snapshot();
    let counter = snapshot
        .iter()
        .find(|m| m.name == "http_requests_total")
        .unwrap();
    assert_eq!(counter.metric_type, MetricType::Counter);
    let series: Vec<(String, f64)> = counter
        .series
        .iter()
        .map(|s| match s {
            SeriesSnapshot::Value { labels, value } => (
                labels
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(","),
                *value,
            ),
            _ => panic!("value series"),
        })
        .collect();
    assert_eq!(
        series,
        vec![
            ("method=POST,status=201".to_string(), 1.0),
            ("method=POST,status=403".to_string(), 1.0),
            ("method=POST,status=500".to_string(), 1.0),
        ]
    );
    let histogram = snapshot
        .iter()
        .find(|m| m.name == "http_request_duration_seconds")
        .unwrap();
    match &histogram.series[0] {
        SeriesSnapshot::Histogram { labels, count, .. } => {
            assert_eq!(labels, &vec![("method".to_string(), "POST".to_string())]);
            assert_eq!(*count, 3);
        }
        other => panic!("histogram series, got {other:?}"),
    }
}

#[test]
fn metrics_middleware_registration_conflict_propagates() {
    let registry = Arc::new(MetricsRegistry::new());
    registry
        .register_gauge("http_requests_total", None)
        .unwrap();
    let mw = metrics_middleware(Arc::clone(&registry));
    let request = Request::new(Method::Get, "/x");
    let err = mw(&request, &|| Ok(Response::new(200, "ok"))).unwrap_err();
    assert_eq!(err.code, ErrorCode::MetricInvalid);
    assert_eq!(err.detail("key"), Some("name"));
}

#[test]
fn slice13_capabilities_and_error_statuses() {
    let tail = &BUILTIN_CAPABILITIES[BUILTIN_CAPABILITIES.len() - 8..BUILTIN_CAPABILITIES.len() - 3];
    assert_eq!(
        tail,
        [
            "cache.memory",
            "rate.limit",
            "events.bus",
            "metrics.registry",
            "openapi.document"
        ]
    );
    assert!(builtin_registry().has("events.bus"));
    assert!(builtin_registry().has("metrics.registry"));
    assert_eq!(error_status(ErrorCode::EventInvalid), 400);
    assert_eq!(error_status(ErrorCode::MetricInvalid), 400);
    assert_eq!(ErrorCode::EventInvalid.as_str(), "event.invalid");
    assert_eq!(ErrorCode::MetricInvalid.as_str(), "metric.invalid");
}
