//! Slices 17-19 vectors: SSE encode/parse/hub, HTTP client retry,
//! static files. Vectors mirror the TS suite; encoded strings,
//! headers and error messages are exact.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kian_core::{
    builtin_registry, content_type_for, encode_sse_comment, encode_sse_event, error_status,
    parse_retry_after, parse_sse, retry_delay_ms, serve_static, should_retry_status, ClientRequest,
    ClientResponse, ErrorCode, HttpClient, HttpClientOptions, KianError, Method, Request, Response,
    Router, SseEvent, SseEventInput, SseHub, SseHubOptions, StaticOptions, BUILTIN_CAPABILITIES,
};

fn assert_error(err: &KianError, code: ErrorCode, message: &str) {
    assert_eq!(err.code, code, "{err:?}");
    assert_eq!(err.message, message, "{err:?}");
}

fn headers_of(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

// ---------------------------------------------------------------------
// Slice 17: SSE encode / comment / parse
// ---------------------------------------------------------------------

#[test]
fn sse_encode_exact_strings() {
    assert_eq!(
        encode_sse_event(&SseEventInput::new("hello")).unwrap(),
        "data: hello\n\n"
    );
    assert_eq!(
        encode_sse_event(&SseEventInput::new("")).unwrap(),
        "data: \n\n"
    );
    assert_eq!(
        encode_sse_event(&SseEventInput::new("a\nb\r\nc\rd")).unwrap(),
        "data: a\ndata: b\ndata: c\ndata: d\n\n"
    );
    assert_eq!(
        encode_sse_event(&SseEventInput::new("trailing\n")).unwrap(),
        "data: trailing\ndata: \n\n"
    );
    let full = SseEventInput {
        data: "x".to_string(),
        event: Some("update".to_string()),
        id: Some("42".to_string()),
        retry_ms: Some(1500),
    };
    assert_eq!(
        encode_sse_event(&full).unwrap(),
        "event: update\nid: 42\nretry: 1500\ndata: x\n\n"
    );
    // Empty id is allowed; retry 0 is allowed.
    let empty_id = SseEventInput {
        id: Some(String::new()),
        retry_ms: Some(0),
        ..SseEventInput::new("x")
    };
    assert_eq!(
        encode_sse_event(&empty_id).unwrap(),
        "id: \nretry: 0\ndata: x\n\n"
    );
}

#[test]
fn sse_encode_invalid_inputs() {
    for event in ["", "a\nb", "a\rb", "a\0b"] {
        let input = SseEventInput {
            event: Some(event.to_string()),
            ..SseEventInput::new("x")
        };
        assert_error(
            &encode_sse_event(&input).unwrap_err(),
            ErrorCode::SseInvalid,
            "SSE event name must not be empty or contain line breaks or NUL.",
        );
    }
    for id in ["a\nb", "a\rb", "a\0b"] {
        let input = SseEventInput {
            id: Some(id.to_string()),
            ..SseEventInput::new("x")
        };
        assert_error(
            &encode_sse_event(&input).unwrap_err(),
            ErrorCode::SseInvalid,
            "SSE id must not contain line breaks or NUL.",
        );
    }
    for retry_ms in [-1, 2_147_483_648] {
        let input = SseEventInput {
            retry_ms: Some(retry_ms),
            ..SseEventInput::new("x")
        };
        assert_error(
            &encode_sse_event(&input).unwrap_err(),
            ErrorCode::SseInvalid,
            "SSE retry must be an integer between 0 and 2147483647.",
        );
    }
}

#[test]
fn sse_encode_comment_exact() {
    assert_eq!(encode_sse_comment(""), ": \n\n");
    assert_eq!(encode_sse_comment("ping"), ": ping\n\n");
    assert_eq!(encode_sse_comment("a\nb\r\nc"), ": a\n: b\n: c\n\n");
}

#[test]
fn sse_parse_basic_and_multiline() {
    assert_eq!(
        parse_sse("data: hello\n\n"),
        [SseEvent {
            data: "hello".to_string(),
            event: "message".to_string(),
            id: None,
            retry_ms: None,
        }]
    );
    let events = parse_sse("event: update\nid: 7\nretry: 250\ndata: a\ndata: b\n\n");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data, "a\nb");
    assert_eq!(events[0].event, "update");
    assert_eq!(events[0].id.as_deref(), Some("7"));
    assert_eq!(events[0].retry_ms, Some(250));
    // No space after the colon, bare field, extra leading spaces.
    let events = parse_sse("data:x\ndata\ndata:  y\n\n");
    assert_eq!(events[0].data, "x\n\n y");
    // An explicitly empty event name still defaults to "message".
    assert_eq!(parse_sse("event:\ndata: x\n\n")[0].event, "message");
}

#[test]
fn sse_parse_comments_unknown_fields_and_bom() {
    let events = parse_sse("\u{feff}: comment\nfoo: bar\ndata: x\n\n");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data, "x");
    assert_eq!(events[0].event, "message");
}

