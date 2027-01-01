//! Slice 18: HTTP client with retry. Observable behavior matches
//! the TypeScript edition; zero external dependencies. The default
//! transport is plain HTTP over `std::net::TcpStream` — HTTPS is a
//! documented edition limit (`client.invalid`), and an injected
//! transport cannot be interrupted by the timeout (the timeout
//! bounds the default transport per attempt).

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::error::{ErrorCode, KianError, Result};
use crate::static_files::parse_imf_fixdate;

fn invalid(message: &str) -> KianError {
    KianError::new(ErrorCode::ClientInvalid, message)
}

fn is_token_char(b: u8) -> bool {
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
}

fn is_valid_token(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(is_token_char)
}

fn validate_headers(headers: &[(String, String)]) -> Result<()> {
    for (name, value) in headers {
        if !is_valid_token(name) || value.contains(['\r', '\n', '\0']) {
            return Err(invalid(
                "Client headers must have token names and values without line breaks or NUL.",
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Retry primitives
// ---------------------------------------------------------------------

/// Exponential backoff for retry `attempt` (1-based):
/// `min(max_delay_ms, base_delay_ms * 2^(attempt-1))`, overflow-safe.
pub fn retry_delay_ms(attempt: i64, base_delay_ms: i64, max_delay_ms: i64) -> Result<u64> {
    if attempt < 1 {
        return Err(invalid(
            "Retry attempt must be an integer greater than or equal to 1.",
        ));
    }
    if !(0..=2_147_483_647).contains(&base_delay_ms) || !(0..=2_147_483_647).contains(&max_delay_ms)
    {
        return Err(invalid(
            "Retry delays must be integers between 0 and 2147483647.",
        ));
    }
    let mut delay = base_delay_ms as u64;
    let mut doublings = attempt - 1;
    while doublings > 0 && delay < max_delay_ms as u64 {
        delay = delay.saturating_mul(2);
        doublings -= 1;
    }
    Ok(delay.min(max_delay_ms as u64))
}

/// Statuses worth retrying: 408, 425, 429, 500, 502, 503, 504.
pub fn should_retry_status(status: u16) -> bool {
    matches!(status, 408 | 425 | 429 | 500 | 502 | 503 | 504)
}

/// Parse a `Retry-After` value to milliseconds: digits are seconds
/// (result capped at 2147483647), an IMF-fixdate is relative to
/// `now_ms`, anything else is `None`.
pub fn parse_retry_after(value: &str, now_ms: i64) -> Option<u64> {
    let value = value.trim_matches([' ', '\t']);
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        let mut seconds: u64 = 0;
        for digit in value.bytes() {
            seconds = seconds
                .saturating_mul(10)
                .saturating_add(u64::from(digit - b'0'));
        }
        return Some(seconds.saturating_mul(1000).min(2_147_483_647));
    }
    let date_ms = parse_imf_fixdate(value)?.saturating_mul(1000);
    Some(date_ms.saturating_sub(now_ms).max(0) as u64)
}

// ---------------------------------------------------------------------
// URL handling (hand-written; http/https only)
// ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedUrl {
    scheme: String,
    /// Authority as written (host[:port], IPv6 bracketed), no userinfo.
    authority: String,
    host: String,
    port: Option<u16>,
    /// Path plus optional `?query`; always starts with `/`.
    target: String,
    /// Path only; always starts with `/`.
    path: String,
}

impl ParsedUrl {
    fn origin(&self) -> String {
        format!("{}://{}", self.scheme, self.authority)
    }

    fn render(&self) -> String {
        format!("{}{}", self.origin(), self.target)
    }
}

/// Parse an absolute URL. `None` for anything malformed; the caller
/// maps that to its own error message.
fn parse_absolute_url(url: &str) -> Option<ParsedUrl> {
    if url.chars().any(|c| (c as u32) <= 0x20 || c == '\u{7f}') {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    // Fragment is never sent and never part of the resolved URL.
    let rest = rest.split('#').next().unwrap_or(rest);
    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    // Userinfo is accepted and dropped (no Authorization is sent).
    let host_port = match authority.rfind('@') {
        Some(index) => &authority[index + 1..],
        None => authority,
    };
    if host_port.is_empty() {
        return None;
    }
    let (host, port) = if let Some(bracketed) = host_port.strip_prefix('[') {
        let (host, tail) = bracketed.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        let port = match tail {
            "" => None,
            _ => Some(parse_port(tail.strip_prefix(':')?)?),
        };
        (host.to_string(), port)
    } else {
        match host_port.rsplit_once(':') {
            Some((host, port)) => {
                if host.is_empty() || host.contains(':') {
                    return None;
                }
                (host.to_string(), Some(parse_port(port)?))
            }
            None => (host_port.to_string(), None),
        }
    };
    let tail = &rest[authority_end..];
    let (path, query) = match tail.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (tail, None),
    };
    let path = if path.is_empty() { "/" } else { path };
    if !path.starts_with('/') {
        return None;
    }
    let target = match query {
        Some(query) => format!("{path}?{query}"),
        None => path.to_string(),
    };
    Some(ParsedUrl {
        scheme,
        authority: host_port.to_string(),
        host,
        port,
        target,
        path: path.to_string(),
    })
}

fn parse_port(text: &str) -> Option<u16> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u32>()
        .ok()
        .filter(|port| *port <= 65_535)
        .map(|port| port as u16)
}

/// True when `url` carries a scheme (`scheme://...`), valid or not.
fn has_scheme(url: &str) -> bool {
    match url.split_once("://") {
        Some((scheme, _)) => {
            !scheme.is_empty()
                && scheme
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphabetic())
                && scheme
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        }
        None => false,
    }
}

/// Collapse `.` / `..` segments in an absolute path (RFC 3986
/// dot-segment removal, simplified: `..` at the root stays).
fn normalize_path(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }
    let mut normalized = format!("/{}", segments.join("/"));
    if (path.ends_with('/') || path.ends_with("/.") || path.ends_with("/.."))
        && !normalized.ends_with('/')
    {
        normalized.push('/');
    }
    normalized
}

