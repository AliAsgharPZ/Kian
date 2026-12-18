//! HTTP/1.1 server adapter (slice 3) on `std::net` only — zero dependencies.
//!
//! One request per connection (`connection: close`), thread per connection.
//! Observable wire behavior matches the TypeScript edition's adapter: same
//! error codes, error JSON shape, limits and graceful-stop semantics, with
//! independent code.

use crate::app::{App, AppState};
use crate::error::{ErrorCode, KianError, Result};
use crate::router::{Method, Request, Response};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Maximum size of the request header block (request line + headers).
const MAX_HEADER_BYTES: usize = 16_384;
/// How long to drain unread client bytes after the final response, so that
/// closing the socket does not RST away a response the client has not read.
const DRAIN_BUDGET: Duration = Duration::from_millis(50);
const DRAIN_CAP: usize = 1 << 20;

/// Server options. `port: 0` asks the OS for a free port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub max_body_bytes: usize,
    pub request_timeout_ms: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 0,
            max_body_bytes: 1_048_576,
            request_timeout_ms: 30_000,
        }
    }
}

impl ServerConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_host(mut self, host: impl Into<String>) -> Self {
        self.host = host.into();
        self
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub fn with_max_body_bytes(mut self, max_body_bytes: usize) -> Self {
        self.max_body_bytes = max_body_bytes;
        self
    }

    pub fn with_request_timeout_ms(mut self, request_timeout_ms: u64) -> Self {
        self.request_timeout_ms = request_timeout_ms;
        self
    }

    pub fn validate(&self) -> Result<()> {
        if self.host.trim().is_empty() {
            return Err(invalid("host", "a non-empty string"));
        }
        if self.max_body_bytes == 0 {
            return Err(invalid("maxBodyBytes", "a positive integer"));
        }
        if self.request_timeout_ms == 0 {
            return Err(invalid("requestTimeoutMs", "a positive integer"));
        }
        Ok(())
    }
}

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::ConfigInvalid,
        format!("Invalid config: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
    .with_detail("expected", expected)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerState {
    Listening,
    Stopping,
    Stopped,
}

impl ServerState {
    pub fn as_str(&self) -> &'static str {
        match self {
            ServerState::Listening => "listening",
            ServerState::Stopping => "stopping",
            ServerState::Stopped => "stopped",
        }
    }
}

struct Shared {
    state: Mutex<ServerState>,
    /// Live connection sockets, so stop can force-close them after the
    /// graceful drain window. Registered by the accept thread before the
    /// connection thread spawns; removed by that thread when it finishes.
    inflight: Mutex<HashMap<u64, TcpStream>>,
    drained: Condvar,
    next_id: AtomicU64,
}

impl Shared {
    fn state(&self) -> ServerState {
        *lock(&self.state)
    }
}

/// Lock without panicking on a poisoned mutex: a panicking handler must
/// never take the server down with it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A bound HTTP server. Dropping it without `stop()` still releases the
/// listening port and force-closes live connections.
pub struct HttpServer {
    app: Arc<App>,
    host: String,
    port: u16,
    shared: Arc<Shared>,
    accept_thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for HttpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpServer")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("state", &self.state())
            .finish()
    }
}

impl HttpServer {
    /// Bind and start accepting. The app must be `running`; stopping the
    /// server does not stop the app.
    pub fn bind(app: Arc<App>, config: ServerConfig) -> Result<HttpServer> {
        config.validate()?;
        if app.state() != AppState::Running {
            return Err(KianError::new(
                ErrorCode::AppInvalidState,
                format!("Cannot serve while app is \"{}\".", app.state().as_str()),
            )
            .with_detail("action", "serve")
            .with_detail("state", app.state().as_str()));
        }
        let bind_failed = |cause: &std::io::Error| {
            let mut err = KianError::new(
                ErrorCode::HttpBindFailed,
                format!("Failed to bind {}:{}.", config.host, config.port),
            )
            .with_detail("host", config.host.clone())
            .with_detail("port", config.port.to_string());
            err.cause = Some(cause.to_string());
            err
        };
        let listener =
            TcpListener::bind((config.host.as_str(), config.port)).map_err(|e| bind_failed(&e))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| bind_failed(&e))?;
        let local = listener.local_addr().map_err(|e| bind_failed(&e))?;
        let host = local.ip().to_string();
        let port = local.port();