#[test]
fn sse_parse_id_persists_retry_does_not() {
    let events = parse_sse("id: 1\nretry: 100\ndata: a\n\ndata: b\n\nid: 2\ndata: c\n\n");
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].id.as_deref(), Some("1"));
    assert_eq!(events[0].retry_ms, Some(100));
    assert_eq!(events[1].id.as_deref(), Some("1"));
    assert_eq!(events[1].retry_ms, None);
    assert_eq!(events[2].id.as_deref(), Some("2"));
    // An id containing NUL is ignored; the last id stands.
    let events = parse_sse("id: 1\ndata: a\n\nid: x\0y\ndata: b\n\n");
    assert_eq!(events[1].id.as_deref(), Some("1"));
    // Invalid retry values are ignored.
    let events = parse_sse("retry: soon\ndata: a\n\nretry: -5\ndata: b\n\n");
    assert_eq!(events[0].retry_ms, None);
    assert_eq!(events[1].retry_ms, None);
}

#[test]
fn sse_parse_no_data_block_and_incomplete_tail() {
    // No-data block dispatches nothing but still updates the last id;
    // its event name and retry are dropped.
    let events = parse_sse("event: ghost\nid: 9\nretry: 5\n\ndata: real\n\n");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event, "message");
    assert_eq!(events[0].id.as_deref(), Some("9"));
    assert_eq!(events[0].retry_ms, None);
    // Trailing incomplete blocks are discarded, with or without a
    // final line break.
    assert_eq!(parse_sse("data: x\n\ndata: y").len(), 1);
    assert_eq!(parse_sse("data: x\n\ndata: y\n").len(), 1);
    assert!(parse_sse("data: x").is_empty());
    assert!(parse_sse("").is_empty());
}

#[test]
fn sse_parse_crlf_and_cr_line_endings() {
    let events = parse_sse("data: a\r\n\r\ndata: b\r\rdata: c\n\n");
    let datas: Vec<&str> = events.iter().map(|event| event.data.as_str()).collect();
    assert_eq!(datas, ["a", "b", "c"]);
}

// ---------------------------------------------------------------------
// Slice 17: SseHub
// ---------------------------------------------------------------------

#[test]
fn sse_hub_publish_subscribe_replay() {
    let hub = SseHub::new(SseHubOptions::new()).unwrap();
    assert_eq!(hub.publish(&SseEventInput::new("a")).unwrap(), 1);
    assert_eq!(
        hub.publish(&SseEventInput {
            event: Some("update".to_string()),
            id: Some("ignored".to_string()),
            ..SseEventInput::new("b")
        })
        .unwrap(),
        2
    );
    assert_eq!(hub.buffered_count(), 2);
    // Replay from 0 delivers the whole buffer, hub ids win.
    let (_id, receiver) = hub.subscribe(Some(0)).unwrap();
    assert_eq!(receiver.recv().unwrap(), "id: 1\ndata: a\n\n");
    assert_eq!(
        receiver.recv().unwrap(),
        "event: update\nid: 2\ndata: b\n\n"
    );
    // Replay after 1 delivers only seq 2; None is live-only.
    let (_id, receiver) = hub.subscribe(Some(1)).unwrap();
    assert_eq!(
        receiver.recv().unwrap(),
        "event: update\nid: 2\ndata: b\n\n"
    );
    assert!(receiver.try_recv().is_err());
    let (_id, live) = hub.subscribe(None).unwrap();
    assert!(live.try_recv().is_err());
    assert_eq!(hub.subscriber_count(), 3);
    // Live delivery reaches every subscriber.
    assert_eq!(hub.publish(&SseEventInput::new("c")).unwrap(), 3);
    assert_eq!(live.recv().unwrap(), "id: 3\ndata: c\n\n");
}

#[test]
fn sse_hub_eviction_and_no_buffering() {
    let hub = SseHub::new(SseHubOptions { replay_limit: 2 }).unwrap();
    for data in ["a", "b", "c"] {
        hub.publish(&SseEventInput::new(data)).unwrap();
    }
    assert_eq!(hub.buffered_count(), 2);
    let (_id, receiver) = hub.subscribe(Some(0)).unwrap();
    assert_eq!(receiver.recv().unwrap(), "id: 2\ndata: b\n\n");
    assert_eq!(receiver.recv().unwrap(), "id: 3\ndata: c\n\n");
    assert!(receiver.try_recv().is_err());

    let hub = SseHub::new(SseHubOptions { replay_limit: 0 }).unwrap();
    hub.publish(&SseEventInput::new("a")).unwrap();
    assert_eq!(hub.buffered_count(), 0);
    let (_id, receiver) = hub.subscribe(Some(0)).unwrap();
    assert!(receiver.try_recv().is_err());
}

#[test]
fn sse_hub_unsubscribe_close_and_failed_publish() {
    let hub = SseHub::new(SseHubOptions::new()).unwrap();
    let (id, receiver) = hub.subscribe(None).unwrap();
    assert!(hub.unsubscribe(id));
    assert!(!hub.unsubscribe(id));
    assert_eq!(hub.subscriber_count(), 0);
    hub.publish(&SseEventInput::new("a")).unwrap();
    assert!(receiver.try_recv().is_err());

    // A failed publish consumes no sequence number.
    let bad = SseEventInput {
        event: Some(String::new()),
        ..SseEventInput::new("x")
    };
    assert!(hub.publish(&bad).is_err());
    assert_eq!(hub.publish(&SseEventInput::new("b")).unwrap(), 2);

    // A dropped receiver is pruned on the next publish.
    let (_id, dropped) = hub.subscribe(None).unwrap();
    drop(dropped);
    assert_eq!(hub.subscriber_count(), 1);
    hub.publish(&SseEventInput::new("c")).unwrap();
    assert_eq!(hub.subscriber_count(), 0);

    hub.close();
    hub.close();
    assert_eq!(hub.subscriber_count(), 0);
    assert_eq!(hub.buffered_count(), 0);
    assert_error(
        &hub.publish(&SseEventInput::new("x")).unwrap_err(),
        ErrorCode::SseInvalid,
        "SSE hub is closed.",
    );
    assert_error(
        &hub.subscribe(None).unwrap_err(),
        ErrorCode::SseInvalid,
        "SSE hub is closed.",
    );
}