/// Resolve a relative reference against a parsed base URL.
fn resolve_relative(base: &ParsedUrl, relative: &str) -> Option<ParsedUrl> {
    if relative
        .chars()
        .any(|c| (c as u32) <= 0x20 || c == '\u{7f}')
    {
        return None;
    }
    let relative = relative.split('#').next().unwrap_or(relative);
    let (rel_path, query) = match relative.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (relative, None),
    };
    let path = if rel_path.starts_with('/') {
        normalize_path(rel_path)
    } else if rel_path.is_empty() {
        base.path.clone()
    } else {
        // Merge into the base path's directory.
        let directory = match base.path.rfind('/') {
            Some(index) => &base.path[..=index],
            None => "/",
        };
        normalize_path(&format!("{directory}{rel_path}"))
    };
    let target = match query {
        Some(query) => format!("{path}?{query}"),
        None => path.clone(),
    };
    Some(ParsedUrl {
        target,
        path,
        ..base.clone()
    })
}

// ---------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------

/// Client options. Numeric fields are `i64` so out-of-range input is
/// a structured error, not unrepresentable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpClientOptions {
    pub base_url: Option<String>,
    pub timeout_ms: i64,
    pub max_retries: i64,
    pub base_delay_ms: i64,
    pub max_delay_ms: i64,
    pub headers: Vec<(String, String)>,
    pub retry_non_idempotent: bool,
}

impl Default for HttpClientOptions {
    fn default() -> Self {
        Self {
            base_url: None,
            timeout_ms: 10_000,
            max_retries: 2,
            base_delay_ms: 100,
            max_delay_ms: 5_000,
            headers: Vec::new(),
            retry_non_idempotent: false,
        }
    }
}

impl HttpClientOptions {
    pub fn new() -> Self {
        Self::default()
    }
}

/// One request. `url` is absolute, or relative to the client's base
/// URL. The transport receives this with the method uppercased, the
/// URL resolved absolute and headers merged over the client's
/// defaults (lowercase names, request wins).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

impl ClientRequest {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            method: "GET".to_string(),
            url: url.into(),
            headers: Vec::new(),
            body: None,
        }
    }
}

/// One response. Header names are lowercase with duplicates joined
/// `, `; `attempts` is the number of attempts the client made (a
/// transport's own value is overwritten).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub attempts: u32,
}

