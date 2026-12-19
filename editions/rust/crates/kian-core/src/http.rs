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
/// Maximum number of header lines in one request (lock: >100 -> 431).
const MAX_HEADERS: usize = 100;
/// Caps for `max_body_bytes` / `request_timeout_ms` (2^31 - 1, both editions).
const MAX_OPTION_VALUE: u64 = 2_147_483_647;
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
        if self.max_body_bytes == 0 || self.max_body_bytes as u64 > MAX_OPTION_VALUE {
            return Err(invalid(
                "maxBodyBytes",
                "an integer between 1 and 2147483647",
            ));
        }
        if self.request_timeout_ms == 0 || self.request_timeout_ms > MAX_OPTION_VALUE {
            return Err(invalid(
                "requestTimeoutMs",
                "an integer between 1 and 2147483647",
            ));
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
    accept_thread: Mutex<Option<JoinHandle<()>>>,
    /// Serializes shutdown: concurrent stop() calls wait for the first to
    /// finish, then return as no-ops (no second "http stopped" log).
    stop_guard: Mutex<()>,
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
        // host() is the configured host string verbatim (an IPv6 host is
        // returned as configured, no brackets added); port() is the actual
        // bound port. Both stay readable after stop.
        let host = config.host.clone();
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
            accept_thread: Mutex::new(Some(accept_thread)),
            stop_guard: Mutex::new(()),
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
    /// Idempotent and callable concurrently from several threads: the
    /// first caller performs the shutdown ("stopping" is observable via
    /// `state()` meanwhile), later callers wait and return as no-ops.
    pub fn stop(&self) -> Result<()> {
        self.shutdown(true);
        Ok(())
    }

    fn shutdown(&self, graceful: bool) {
        let _guard = lock(&self.stop_guard);
        if self.shared.state() == ServerState::Stopped {
            return;
        }
        *lock(&self.shared.state) = ServerState::Stopping;
        // Joining the accept thread guarantees the listening socket is
        // closed (port released, new connections refused) and that every
        // accepted connection is already registered as in-flight.
        if let Some(handle) = lock(&self.accept_thread).take() {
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
        // shutdown() itself is a no-op (and logs nothing) once stopped.
        self.shutdown(false);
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
    let (header_block, mut body) = read_header_block(stream, deadline, max_body_bytes)?;
    let parsed = parse_header_block(&header_block, max_body_bytes)?;

    // Origin-form target only: absolute-form and `OPTIONS *` are 400,
    // checked before the method (lowercase `get /` is still 501).
    if !parsed.target.starts_with('/') {
        return Err(bad_request("Request target must start with \"/\"."));
    }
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
    let transfer_encodings: Vec<&str> = parsed
        .headers
        .iter()
        .filter(|(name, _)| name == "transfer-encoding")
        .map(|(_, value)| value.as_str())
        .collect();
    if !transfer_encodings.is_empty() {
        // Any transfer-encoding (with or without Content-Length) is 400.
        if transfer_encodings.iter().any(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("chunked"))
        }) {
            return Err(bad_request("Chunked transfer-encoding is not supported."));
        }
        return Err(bad_request("Transfer-encoding is not supported."));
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

    // Expect: 100-continue is honored only after all header validation
    // above has passed (never before a 400/413); other Expect values are
    // ignored. Duplicates join with ", " like every other header.
    let expect = parsed
        .headers
        .iter()
        .filter(|(name, _)| name == "expect")
        .map(|(_, value)| value.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if expect.trim().eq_ignore_ascii_case("100-continue") {
        // If the write fails the peer is gone; the body read below will
        // surface that.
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
        context: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
    })
}

/// Read until the blank line ending the header block. Returns the header
/// block (without the terminating blank line) and any body bytes already read.
fn read_header_block(
    stream: &mut TcpStream,
    deadline: Instant,
    max_body_bytes: usize,
) -> std::result::Result<(Vec<u8>, Vec<u8>), Flow> {
    let mut buffer: Vec<u8> = Vec::new();
    // One read must be able to see past the 16384 cap, so byte overflow
    // in the same client write outranks bare CR/LF in it (Amendment 3),
    // matching the TypeScript edition's socket data chunks.
    let mut chunk = vec![0u8; 65536];
    loop {
        // Amendment 3 order within one chunk: byte overflow (431)
        // before any content judgment, bare CR/LF (400) next, then
        // wire-order line judgment. Body bytes already read past the
        // terminator are not scanned.
        let header_end = find_header_end(&buffer);
        if let Some((_, total_len)) = header_end {
            if total_len > MAX_HEADER_BYTES {
                return Err(headers_too_large());
            }
        } else if buffer.len() > MAX_HEADER_BYTES {
            return Err(headers_too_large());
        }
        let scan_len = header_end
            .map(|(_, total_len)| total_len)
            .unwrap_or(buffer.len());
        for (i, byte) in buffer[..scan_len].iter().enumerate() {
            if *byte == b'\n' && (i == 0 || buffer[i - 1] != b'\r') {
                return Err(malformed());
            }
            if *byte == b'\r' && i + 1 < scan_len && buffer[i + 1] != b'\n' {
                return Err(malformed());
            }
        }
        if let Some((header_len, total_len)) = header_end {
            let body = buffer.split_off(total_len);
            buffer.truncate(header_len);
            return Ok((buffer, body));
        }
        // Locks 9 + Amendment 3: judge complete lines before the header
        // block completes, in wire order (syntax, target/method, count,
        // TE/CL semantics), so a stalled client gets the locked error
        // for the defect already visible, not the request timeout.
        validate_complete_lines(&buffer, max_body_bytes)?;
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

/// Locate the blank line ending the headers (CRLF only; bare LF is
/// rejected by the caller). Returns (header block length, length
/// including the terminating CRLFCRLF, which counts toward the cap).
fn find_header_end(buffer: &[u8]) -> Option<(usize, usize)> {
    find_subslice(buffer, b"\r\n\r\n").map(|i| (i, i + 4))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Request line: token method, ASCII origin-form target (a raw byte of
/// 0x80 or above or a control in the target is malformed — lock 10;
/// percent-encoded targets are unaffected), HTTP/1.1 only.
fn validate_request_line(line: &[u8]) -> std::result::Result<(), Flow> {
    let text = std::str::from_utf8(line).map_err(|_| malformed())?;
    let parts: Vec<&str> = text.split(' ').collect();
    if parts.len() != 3 || parts.iter().any(|part| part.is_empty()) {
        return Err(malformed());
    }
    let (method, target, version) = (parts[0], parts[1], parts[2]);
    if !is_token(method)
        || !target.is_ascii()
        || target.chars().any(|c| c.is_control())
        || version != "HTTP/1.1"
    {
        return Err(malformed());
    }
    Ok(())
}

/// One header line; returns lowercased name + trimmed value. No space
/// before the colon (it would make `name` a non-token), ASCII values
/// only, no controls besides tab.
fn header_line(line: &[u8]) -> std::result::Result<(String, String), Flow> {
    let text = std::str::from_utf8(line).map_err(|_| malformed())?;
    if text.is_empty() || text.starts_with(' ') || text.starts_with('\t') {
        return Err(malformed());
    }
    let Some((name, value)) = text.split_once(':') else {
        return Err(malformed());
    };
    let value = value.trim_matches([' ', '\t']);
    if !is_token(name)
        || !value.is_ascii()
        || value
            .chars()
            .any(|c| (c.is_control() && c != '\t') || c == '\u{7f}')
    {
        return Err(malformed());
    }
    Ok((name.to_ascii_lowercase(), value.to_string()))
}

/// Amendment 3 wire-order judgment, identical in both editions and
/// applied to complete heads and to the complete lines of a partial
/// head alike: request-line syntax -> target -> method, then header
/// lines in wire order (101st line -> 431 before its syntax; each of
/// the first 100: syntax, then that line's TE/CL semantics). Missing
/// Host is judged only on a complete head. Bare CR/LF and byte
/// overflow are judged by the caller before this (overflow first).
fn judge_head_lines(
    lines: &[&[u8]],
    complete: bool,
    max_body_bytes: usize,
) -> std::result::Result<(), Flow> {
    let Some((request_line, header_lines)) = lines.split_first() else {
        return if complete { Err(malformed()) } else { Ok(()) };
    };
    validate_request_line(request_line)?;
    // Validated above: ASCII, exactly three space-separated parts.
    let request_text = std::str::from_utf8(request_line).map_err(|_| malformed())?;
    let mut parts = request_text.split(' ');
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if !target.starts_with('/') {
        return Err(bad_request("Request target must start with \"/\"."));
    }
    if !matches!(method, "GET" | "POST" | "PUT" | "DELETE") {
        return Err(Flow::Respond(KianError::new(
            ErrorCode::HttpMethodNotSupported,
            format!("Method {method} is not supported."),
        )));
    }
    let mut host_seen = false;
    let mut content_length_seen = false;
    for (index, line) in header_lines.iter().enumerate() {
        if index >= MAX_HEADERS {
            return Err(headers_too_large());
        }
        let (name, value) = header_line(line)?;
        if name == "host" {
            host_seen = true;
        }
        if name == "transfer-encoding" {
            if value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("chunked"))
            {
                return Err(bad_request("Chunked transfer-encoding is not supported."));
            }
            return Err(bad_request("Transfer-encoding is not supported."));
        }
        if name == "content-length" {
            if content_length_seen {
                return Err(bad_request("Invalid Content-Length."));
            }
            content_length_seen = true;
            if parse_content_length(&value)? > max_body_bytes as u64 {
                return Err(Flow::Respond(KianError::new(
                    ErrorCode::HttpPayloadTooLarge,
                    "Request body is too large.",
                )));
            }
        }
    }
    if complete && !host_seen {
        return Err(malformed());
    }
    Ok(())
}

/// Locks 9 + Amendment 3 early validation: complete CRLF-terminated
/// lines already in the buffer are judged now; a partial last line is
/// not (bare CR/LF inside it was judged by the caller).
fn validate_complete_lines(buffer: &[u8], max_body_bytes: usize) -> std::result::Result<(), Flow> {
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i + 1 < buffer.len() {
        if buffer[i] == b'\r' && buffer[i + 1] == b'\n' {
            lines.push(&buffer[start..i]);
            i += 2;
            start = i;
        } else {
            i += 1;
        }
    }
    judge_head_lines(&lines, false, max_body_bytes)
}

struct ParsedHead {
    method: String,
    target: String,
    /// Every header occurrence, names lowercased, in wire order.
    headers: Vec<(String, String)>,
}

fn parse_header_block(
    block: &[u8],
    max_body_bytes: usize,
) -> std::result::Result<ParsedHead, Flow> {
    // CRLF only (the reader already rejected bare LF/CR; re-check here so
    // the parser is strict on its own).
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < block.len() {
        if block[i] == b'\n' && (i == 0 || block[i - 1] != b'\r') {
            return Err(malformed());
        }
        if block[i] == b'\r' {
            if block.get(i + 1) != Some(&b'\n') {
                return Err(malformed());
            }
            lines.push(&block[start..i]);
            i += 2;
            start = i;
        } else {
            i += 1;
        }
    }
    lines.push(&block[start..]);
    judge_head_lines(&lines, true, max_body_bytes)?;
    let (request_line, header_lines) = lines.split_first().expect("judged non-empty");
    // Validated above: ASCII, exactly three space-separated parts.
    let request_text = std::str::from_utf8(request_line).map_err(|_| malformed())?;
    let mut parts = request_text.split(' ');
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let mut headers = Vec::new();
    for line in header_lines {
        headers.push(header_line(line)?);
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
    // Handler status range is 200..=599; 1xx is a handler error.
    (200..=599).contains(&response.status)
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

/// Standard reason-phrase table (identical in both editions);
/// a status outside the table reads "Unknown".
fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        203 => "Non-Authoritative Information",
        204 => "No Content",
        205 => "Reset Content",
        206 => "Partial Content",
        207 => "Multi-Status",
        208 => "Already Reported",
        226 => "IM Used",
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        305 => "Use Proxy",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        416 => "Range Not Satisfiable",
        417 => "Expectation Failed",
        418 => "I'm a Teapot",
        421 => "Misdirected Request",
        422 => "Unprocessable Entity",
        423 => "Locked",
        424 => "Failed Dependency",
        425 => "Too Early",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        506 => "Variant Also Negotiates",
        507 => "Insufficient Storage",
        508 => "Loop Detected",
        509 => "Bandwidth Limit Exceeded",
        510 => "Not Extended",
        511 => "Network Authentication Required",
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
    // Wire messages are normative: handler.error never leaks its cause,
    // and http.* messages are the exact contract strings. `details`
    // never goes on the wire. Other codes keep their own message.
    let message: &str = match err.code {
        ErrorCode::HandlerError => "Handler failed.",
        ErrorCode::HttpPayloadTooLarge => "Request body is too large.",
        ErrorCode::HttpHeadersTooLarge => "Request headers are too large.",
        ErrorCode::HttpRequestTimeout => "Request timed out.",
        ErrorCode::HttpBadRequest => match err.message.as_str() {
            "Malformed HTTP request."
            | "Chunked transfer-encoding is not supported."
            | "Transfer-encoding is not supported."
            | "Invalid Content-Length."
            | "Request body is not valid UTF-8."
            | "Request target must start with \"/\"."
            // Extractor errors (slice 4): code + message on the wire,
            // details never.
            | "Invalid query string."
            | "Request body must be valid JSON." => err.message.as_str(),
            _ => "Malformed HTTP request.",
        },
        _ => err.message.as_str(),
    };
    let body = format!(
        "{{\"error\":{{\"code\":\"{}\",\"message\":\"{}\"}}}}",
        json_escape(err.code.as_str()),
        json_escape(message)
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