#[test]
fn sse_hub_invalid_replay_limit() {
    for replay_limit in [-1, 100_001] {
        assert_error(
            &SseHub::new(SseHubOptions { replay_limit }).unwrap_err(),
            ErrorCode::SseInvalid,
            "SSE replayLimit must be an integer between 0 and 100000.",
        );
    }
    assert!(SseHub::new(SseHubOptions {
        replay_limit: 100_000
    })
    .is_ok());
}

// ---------------------------------------------------------------------
// Slice 18: retry primitives
// ---------------------------------------------------------------------

#[test]
fn client_retry_delay_table_and_invalids() {
    assert_eq!(retry_delay_ms(1, 100, 5000).unwrap(), 100);
    assert_eq!(retry_delay_ms(2, 100, 5000).unwrap(), 200);
    assert_eq!(retry_delay_ms(3, 100, 5000).unwrap(), 400);
    assert_eq!(retry_delay_ms(10, 100, 5000).unwrap(), 5000);
    assert_eq!(retry_delay_ms(1, 0, 5000).unwrap(), 0);
    assert_eq!(
        retry_delay_ms(100, 2_147_483_647, 2_147_483_647).unwrap(),
        2_147_483_647
    );
    assert_error(
        &retry_delay_ms(0, 100, 5000).unwrap_err(),
        ErrorCode::ClientInvalid,
        "Retry attempt must be an integer greater than or equal to 1.",
    );
    for (base, max) in [(-1, 5000), (100, -1), (2_147_483_648, 5000)] {
        assert_error(
            &retry_delay_ms(1, base, max).unwrap_err(),
            ErrorCode::ClientInvalid,
            "Retry delays must be integers between 0 and 2147483647.",
        );
    }
}

#[test]
fn client_should_retry_status_table() {
    for status in [408, 425, 429, 500, 502, 503, 504] {
        assert!(should_retry_status(status), "{status}");
    }
    for status in [200, 301, 400, 401, 403, 404, 409, 422, 501] {
        assert!(!should_retry_status(status), "{status}");
    }
}

#[test]
fn client_parse_retry_after() {
    assert_eq!(parse_retry_after("2", 0), Some(2000));
    assert_eq!(parse_retry_after(" 0\t", 0), Some(0));
    assert_eq!(parse_retry_after("9999999999", 0), Some(2_147_483_647));
    // Wed, 21 Oct 2015 07:28:00 GMT = 1445412480000 ms.
    assert_eq!(
        parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT", 1_445_412_479_000),
        Some(1000)
    );
    assert_eq!(
        parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT", 1_445_412_481_000),
        Some(0)
    );
    for value in [
        "",
        "soon",
        "-5",
        "1.5",
        "Wed, 21 Oct 2015",
        "Thu, 21 Oct 2015 07:28:00 GMT",
    ] {
        assert_eq!(parse_retry_after(value, 0), None, "{value:?}");
    }
}

// ---------------------------------------------------------------------
// Slice 18: HttpClient with injected transport
// ---------------------------------------------------------------------

fn fast_options() -> HttpClientOptions {
    HttpClientOptions {
        base_delay_ms: 1,
        max_delay_ms: 2,
        ..HttpClientOptions::new()
    }
}

#[test]
fn client_retries_retryable_status_then_succeeds() {
    let calls = Arc::new(Mutex::new(0));
    let seen = Arc::clone(&calls);
    let client = HttpClient::with_transport(fast_options(), move |_request| {
        let mut count = seen.lock().unwrap();
        *count += 1;
        if *count < 3 {
            Ok(ClientResponse::new(503, "busy"))
        } else {
            Ok(ClientResponse::new(200, "ok"))
        }
    })
    .unwrap();
    let response = client.get("http://example.test/x", &[]).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, "ok");
    assert_eq!(response.attempts, 3);
}

#[test]
fn client_exhausted_status_returns_response() {
    let client = HttpClient::with_transport(fast_options(), |_request| {
        Ok(ClientResponse::new(503, "busy"))
    })
    .unwrap();
    let response = client.get("http://example.test/x", &[]).unwrap();
    assert_eq!(response.status, 503);
    assert_eq!(response.attempts, 3);
    // Non-retryable status returns immediately.
    let client = HttpClient::with_transport(fast_options(), |_request| {
        Ok(ClientResponse::new(404, "nope"))
    })
    .unwrap();
    let response = client.get("http://example.test/x", &[]).unwrap();
    assert_eq!(response.status, 404);
    assert_eq!(response.attempts, 1);
}