impl ClientResponse {
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
            attempts: 0,
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(seen, _)| seen.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Injected transport: receives the resolved request, returns a
/// response or an error. An error with code `client.timeout` counts
/// as a timeout; any other error is a network failure.
pub type ClientTransport = Box<dyn Fn(&ClientRequest) -> Result<ClientResponse> + Send + Sync>;

pub struct HttpClient {
    options: HttpClientOptions,
    base: Option<ParsedUrl>,
    transport: Option<ClientTransport>,
}

impl std::fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpClient")
            .field("options", &self.options)
            .field("injected_transport", &self.transport.is_some())
            .finish_non_exhaustive()
    }
}

impl HttpClient {
    /// Client with the default `std::net` HTTP transport.
    pub fn new(options: HttpClientOptions) -> Result<Self> {
        Self::build(options, None)
    }

    /// Client with an injected transport (tests, custom stacks).
    /// The injected transport cannot be interrupted by `timeout_ms`.
    pub fn with_transport(
        options: HttpClientOptions,
        transport: impl Fn(&ClientRequest) -> Result<ClientResponse> + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::build(options, Some(Box::new(transport)))
    }

    fn build(options: HttpClientOptions, transport: Option<ClientTransport>) -> Result<Self> {
        if !(1..=2_147_483_647).contains(&options.timeout_ms) {
            return Err(invalid(
                "Client timeoutMs must be an integer between 1 and 2147483647.",
            ));
        }
        if !(0..=10).contains(&options.max_retries) {
            return Err(invalid(
                "Client maxRetries must be an integer between 0 and 10.",
            ));
        }
        if !(0..=2_147_483_647).contains(&options.base_delay_ms)
            || !(0..=2_147_483_647).contains(&options.max_delay_ms)
        {
            return Err(invalid(
                "Retry delays must be integers between 0 and 2147483647.",
            ));
        }
        let base =
            match &options.base_url {
                Some(base_url) => Some(parse_absolute_url(base_url).ok_or_else(|| {
                    invalid("Client baseUrl must be an absolute http or https URL.")
                })?),
                None => None,
            };
        validate_headers(&options.headers)?;
        Ok(Self {
            options,
            base,
            transport,
        })
    }

    pub fn get(&self, url: &str, headers: &[(String, String)]) -> Result<ClientResponse> {
        self.request(&ClientRequest {
            headers: headers.to_vec(),
            ..ClientRequest::new(url)
        })
    }

    pub fn post(
        &self,
        url: &str,
        body: &str,
        headers: &[(String, String)],
    ) -> Result<ClientResponse> {
        self.request(&ClientRequest {
            method: "POST".to_string(),
            headers: headers.to_vec(),
            body: Some(body.to_string()),
            ..ClientRequest::new(url)
        })
    }