        let shared = Arc::new(Shared {
            state: Mutex::new(ServerState::Listening),
            inflight: Mutex::new(HashMap::new()),
            drained: Condvar::new(),
            next_id: AtomicU64::new(1),
        });
        let accept_thread = {
            let shared = Arc::clone(&shared);
            let app = Arc::clone(&app);
            let max_body_bytes = config.max_body_bytes;
            let request_timeout = Duration::from_millis(config.request_timeout_ms);
            std::thread::spawn(move || {
                accept_loop(listener, shared, app, max_body_bytes, request_timeout)
            })
        };
        app.logger().info(
            "http listening",
            &[("host", host.as_str()), ("port", &port.to_string())],
        );
        Ok(HttpServer {
            app,
            host,
            port,
            shared,
            accept_thread: Some(accept_thread),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// The actual bound port (meaningful when the config port was 0).
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn state(&self) -> ServerState {
        self.shared.state()
    }

    /// Graceful stop: stop accepting, let in-flight requests finish for up
    /// to the app's `shutdown_timeout_ms`, then force-close the rest.
    /// Idempotent.
    pub fn stop(&mut self) -> Result<()> {
        self.shutdown(true);
        Ok(())
    }

    fn shutdown(&mut self, graceful: bool) {
        if self.shared.state() == ServerState::Stopped {
            return;
        }
        *lock(&self.shared.state) = ServerState::Stopping;
        // Joining the accept thread guarantees the listening socket is
        // closed (port released, new connections refused) and that every
        // accepted connection is already registered as in-flight.
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        if graceful {
            let deadline =
                Instant::now() + Duration::from_millis(self.app.config().shutdown_timeout_ms);
            let mut inflight = lock(&self.shared.inflight);
            while !inflight.is_empty() {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                if remaining.is_zero() {
                    break;
                }
                let (guard, _) = self
                    .shared
                    .drained
                    .wait_timeout(inflight, remaining)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inflight = guard;
            }
        }
        // Force-close whatever is left. Shutting down a clone shuts down
        // the socket itself, so a handler that finishes later cannot write
        // a complete response on it.
        for stream in lock(&self.shared.inflight).values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        *lock(&self.shared.state) = ServerState::Stopped;
        self.app.logger().info(
            "http stopped",
            &[
                ("host", self.host.as_str()),
                ("port", &self.port.to_string()),
            ],
        );
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        // Never leak the listening port, even without an explicit stop().
        if self.shared.state() != ServerState::Stopped {
            self.shutdown(false);
        }
    }
}

fn accept_loop(
    listener: TcpListener,
    shared: Arc<Shared>,
    app: Arc<App>,
    max_body_bytes: usize,
    request_timeout: Duration,
) {
    while shared.state() == ServerState::Listening {
        match listener.accept() {
            Ok((stream, _)) => {
                let accepted_at = Instant::now();
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                let _ = stream.set_nodelay(true);
                let Ok(registered) = stream.try_clone() else {
                    continue;
                };
                let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
                lock(&shared.inflight).insert(id, registered);
                let shared = Arc::clone(&shared);
                let app = Arc::clone(&app);
                std::thread::spawn(move || {
                    // Deregister even if something below panics.
                    struct Done(Arc<Shared>, u64);
                    impl Drop for Done {
                        fn drop(&mut self) {
                            lock(&self.0.inflight).remove(&self.1);
                            self.0.drained.notify_all();
                        }
                    }
                    let _done = Done(Arc::clone(&shared), id);
                    handle_connection(stream, &app, max_body_bytes, request_timeout, accepted_at);
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(_) => {
                // Transient accept failure (e.g. interrupted): brief pause
                // so a persistent error cannot spin the CPU.
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
    // Listener drops here, releasing the port.
}

/// What to do after a failed request read/parse.
enum Flow {
    /// Send this error response, then close.
    Respond(KianError),
    /// Close without a response (peer already gone).
    Silent,
}

fn bad_request(message: &str) -> Flow {
    Flow::Respond(KianError::new(ErrorCode::HttpBadRequest, message))
}

fn malformed() -> Flow {
    bad_request("Malformed HTTP request.")
}

fn handle_connection(
    mut stream: TcpStream,
    app: &App,
    max_body_bytes: usize,
    request_timeout: Duration,
    accepted_at: Instant,
) {
    let deadline = accepted_at + request_timeout;
    let request = match read_request(&mut stream, max_body_bytes, deadline) {
        Ok(request) => request,
        Err(Flow::Respond(err)) => {
            send_error(&mut stream, &err);
            return;
        }
        Err(Flow::Silent) => return,
    };
    // Handler execution is not bounded by the request timeout. A panicking
    // handler becomes a 500, exactly like a thrown non-Kian error in the
    // TypeScript edition.
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.dispatch(request)));
    match outcome {
        Ok(Ok(response)) => {
            if valid_handler_response(&response) {
                send_response(&mut stream, &response);
            } else {
                send_error(&mut stream, &handler_failed());
            }
        }
        Ok(Err(err)) => send_error(&mut stream, &err),
        Err(_) => send_error(&mut stream, &handler_failed()),
    }
}

fn handler_failed() -> KianError {
    KianError::new(ErrorCode::HandlerError, "Handler failed.")
}

/// Read and parse one complete request. The whole request (headers + body)
/// must arrive before `deadline`.
fn read_request(
    stream: &mut TcpStream,
    max_body_bytes: usize,
    deadline: Instant,
) -> std::result::Result<Request, Flow> {
    let (header_block, mut body) = read_header_block(stream, deadline)?;
    let parsed = parse_header_block(&header_block)?;

    let method = match parsed.method.as_str() {
        "GET" => Method::Get,
        "POST" => Method::Post,
        "PUT" => Method::Put,
        "DELETE" => Method::Delete,
        other => {
            return Err(Flow::Respond(KianError::new(
                ErrorCode::HttpMethodNotSupported,
                format!("Method {other} is not supported."),
            )));
        }
    };
    if !parsed.target.starts_with('/') {
        return Err(bad_request("Request target must start with \"/\"."));
    }
    for (name, value) in &parsed.headers {
        if name == "transfer-encoding" {
            if value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("chunked"))
            {
                return Err(bad_request("Chunked transfer-encoding is not supported."));
            }
            return Err(bad_request("Transfer-encoding is not supported."));
        }
    }
    let content_lengths: Vec<&str> = parsed
        .headers
        .iter()
        .filter(|(name, _)| name == "content-length")
        .map(|(_, value)| value.as_str())
        .collect();
    let content_length = match content_lengths.as_slice() {
        [] => 0,
        [value] => parse_content_length(value)?,
        _ => return Err(bad_request("Invalid Content-Length.")),
    };
    if content_length > max_body_bytes as u64 {
        return Err(Flow::Respond(KianError::new(
            ErrorCode::HttpPayloadTooLarge,
            "Request body is too large.",
        )));
    }
    let content_length = content_length as usize;

    if parsed
        .headers
        .iter()
        .any(|(name, value)| name == "expect" && value.trim().eq_ignore_ascii_case("100-continue"))
    {
        // Honor Expect: 100-continue before reading the body. If the write
        // fails the peer is gone; the body read below will surface that.
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
    }

    body.truncate(content_length);
    while body.len() < content_length {
        let remaining = remaining(deadline)?;
        set_read_timeout(stream, remaining);
        let want = (content_length - body.len()).min(8192);
        let mut chunk = vec![0u8; want];
        match stream.read(&mut chunk) {
            Ok(0) => return Err(malformed()),
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(e) if is_timeout(&e) => return Err(timeout_flow()),
            Err(_) => return Err(Flow::Silent),
        }
    }
    let body = if content_length == 0 {
        None
    } else {
        match String::from_utf8(body) {
            Ok(text) => Some(text),
            Err(_) => return Err(bad_request("Request body is not valid UTF-8.")),
        }
    };

    Ok(Request {
        method,
        path: parsed.target,
        headers: join_headers(parsed.headers),
        body,
        params: Vec::new(),
    })
}

/// Read until the blank line ending the header block. Returns the header
/// block (without the terminating blank line) and any body bytes already read.
fn read_header_block(
    stream: &mut TcpStream,
    deadline: Instant,
) -> std::result::Result<(Vec<u8>, Vec<u8>), Flow> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if let Some((header_len, total_len)) = find_header_end(&buffer) {
            if total_len > MAX_HEADER_BYTES {
                return Err(headers_too_large());
            }
            let body = buffer.split_off(total_len);
            buffer.truncate(header_len);
            return Ok((buffer, body));
        }
        if buffer.len() > MAX_HEADER_BYTES {
            return Err(headers_too_large());
        }
        let remaining = remaining(deadline)?;
        set_read_timeout(stream, remaining);
        match stream.read(&mut chunk) {
            Ok(0) => {
                // Clean close before any bytes: nothing to answer. A
                // partial request followed by EOF is malformed.
                return Err(if buffer.is_empty() {
                    Flow::Silent
                } else {
                    malformed()
                });
            }
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
            Err(e) if is_timeout(&e) => return Err(timeout_flow()),
            Err(_) => return Err(Flow::Silent),
        }
    }
}

fn headers_too_large() -> Flow {
    Flow::Respond(KianError::new(
        ErrorCode::HttpHeadersTooLarge,
        "Request headers are too large.",
    ))
}

fn timeout_flow() -> Flow {
    Flow::Respond(KianError::new(
        ErrorCode::HttpRequestTimeout,
        "Request timed out.",
    ))
}

/// Time left before the deadline; expiry is a 408, not a silent close.
fn remaining(deadline: Instant) -> std::result::Result<Duration, Flow> {
    match deadline.checked_duration_since(Instant::now()) {
        Some(left) if !left.is_zero() => Ok(left.max(Duration::from_millis(1))),
        _ => Err(timeout_flow()),
    }
}

fn set_read_timeout(stream: &TcpStream, timeout: Duration) {
    // A zero timeout would mean "wait forever" at the OS level; callers
    // guarantee a positive duration.
    let _ = stream.set_read_timeout(Some(timeout));
}

fn is_timeout(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    )
}

/// Locate the blank line ending the headers. Accepts CRLF and bare LF line
/// endings. Returns (header block length, length including the terminator).
fn find_header_end(buffer: &[u8]) -> Option<(usize, usize)> {
    let crlf = find_subslice(buffer, b"\r\n\r\n").map(|i| (i, i + 4));
    let lf = find_subslice(buffer, b"\n\n").map(|i| (i, i + 2));
    match (crlf, lf) {
        (Some(a), Some(b)) => Some(if a.1 <= b.1 { a } else { b }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

struct ParsedHead {
    method: String,
    target: String,
    /// Every header occurrence, names lowercased, in wire order.
    headers: Vec<(String, String)>,
}

fn parse_header_block(block: &[u8]) -> std::result::Result<ParsedHead, Flow> {
    let text = std::str::from_utf8(block).map_err(|_| malformed())?;
    let normalized = text.replace("\r\n", "\n");
    if normalized.contains('\r') {
        return Err(malformed());
    }
    let mut lines = normalized.split('\n');
    let request_line = lines.next().unwrap_or("");
    let parts: Vec<&str> = request_line.split(' ').collect();
    if parts.len() != 3 || parts.iter().any(|part| part.is_empty()) {
        return Err(malformed());
    }
    let (method, target, version) = (parts[0], parts[1], parts[2]);
    if !is_token(method)
        || target.chars().any(|c| c.is_control())
        || !matches!(version, "HTTP/1.1" | "HTTP/1.0")
    {
        return Err(malformed());
    }
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(malformed());
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(malformed());
        };
        let value = value.trim_matches([' ', '\t']);
        if !is_token(name)
            || value
                .chars()
                .any(|c| (c.is_control() && c != '\t') || c == '\u{7f}')
        {
            return Err(malformed());
        }
        headers.push((name.to_ascii_lowercase(), value.to_string()));
    }
    Ok(ParsedHead {
        method: method.to_string(),
        target: target.to_string(),
        headers,
    })
}

/// RFC 9110 token characters (header names, methods).
fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// Digits only; absurdly large values saturate so they still read as
/// "larger than any limit" (413) instead of wrapping.
fn parse_content_length(value: &str) -> std::result::Result<u64, Flow> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad_request("Invalid Content-Length."));
    }
    let mut parsed: u64 = 0;
    for digit in value.bytes() {
        parsed = parsed
            .saturating_mul(10)
            .saturating_add(u64::from(digit - b'0'));
    }
    Ok(parsed)
}