#[test]
fn client_post_not_retried_unless_opted_in() {
    let calls = Arc::new(Mutex::new(0));
    let seen = Arc::clone(&calls);
    let client = HttpClient::with_transport(fast_options(), move |_request| {
        *seen.lock().unwrap() += 1;
        Ok(ClientResponse::new(503, "busy"))
    })
    .unwrap();
    let response = client.post("http://example.test/x", "body", &[]).unwrap();
    assert_eq!(response.attempts, 1);
    assert_eq!(*calls.lock().unwrap(), 1);

    let options = HttpClientOptions {
        retry_non_idempotent: true,
        ..fast_options()
    };
    let client =
        HttpClient::with_transport(options, |_request| Ok(ClientResponse::new(503, "busy")))
            .unwrap();
    let response = client.post("http://example.test/x", "body", &[]).unwrap();
    assert_eq!(response.attempts, 3);
}

#[test]
fn client_exhausted_network_and_timeout_errors() {
    let client = HttpClient::with_transport(fast_options(), |_request| {
        Err(KianError::new(ErrorCode::HandlerError, "boom"))
    })
    .unwrap();
    let err = client.get("http://example.test/x", &[]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::ClientFailed,
        "HTTP request failed after 3 attempt(s).",
    );
    assert_eq!(err.detail("attempts"), Some("3"));

    let client = HttpClient::with_transport(fast_options(), |_request| {
        Err(KianError::new(ErrorCode::ClientTimeout, "slow"))
    })
    .unwrap();
    let err = client.get("http://example.test/x", &[]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::ClientTimeout,
        "HTTP request timed out after 3 attempt(s).",
    );
    assert_eq!(err.detail("attempts"), Some("3"));

    // POST transport failure: one attempt, still wrapped.
    let client = HttpClient::with_transport(fast_options(), |_request| {
        Err(KianError::new(ErrorCode::HandlerError, "boom"))
    })
    .unwrap();
    let err = client
        .post("http://example.test/x", "body", &[])
        .unwrap_err();
    assert_error(
        &err,
        ErrorCode::ClientFailed,
        "HTTP request failed after 1 attempt(s).",
    );
}

#[test]
fn client_retry_after_honored_and_capped() {
    let calls = Arc::new(Mutex::new(0));
    let seen = Arc::clone(&calls);
    let options = HttpClientOptions {
        base_delay_ms: 1,
        max_delay_ms: 1000,
        ..HttpClientOptions::new()
    };
    let client = HttpClient::with_transport(options, move |_request| {
        let mut count = seen.lock().unwrap();
        *count += 1;
        if *count == 1 {
            let mut response = ClientResponse::new(503, "busy");
            response.headers = headers_of(&[("Retry-After", "1")]);
            Ok(response)
        } else {
            Ok(ClientResponse::new(200, "ok"))
        }
    })
    .unwrap();
    let started = Instant::now();
    let response = client.get("http://example.test/x", &[]).unwrap();
    assert_eq!(response.attempts, 2);
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "elapsed {:?}",
        started.elapsed()
    );
}

#[test]
fn client_header_merge_base_url_and_response_normalization() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&captured);
    let options = HttpClientOptions {
        base_url: Some("http://example.test/api/".to_string()),
        headers: headers_of(&[("X-Token", "default"), ("Accept", "text/plain")]),
        ..fast_options()
    };
    let client = HttpClient::with_transport(options, move |request: &ClientRequest| {
        seen.lock().unwrap().push(request.clone());
        let mut response = ClientResponse::new(200, "ok");
        response.headers =
            headers_of(&[("X-A", "1"), ("x-a", "2"), ("Content-Type", "text/plain")]);
        Ok(response)
    })
    .unwrap();
    let response = client
        .get("users?active=1", &headers_of(&[("x-token", "request")]))
        .unwrap();
    let requests = captured.lock().unwrap();
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].url, "http://example.test/api/users?active=1");
    assert_eq!(
        requests[0].headers,
        headers_of(&[("x-token", "request"), ("accept", "text/plain")])
    );
    assert_eq!(
        response.headers,
        headers_of(&[("x-a", "1, 2"), ("content-type", "text/plain")])
    );
    drop(requests);
    // Absolute path replaces the base path; absolute URL wins outright.
    client.get("/health", &[]).unwrap();
    client.get("http://other.test/x", &[]).unwrap();
    let requests = captured.lock().unwrap();
    assert_eq!(requests[1].url, "http://example.test/health");
    assert_eq!(requests[2].url, "http://other.test/x");
}