    /// Send one request with the retry loop: retryable statuses and
    /// transport failures retry while attempts remain and the method
    /// is idempotent (or `retry_non_idempotent` is set). An exhausted
    /// retryable status returns that response; an exhausted transport
    /// failure is `client.failed`, or `client.timeout` when the last
    /// failure was a timeout — both carry an `attempts` detail.
    pub fn request(&self, request: &ClientRequest) -> Result<ClientResponse> {
        let method = request.method.to_ascii_uppercase();
        if !is_valid_token(&method) {
            return Err(invalid("Client method must be an HTTP token."));
        }
        validate_headers(&request.headers)?;
        if (method == "GET" || method == "HEAD") && request.body.is_some() {
            return Err(invalid(
                "Client GET and HEAD requests must not have a body.",
            ));
        }
        let resolved = if has_scheme(&request.url) {
            parse_absolute_url(&request.url)
                .ok_or_else(|| invalid("Client URL must use http or https."))?
        } else {
            match &self.base {
                Some(base) => resolve_relative(base, &request.url)
                    .ok_or_else(|| invalid("Client URL must use http or https."))?,
                None => {
                    return Err(invalid(
                        "Client request needs an absolute URL or a baseUrl.",
                    ))
                }
            }
        };
        if self.transport.is_none() && resolved.scheme == "https" {
            return Err(invalid("HTTPS is not supported in the Rust edition."));
        }
        // Merge headers over defaults, case-insensitive, request wins.
        let mut merged: Vec<(String, String)> = Vec::new();
        for (name, value) in self.options.headers.iter().chain(request.headers.iter()) {
            let name = name.to_ascii_lowercase();
            match merged.iter_mut().find(|(seen, _)| *seen == name) {
                Some(slot) => slot.1 = value.clone(),
                None => merged.push((name, value.clone())),
            }
        }
        let wire_request = ClientRequest {
            method: method.clone(),
            url: resolved.render(),
            headers: merged,
            body: request.body.clone(),
        };
        let idempotent = matches!(
            method.as_str(),
            "GET" | "HEAD" | "PUT" | "DELETE" | "OPTIONS"
        ) || self.options.retry_non_idempotent;
        let total_attempts = 1 + self.options.max_retries as u32;
        let mut attempt: u32 = 0;
        loop {
            attempt += 1;
            let outcome = match &self.transport {
                Some(transport) => transport(&wire_request),
                None => default_transport(&resolved, &wire_request, self.options.timeout_ms),
            };
            match outcome {
                Ok(mut response) => {
                    response.headers = normalize_response_headers(response.headers);
                    response.attempts = attempt;
                    if should_retry_status(response.status)
                        && idempotent
                        && attempt < total_attempts
                    {
                        let retry_after = response
                            .header("retry-after")
                            .and_then(|value| parse_retry_after(value, now_ms()))
                            .unwrap_or(0);
                        self.sleep_before_retry(attempt, retry_after);
                        continue;
                    }
                    return Ok(response);
                }
                Err(error) => {
                    if idempotent && attempt < total_attempts {
                        self.sleep_before_retry(attempt, 0);
                        continue;
                    }
                    let timed_out = error.code == ErrorCode::ClientTimeout;
                    let (code, message) = if timed_out {
                        (
                            ErrorCode::ClientTimeout,
                            format!("HTTP request timed out after {attempt} attempt(s)."),
                        )
                    } else {
                        (
                            ErrorCode::ClientFailed,
                            format!("HTTP request failed after {attempt} attempt(s)."),
                        )
                    };
                    return Err(
                        KianError::new(code, message).with_detail("attempts", attempt.to_string())
                    );
                }
            }
        }
    }

    fn sleep_before_retry(&self, attempt: u32, retry_after_ms: u64) {
        // attempt is the retry number (1-based): the first failure
        // waits retry_delay_ms(1, ...), raised by Retry-After, capped
        // by max_delay_ms.
        let backoff = retry_delay_ms(
            i64::from(attempt),
            self.options.base_delay_ms,
            self.options.max_delay_ms,
        )
        .unwrap_or(0);
        let delay = backoff
            .max(retry_after_ms)
            .min(self.options.max_delay_ms as u64);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Lowercase names, duplicates joined `, `, first-occurrence order.
fn normalize_response_headers(headers: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut normalized: Vec<(String, String)> = Vec::new();
    for (name, value) in headers {
        let name = name.to_ascii_lowercase();
        match normalized.iter_mut().find(|(seen, _)| *seen == name) {
            Some(slot) => {
                slot.1.push_str(", ");
                slot.1.push_str(&value);
            }
            None => normalized.push((name, value)),
        }
    }
    normalized
}

// ---------------------------------------------------------------------
// Default transport: HTTP/1.1 over TcpStream, one request per
// connection, chunked responses decoded, per-attempt deadline.
// ---------------------------------------------------------------------

fn network_error(message: &str) -> KianError {
    KianError::new(ErrorCode::ClientFailed, message)
}

fn timeout_error() -> KianError {
    KianError::new(ErrorCode::ClientTimeout, "HTTP request timed out.")
}

fn remaining(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(timeout_error)
}

fn default_transport(
    url: &ParsedUrl,
    request: &ClientRequest,
    timeout_ms: i64,
) -> Result<ClientResponse> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
    let port = url.port.unwrap_or(80);
    let addresses: Vec<_> = (url.host.as_str(), port)
        .to_socket_addrs()
        .map_err(|_| network_error("HTTP request failed."))?
        .collect();
    if addresses.is_empty() {
        return Err(network_error("HTTP request failed."));
    }
    let mut stream = None;
    let mut last_error = network_error("HTTP request failed.");
    for address in &addresses {
        match TcpStream::connect_timeout(address, remaining(deadline)?) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(error) => {
                last_error = if error.kind() == std::io::ErrorKind::TimedOut {
                    timeout_error()
                } else {
                    network_error("HTTP request failed.")
                };
            }
        }
    }
    let mut stream = stream.ok_or(last_error)?;