/// Lowercased names (done at parse time), duplicates joined with ", ",
/// first-occurrence order preserved.
fn join_headers(headers: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut joined: Vec<(String, String)> = Vec::new();
    for (name, value) in headers {
        if let Some(existing) = joined.iter_mut().find(|(n, _)| *n == name) {
            existing.1.push_str(", ");
            existing.1.push_str(&value);
        } else {
            joined.push((name, value));
        }
    }
    joined
}

fn valid_handler_response(response: &Response) -> bool {
    (100..=599).contains(&response.status)
        && response.headers.iter().all(|(name, value)| {
            is_token(name)
                && !value
                    .chars()
                    .any(|c| (c.is_control() && c != '\t') || c == '\u{7f}')
        })
}

fn status_for(code: ErrorCode) -> u16 {
    match code {
        ErrorCode::RouteNotFound => 404,
        ErrorCode::RouteMethodNotAllowed => 405,
        ErrorCode::ValidationFailed => 422,
        ErrorCode::AppInvalidState => 503,
        ErrorCode::HttpBadRequest => 400,
        ErrorCode::HttpMethodNotSupported => 501,
        ErrorCode::HttpPayloadTooLarge => 413,
        ErrorCode::HttpHeadersTooLarge => 431,
        ErrorCode::HttpRequestTimeout => 408,
        // handler.error, config.invalid, schema.invalid, route.duplicate,
        // http.bind_failed and anything unknown.
        _ => 500,
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

fn send_error(stream: &mut TcpStream, err: &KianError) {
    let mut headers = vec![("content-type".to_string(), "application/json".to_string())];
    if err.code == ErrorCode::RouteMethodNotAllowed {
        if let Some(allowed) = err.detail("allowedMethods") {
            let joined = allowed
                .split(',')
                .map(str::trim)
                .filter(|method| !method.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            if !joined.is_empty() {
                headers.push(("allow".to_string(), joined));
            }
        }
    }
    let body = format!(
        "{{\"error\":{{\"code\":\"{}\",\"message\":\"{}\"}}}}",
        json_escape(err.code.as_str()),
        json_escape(&err.message)
    );
    write_response(stream, status_for(err.code), &headers, body.as_bytes());
}

fn send_response(stream: &mut TcpStream, response: &Response) {
    // Framing headers are ours: the handler's content-length is overwritten
    // and every response closes the connection.
    let headers: Vec<(String, String)> = response
        .headers
        .iter()
        .filter(|(name, _)| {
            !name.eq_ignore_ascii_case("content-length")
                && !name.eq_ignore_ascii_case("connection")
                && !name.eq_ignore_ascii_case("transfer-encoding")
        })
        .cloned()
        .collect();
    let body: &[u8] = if matches!(response.status, 204 | 304) {
        b""
    } else {
        response.body.as_bytes()
    };
    write_response(stream, response.status, &headers, body);
}

fn write_response(stream: &mut TcpStream, status: u16, headers: &[(String, String)], body: &[u8]) {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason_phrase(status));
    for (name, value) in headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    ));
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    finish(stream);
}

/// Half-close so the client sees EOF right after the response, then drain
/// any unread client bytes briefly so the final close does not RST the
/// response away.
fn finish(stream: &mut TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let deadline = Instant::now() + DRAIN_BUDGET;
    let mut drained = 0usize;
    let mut chunk = [0u8; 8192];
    while drained < DRAIN_CAP {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if left.is_zero() {
            break;
        }
        set_read_timeout(stream, left.max(Duration::from_millis(1)));
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => drained += n,
            Err(_) => break,
        }
    }
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}