#[test]
fn client_validation_errors() {
    for (options, message) in [
        (
            HttpClientOptions {
                timeout_ms: 0,
                ..HttpClientOptions::new()
            },
            "Client timeoutMs must be an integer between 1 and 2147483647.",
        ),
        (
            HttpClientOptions {
                max_retries: 11,
                ..HttpClientOptions::new()
            },
            "Client maxRetries must be an integer between 0 and 10.",
        ),
        (
            HttpClientOptions {
                base_delay_ms: -1,
                ..HttpClientOptions::new()
            },
            "Retry delays must be integers between 0 and 2147483647.",
        ),
        (
            HttpClientOptions {
                base_url: Some("example.test/api".to_string()),
                ..HttpClientOptions::new()
            },
            "Client baseUrl must be an absolute http or https URL.",
        ),
        (
            HttpClientOptions {
                headers: headers_of(&[("bad name", "x")]),
                ..HttpClientOptions::new()
            },
            "Client headers must have token names and values without line breaks or NUL.",
        ),
        (
            HttpClientOptions {
                headers: headers_of(&[("x-a", "a\r\nb")]),
                ..HttpClientOptions::new()
            },
            "Client headers must have token names and values without line breaks or NUL.",
        ),
    ] {
        assert_error(
            &HttpClient::new(options).unwrap_err(),
            ErrorCode::ClientInvalid,
            message,
        );
    }

    let client = HttpClient::with_transport(fast_options(), |_request| {
        Ok(ClientResponse::new(200, "ok"))
    })
    .unwrap();
    assert_error(
        &client.get("/relative", &[]).unwrap_err(),
        ErrorCode::ClientInvalid,
        "Client request needs an absolute URL or a baseUrl.",
    );
    assert_error(
        &client.get("ftp://example.test/x", &[]).unwrap_err(),
        ErrorCode::ClientInvalid,
        "Client URL must use http or https.",
    );
    let bad_method = ClientRequest {
        method: "GE T".to_string(),
        ..ClientRequest::new("http://example.test/x")
    };
    assert_error(
        &client.request(&bad_method).unwrap_err(),
        ErrorCode::ClientInvalid,
        "Client method must be an HTTP token.",
    );
    let get_body = ClientRequest {
        body: Some("nope".to_string()),
        ..ClientRequest::new("http://example.test/x")
    };
    assert_error(
        &client.request(&get_body).unwrap_err(),
        ErrorCode::ClientInvalid,
        "Client GET and HEAD requests must not have a body.",
    );
    // Method is uppercased before dispatch.
    let lower = ClientRequest {
        method: "get".to_string(),
        ..ClientRequest::new("http://example.test/x")
    };
    assert_eq!(client.request(&lower).unwrap().status, 200);
}

#[test]
fn client_https_default_transport_is_invalid() {
    let client = HttpClient::new(fast_options()).unwrap();
    assert_error(
        &client.get("https://example.test/x", &[]).unwrap_err(),
        ErrorCode::ClientInvalid,
        "HTTPS is not supported in the Rust edition.",
    );
}

// ---------------------------------------------------------------------
// Slice 18: default transport against a real local server
// ---------------------------------------------------------------------

/// Serve `responses` (raw HTTP) one per connection; returns the port
/// and the raw requests received.
fn spawn_server(responses: Vec<String>) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&received);
    std::thread::spawn(move || {
        for response in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut raw = Vec::new();
            let mut chunk = [0u8; 4096];
            // Read the head, then the content-length body.
            let mut body_needed = None;
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => raw.extend_from_slice(&chunk[..read]),
                    Err(_) => break,
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                if let Some(head_end) = text.find("\r\n\r\n") {
                    if body_needed.is_none() {
                        body_needed = Some(
                            text[..head_end]
                                .lines()
                                .find_map(|line| {
                                    let (name, value) = line.split_once(':')?;
                                    name.eq_ignore_ascii_case("content-length")
                                        .then(|| value.trim().parse::<usize>().unwrap_or(0))
                                })
                                .unwrap_or(0),
                        );
                    }
                    if raw.len() >= head_end + 4 + body_needed.unwrap_or(0) {
                        break;
                    }
                }
            }
            sink.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&raw).into_owned());
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, received)
}

#[test]
fn client_real_http_get_post_and_chunked() {
    let (port, received) = spawn_server(vec![
        "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\nx-a: 1\r\nx-a: 2\r\ncontent-length: 5\r\nconnection: close\r\n\r\nhello".to_string(),
        "HTTP/1.1 201 Created\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok".to_string(),
        "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n".to_string(),
    ]);
    let client = HttpClient::new(fast_options()).unwrap();
    let response = client
        .get(&format!("http://127.0.0.1:{port}/hello?x=1"), &[])
        .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, "hello");
    assert_eq!(response.header("x-a"), Some("1, 2"));
    assert_eq!(response.attempts, 1);

    let response = client
        .post(
            &format!("http://127.0.0.1:{port}/echo"),
            "payload",
            &headers_of(&[("content-type", "text/plain")]),
        )
        .unwrap();
    assert_eq!(response.status, 201);

    let response = client
        .get(&format!("http://127.0.0.1:{port}/chunked"), &[])
        .unwrap();
    assert_eq!(response.body, "hello world");

    let requests = received.lock().unwrap();
    assert!(
        requests[0].starts_with("GET /hello?x=1 HTTP/1.1\r\n"),
        "{:?}",
        requests[0]
    );
    assert!(requests[0].contains(&format!("host: 127.0.0.1:{port}\r\n")));
    assert!(
        requests[1].starts_with("POST /echo HTTP/1.1\r\n"),
        "{:?}",
        requests[1]
    );
    assert!(requests[1].contains("content-length: 7\r\n"));
    assert!(requests[1].ends_with("\r\n\r\npayload"));
}

#[test]
fn client_real_http_timeout_and_connection_refused() {
    // Slow server: accepts, waits, then answers past the timeout.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            std::thread::sleep(Duration::from_millis(400));
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok");
        }
    });
    let options = HttpClientOptions {
        timeout_ms: 50,
        max_retries: 0,
        ..fast_options()
    };
    let client = HttpClient::new(options).unwrap();
    let err = client
        .get(&format!("http://127.0.0.1:{port}/slow"), &[])
        .unwrap_err();
    assert_error(
        &err,
        ErrorCode::ClientTimeout,
        "HTTP request timed out after 1 attempt(s).",
    );

    // Nothing listens on a just-closed port.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let options = HttpClientOptions {
        max_retries: 0,
        ..fast_options()
    };
    let client = HttpClient::new(options).unwrap();
    let err = client
        .get(&format!("http://127.0.0.1:{port}/x"), &[])
        .unwrap_err();
    assert_error(
        &err,
        ErrorCode::ClientFailed,
        "HTTP request failed after 1 attempt(s).",
    );
}