    let mut wire = format!("{} {} HTTP/1.1\r\n", request.method, url.target);
    wire.push_str(&format!("host: {}\r\n", url.authority));
    wire.push_str("connection: close\r\n");
    for (name, value) in &request.headers {
        // Host, Content-Length and Connection are transport-owned.
        if matches!(name.as_str(), "host" | "content-length" | "connection") {
            continue;
        }
        wire.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(body) = &request.body {
        wire.push_str(&format!("content-length: {}\r\n", body.len()));
    }
    wire.push_str("\r\n");
    if let Some(body) = &request.body {
        wire.push_str(body);
    }
    stream
        .set_write_timeout(Some(remaining(deadline)?))
        .map_err(|_| network_error("HTTP request failed."))?;
    stream.write_all(wire.as_bytes()).map_err(|error| {
        if matches!(
            error.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            timeout_error()
        } else {
            network_error("HTTP request failed.")
        }
    })?;

    let mut raw: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        stream
            .set_read_timeout(Some(remaining(deadline)?))
            .map_err(|_| network_error("HTTP request failed."))?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => raw.extend_from_slice(&chunk[..read]),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                return Err(timeout_error());
            }
            Err(_) => return Err(network_error("HTTP request failed.")),
        }
    }
    parse_response(&raw, &request.method)
}

fn parse_response(raw: &[u8], method: &str) -> Result<ClientResponse> {
    let (head, body) = split_head(raw).ok_or_else(|| network_error("HTTP request failed."))?;
    let head = String::from_utf8_lossy(head);
    let mut lines = head.split('\n').map(|line| line.trim_end_matches('\r'));
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    let status: u16 = parts
        .next()
        .and_then(|code| code.parse().ok())
        .filter(|code| (100..=599).contains(code))
        .ok_or_else(|| network_error("HTTP request failed."))?;
    if !version.starts_with("HTTP/1.") {
        return Err(network_error("HTTP request failed."));
    }
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(network_error("HTTP request failed."));
        };
        headers.push((
            name.trim_matches([' ', '\t']).to_string(),
            value.trim_matches([' ', '\t']).to_string(),
        ));
    }
    let header = |name: &str| {
        headers
            .iter()
            .find(|(seen, _)| seen.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    };
    let body_bytes: Vec<u8> = if method == "HEAD" || status == 204 || status == 304 {
        Vec::new()
    } else if header("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"))
    {
        decode_chunked(body).ok_or_else(|| network_error("HTTP request failed."))?
    } else if let Some(length) = header("content-length") {
        let length: usize = length
            .trim()
            .parse()
            .map_err(|_| network_error("HTTP request failed."))?;
        if body.len() < length {
            return Err(network_error("HTTP request failed."));
        }
        body[..length].to_vec()
    } else {
        body.to_vec()
    };
    Ok(ClientResponse {
        status,
        headers,
        body: String::from_utf8_lossy(&body_bytes).into_owned(),
        attempts: 0,
    })
}

fn split_head(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    if let Some(index) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
        Some((&raw[..index], &raw[index + 4..]))
    } else if let Some(index) = raw.windows(2).position(|window| window == b"\n\n") {
        Some((&raw[..index], &raw[index + 2..]))
    } else {
        None
    }
}

fn decode_chunked(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let line_end = body[pos..]
            .windows(2)
            .position(|window| window == b"\r\n")
            .map(|index| pos + index)?;
        let size_text = std::str::from_utf8(&body[pos..line_end]).ok()?;
        let size_text = size_text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).ok()?;
        pos = line_end + 2;
        if size == 0 {
            return Some(out);
        }
        if pos + size + 2 > body.len() || &body[pos + size..pos + size + 2] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&body[pos..pos + size]);
        pos += size + 2;
    }
}