// ---------------------------------------------------------------------
// Slice 19: static files
// ---------------------------------------------------------------------

#[test]
fn static_content_types() {
    for (path, expected) in [
        ("index.html", "text/html; charset=utf-8"),
        ("style.CSS", "text/css; charset=utf-8"),
        ("app.js", "text/javascript; charset=utf-8"),
        ("app.mjs", "text/javascript; charset=utf-8"),
        ("data.json", "application/json"),
        ("notes.txt", "text/plain; charset=utf-8"),
        ("readme.md", "text/markdown; charset=utf-8"),
        ("logo.svg", "image/svg+xml"),
        ("photo.png", "image/png"),
        ("photo.jpg", "image/jpeg"),
        ("photo.jpeg", "image/jpeg"),
        ("anim.gif", "image/gif"),
        ("img.webp", "image/webp"),
        ("img.avif", "image/avif"),
        ("favicon.ico", "image/x-icon"),
        ("doc.pdf", "application/pdf"),
        ("mod.wasm", "application/wasm"),
        ("feed.xml", "application/xml"),
        ("rows.csv", "text/csv; charset=utf-8"),
        ("clip.mp4", "video/mp4"),
        ("song.mp3", "audio/mpeg"),
        ("font.woff", "font/woff"),
        ("font.woff2", "font/woff2"),
        ("font.ttf", "font/ttf"),
        ("font.otf", "font/otf"),
        ("archive.zip", "application/octet-stream"),
        ("noextension", "application/octet-stream"),
        ("dir.name/file", "application/octet-stream"),
        ("/a/b/app.min.js", "text/javascript; charset=utf-8"),
    ] {
        assert_eq!(content_type_for(path), expected, "{path}");
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("kian-static-test-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, relative: &str, contents: &[u8]) -> PathBuf {
        let path = self.0.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, contents).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn header<'a>(response: &'a kian_core::StaticResponse, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(seen, _)| seen == name)
        .map(|(_, value)| value.as_str())
}

#[test]
fn static_serve_file_exact_headers_and_etag() {
    let root = TempDir::new();
    root.write("hello.txt", b"hello\n");
    let response = serve_static(&root.0, "/hello.txt", &StaticOptions::new()).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"hello\n");
    assert_eq!(
        header(&response, "content-type"),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(header(&response, "content-length"), Some("6"));
    // FNV-1a 64 of "hello\n", computed independently.
    assert_eq!(header(&response, "etag"), Some("\"a9bc80cca21f28b3-6\""));
    assert_eq!(
        header(&response, "cache-control"),
        Some("public, max-age=0")
    );
    assert_eq!(header(&response, "accept-ranges"), Some("bytes"));
    let last_modified = header(&response, "last-modified").unwrap();
    assert_eq!(last_modified.len(), 29, "{last_modified}");
    assert!(last_modified.ends_with(" GMT"), "{last_modified}");
    // Query string is stripped; max-age is honored.
    let options = StaticOptions {
        max_age_sec: 60,
        ..StaticOptions::new()
    };
    let response = serve_static(&root.0, "/hello.txt?v=2", &options).unwrap();
    assert_eq!(
        header(&response, "cache-control"),
        Some("public, max-age=60")
    );
}

#[test]
fn static_index_and_head() {
    let root = TempDir::new();
    root.write("index.html", b"<h1>hi</h1>\n");
    root.write("docs/index.html", b"docs");
    let response = serve_static(&root.0, "/", &StaticOptions::new()).unwrap();
    assert_eq!(response.body, b"<h1>hi</h1>\n");
    assert_eq!(
        header(&response, "content-type"),
        Some("text/html; charset=utf-8")
    );
    let response = serve_static(&root.0, "/docs", &StaticOptions::new()).unwrap();
    assert_eq!(response.body, b"docs");
    let response = serve_static(&root.0, "/docs/", &StaticOptions::new()).unwrap();
    assert_eq!(response.body, b"docs");
    // Index disabled: directory is not found.
    let options = StaticOptions {
        index: None,
        ..StaticOptions::new()
    };
    let err = serve_static(&root.0, "/", &options).unwrap_err();
    assert_error(&err, ErrorCode::StaticNotFound, "Static file not found.");
    assert_eq!(err.detail("path"), Some("/"));
    // HEAD: same headers, empty body, range ignored.
    let options = StaticOptions {
        method: "head".to_string(),
        headers: headers_of(&[("range", "bytes=0-1")]),
        ..StaticOptions::new()
    };
    let response = serve_static(&root.0, "/index.html", &options).unwrap();
    assert_eq!(response.status, 200);
    assert!(response.body.is_empty());
    assert_eq!(header(&response, "content-length"), Some("12"));
}

#[test]
fn static_not_found_and_invalid_options() {
    let root = TempDir::new();
    root.write("a.txt", b"a");
    let err = serve_static(&root.0, "/missing.txt", &StaticOptions::new()).unwrap_err();
    assert_error(&err, ErrorCode::StaticNotFound, "Static file not found.");
    assert_eq!(err.detail("path"), Some("/missing.txt"));

    let options = StaticOptions {
        max_age_sec: 31_536_001,
        ..StaticOptions::new()
    };
    assert_error(
        &serve_static(&root.0, "/a.txt", &options).unwrap_err(),
        ErrorCode::StaticInvalid,
        "Static maxAgeSec must be an integer between 0 and 31536000.",
    );
    let options = StaticOptions {
        method: "POST".to_string(),
        ..StaticOptions::new()
    };
    assert_error(
        &serve_static(&root.0, "/a.txt", &options).unwrap_err(),
        ErrorCode::StaticInvalid,
        "Static method must be GET or HEAD.",
    );
    assert_error(
        &serve_static(&root.0.join("nope"), "/a.txt", &StaticOptions::new()).unwrap_err(),
        ErrorCode::StaticInvalid,
        "Static root must be an existing directory.",
    );
    assert_error(
        &serve_static(&root.0.join("a.txt"), "/a.txt", &StaticOptions::new()).unwrap_err(),
        ErrorCode::StaticInvalid,
        "Static root must be an existing directory.",
    );
    assert_error(
        &serve_static(&root.0, "a.txt", &StaticOptions::new()).unwrap_err(),
        ErrorCode::StaticInvalid,
        "Static path must start with \"/\".",
    );
    for path in ["/%zz", "/%2", "/%ff%fe"] {
        assert_error(
            &serve_static(&root.0, path, &StaticOptions::new()).unwrap_err(),
            ErrorCode::StaticInvalid,
            "Static path is not valid percent-encoding.",
        );
    }
}

#[test]
fn static_traversal_is_forbidden() {
    let root = TempDir::new();
    root.write("public/a.txt", b"a");
    root.write("secret.txt", b"secret");
    for path in [
        "/../secret.txt",
        "/public/../secret.txt",
        "/%2e%2e/secret.txt",
        "/%2E%2E%2Fsecret.txt",
        "/..\\secret.txt",
        "/%5csecret.txt",
        "/a%00.txt",
    ] {
        let err = serve_static(&root.0, path, &StaticOptions::new()).unwrap_err();
        assert_error(
            &err,
            ErrorCode::StaticForbidden,
            "Static path is forbidden.",
        );
        assert_eq!(err.detail("path"), Some(path), "{path}");
    }
    // Dot and empty segments collapse; percent-decoded names resolve.
    let response = serve_static(&root.0, "/./public//a.txt", &StaticOptions::new()).unwrap();
    assert_eq!(response.body, b"a");
    let response = serve_static(&root.0, "/public/%61.txt", &StaticOptions::new()).unwrap();
    assert_eq!(response.body, b"a");
}

#[cfg(unix)]
#[test]
fn static_symlink_escape_is_forbidden() {
    let root = TempDir::new();
    let outside = TempDir::new();
    outside.write("secret.txt", b"secret");
    root.write("a.txt", b"a");
    std::os::unix::fs::symlink(outside.0.join("secret.txt"), root.0.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(root.0.join("a.txt"), root.0.join("inside.txt")).unwrap();
    let err = serve_static(&root.0, "/link.txt", &StaticOptions::new()).unwrap_err();
    assert_error(
        &err,
        ErrorCode::StaticForbidden,
        "Static path is forbidden.",
    );
    let response = serve_static(&root.0, "/inside.txt", &StaticOptions::new()).unwrap();
    assert_eq!(response.body, b"a");
}

#[test]
fn static_conditional_requests() {
    let root = TempDir::new();
    root.write("hello.txt", b"hello\n");
    let first = serve_static(&root.0, "/hello.txt", &StaticOptions::new()).unwrap();
    let etag = header(&first, "etag").unwrap().to_string();
    let last_modified = header(&first, "last-modified").unwrap().to_string();

    for value in [
        etag.clone(),
        "*".to_string(),
        format!("W/{etag}"),
        format!("\"other-1\", {etag}"),
    ] {
        let options = StaticOptions {
            headers: headers_of(&[("If-None-Match", &value)]),
            ..StaticOptions::new()
        };
        let response = serve_static(&root.0, "/hello.txt", &options).unwrap();
        assert_eq!(response.status, 304, "{value}");
        assert!(response.body.is_empty());
        assert_eq!(header(&response, "etag"), Some(etag.as_str()));
        assert_eq!(
            header(&response, "cache-control"),
            Some("public, max-age=0")
        );
        assert_eq!(
            header(&response, "last-modified"),
            Some(last_modified.as_str())
        );
        assert_eq!(header(&response, "content-length"), None);
    }
    // Non-matching etag serves the file; If-Modified-Since is then
    // ignored even when fresh.
    let options = StaticOptions {
        headers: headers_of(&[
            ("if-none-match", "\"nope-1\""),
            ("if-modified-since", &last_modified),
        ]),
        ..StaticOptions::new()
    };
    assert_eq!(
        serve_static(&root.0, "/hello.txt", &options)
            .unwrap()
            .status,
        200
    );
    // If-Modified-Since at/after mtime: 304. Before: 200. Invalid: 200.
    for (value, expected) in [
        (last_modified.as_str(), 304),
        ("Wed, 21 Oct 2099 07:28:00 GMT", 304),
        ("Wed, 21 Oct 2015 07:28:00 GMT", 200),
        ("not a date", 200),
    ] {
        let options = StaticOptions {
            headers: headers_of(&[("if-modified-since", value)]),
            ..StaticOptions::new()
        };
        let response = serve_static(&root.0, "/hello.txt", &options).unwrap();
        assert_eq!(response.status, expected, "{value}");
    }
    // A 304 wins over a range.
    let options = StaticOptions {
        headers: headers_of(&[("if-none-match", &etag), ("range", "bytes=0-1")]),
        ..StaticOptions::new()
    };
    assert_eq!(
        serve_static(&root.0, "/hello.txt", &options)
            .unwrap()
            .status,
        304
    );
}

#[test]
fn static_ranges() {
    let root = TempDir::new();
    root.write("digits.txt", b"0123456789");
    root.write("empty.txt", b"");
    let serve_range = |path: &str, range: &str| {
        let options = StaticOptions {
            headers: headers_of(&[("range", range)]),
            ..StaticOptions::new()
        };
        serve_static(&root.0, path, &options).unwrap()
    };

    let response = serve_range("/digits.txt", "bytes=2-5");
    assert_eq!(response.status, 206);
    assert_eq!(response.body, b"2345");
    assert_eq!(header(&response, "content-range"), Some("bytes 2-5/10"));
    assert_eq!(header(&response, "content-length"), Some("4"));
    assert_eq!(header(&response, "accept-ranges"), Some("bytes"));

    let response = serve_range("/digits.txt", "bytes=7-");
    assert_eq!(response.body, b"789");
    assert_eq!(header(&response, "content-range"), Some("bytes 7-9/10"));

    let response = serve_range("/digits.txt", "bytes=-3");
    assert_eq!(response.body, b"789");
    assert_eq!(header(&response, "content-range"), Some("bytes 7-9/10"));

    // End and suffix clamp to the file size.
    let response = serve_range("/digits.txt", "bytes=8-99");
    assert_eq!(response.body, b"89");
    assert_eq!(header(&response, "content-range"), Some("bytes 8-9/10"));
    let response = serve_range("/digits.txt", "bytes=-99");
    assert_eq!(response.body, b"0123456789");
    assert_eq!(header(&response, "content-range"), Some("bytes 0-9/10"));

    for range in ["bytes=10-", "bytes=10-20", "bytes=-0", "bytes=5-3"] {
        let response = serve_range("/digits.txt", range);
        assert_eq!(response.status, 416, "{range}");
        assert!(response.body.is_empty());
        assert_eq!(header(&response, "content-range"), Some("bytes */10"));
        assert_eq!(header(&response, "content-length"), Some("0"));
    }
    let response = serve_range("/empty.txt", "bytes=0-");
    assert_eq!(response.status, 416);
    assert_eq!(header(&response, "content-range"), Some("bytes */0"));

    // Malformed and multi-range headers are ignored: full 200.
    for range in [
        "bytes=0-1,3-4",
        "bytes= 0-1",
        "bytes=0 -1",
        "bytes=-",
        "bytes=abc",
        "items=0-1",
        "bytes=1-2-3",
    ] {
        let response = serve_range("/digits.txt", range);
        assert_eq!(response.status, 200, "{range}");
        assert_eq!(response.body, b"0123456789", "{range}");
    }
}

// ---------------------------------------------------------------------
// Router put/delete (slice-16 residual) + capabilities/statuses
// ---------------------------------------------------------------------

#[test]
fn router_put_and_delete_helpers() {
    let mut router = Router::new();
    router
        .put("/items/:id", |request| {
            Ok(Response::new(
                200,
                format!("put {}", request.param("id").unwrap_or("")),
            ))
        })
        .unwrap();
    router
        .delete("/items/:id", |request| {
            Ok(Response::new(
                200,
                format!("delete {}", request.param("id").unwrap_or("")),
            ))
        })
        .unwrap();
    let response = router
        .dispatch(Request::new(Method::Put, "/items/3"))
        .unwrap();
    assert_eq!(response.body, "put 3");
    let response = router
        .dispatch(Request::new(Method::Delete, "/items/3"))
        .unwrap();
    assert_eq!(response.body, "delete 3");
}

#[test]
fn slices_17_19_capabilities_and_error_statuses() {
    assert_eq!(BUILTIN_CAPABILITIES.len(), 17);
    assert_eq!(
        &BUILTIN_CAPABILITIES[BUILTIN_CAPABILITIES.len() - 3..],
        ["realtime.sse", "http.client", "http.static"]
    );
    let registry = builtin_registry();
    for name in ["realtime.sse", "http.client", "http.static"] {
        assert!(registry.has(name), "{name}");
    }
    for (code, status, text) in [
        (ErrorCode::SseInvalid, 400, "sse.invalid"),
        (ErrorCode::ClientInvalid, 400, "client.invalid"),
        (ErrorCode::ClientFailed, 502, "client.failed"),
        (ErrorCode::ClientTimeout, 504, "client.timeout"),
        (ErrorCode::StaticInvalid, 400, "static.invalid"),
        (ErrorCode::StaticNotFound, 404, "static.not_found"),
        (ErrorCode::StaticForbidden, 403, "static.forbidden"),
    ] {
        assert_eq!(error_status(code), status);
        assert_eq!(code.as_str(), text);
    }
}
