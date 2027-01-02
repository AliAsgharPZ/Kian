//! Slice 5: error->HTTP mapping, RFC 9457 problem responses and
//! request-id propagation. Observable behavior is identical in the
//! TypeScript edition; no code is shared.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{ErrorCode, KianError};
use crate::router::Response;

/// Complete status mapping for every error code (no fallthrough).
pub fn error_status(code: ErrorCode) -> u16 {
    match code {
        ErrorCode::ConfigInvalid => 500,
        ErrorCode::RouteNotFound => 404,
        ErrorCode::RouteMethodNotAllowed => 405,
        ErrorCode::RouteDuplicate => 500,
        ErrorCode::AppInvalidState => 503,
        ErrorCode::HandlerError => 500,
        ErrorCode::ValidationFailed => 422,
        ErrorCode::SchemaInvalid => 500,
        ErrorCode::HttpBadRequest => 400,
        ErrorCode::HttpMethodNotSupported => 501,
        ErrorCode::HttpPayloadTooLarge => 413,
        ErrorCode::HttpHeadersTooLarge => 431,
        ErrorCode::HttpRequestTimeout => 408,
        ErrorCode::HttpBindFailed => 500,
        ErrorCode::CapabilityUnsupported => 501,
        ErrorCode::CapabilityDuplicate => 500,
        ErrorCode::CapabilityInvalid => 500,
        ErrorCode::DataInvalid => 500,
        ErrorCode::DataOpenFailed => 500,
        ErrorCode::DataQueryFailed => 500,
        ErrorCode::DataConstraint => 409,
        ErrorCode::DataClosed => 503,
        ErrorCode::DataPoolExhausted => 503,
        ErrorCode::JobInvalid => 400,
        ErrorCode::JobNotFound => 404,
        ErrorCode::JobDuplicate => 409,
        ErrorCode::JobCancelled => 409,
        ErrorCode::JobFailed => 500,
        ErrorCode::JobClosed => 503,
        ErrorCode::AuthInvalid => 400,
        ErrorCode::AuthUnauthenticated => 401,
        ErrorCode::AuthForbidden => 403,
        ErrorCode::AuthExpired => 401,
        ErrorCode::CacheInvalid => 400,
        ErrorCode::RateInvalid => 400,
        ErrorCode::RateLimited => 429,
        ErrorCode::EventInvalid => 400,
        ErrorCode::MetricInvalid => 400,
        ErrorCode::CorsInvalid => 400,
        ErrorCode::SecurityInvalid => 400,
        ErrorCode::OpenApiInvalid => 400,
        ErrorCode::UploadInvalid => 400,
        ErrorCode::UploadTooLarge => 413,
        ErrorCode::SseInvalid => 400,
        ErrorCode::ClientInvalid => 400,
        ErrorCode::ClientFailed => 502,
        ErrorCode::ClientTimeout => 504,
        ErrorCode::StaticInvalid => 400,
        ErrorCode::StaticNotFound => 404,
        ErrorCode::StaticForbidden => 403,
        ErrorCode::I18nInvalid => 400,
        ErrorCode::I18nMissing => 404,
        ErrorCode::ConfigFileInvalid => 400,
        ErrorCode::CliInvalid => 400,
    }
}

pub fn is_valid_request_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
}

static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Generated ids: `req_` + 32 lowercase hex chars. Zero external crates:
/// time + pid + an atomic counter through SplitMix64 (uniqueness per
/// process is guaranteed by the counter; ids are correlation tokens,
/// not secrets).
pub fn generate_request_id() -> String {
    let counter = REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seed = nanos ^ ((std::process::id() as u64) << 32) ^ counter.wrapping_mul(0x2545_f491);
    format!(
        "req_{:016x}{:016x}",
        splitmix64(seed),
        splitmix64(seed ^ counter)
    )
}

/// A valid supplied id is propagated unchanged; anything else generates.
pub fn resolve_request_id(value: Option<&str>) -> String {
    match value {
        Some(id) if is_valid_request_id(id) => id.to_string(),
        _ => generate_request_id(),
    }
}

/// First complete `x-request-id` header line in a raw head (complete or
/// partial). Only CRLF-terminated lines count as received; first
/// occurrence wins even if invalid.
pub(crate) fn scan_request_id(raw_head: &[u8]) -> Option<String> {
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i + 1 < raw_head.len() {
        if raw_head[i] == b'\r' && raw_head[i + 1] == b'\n' {
            lines.push(&raw_head[start..i]);
            i += 2;
            start = i;
        } else {
            i += 1;
        }
    }
    for line in lines.iter().skip(1) {
        // The blank line ends the header block: an x-request-id line in
        // the body is body content, never a header (Kiwi review).
        if line.is_empty() {
            break;
        }
        let Some(colon) = line.iter().position(|b| *b == b':') else {
            continue;
        };
        if colon == 0 || !line[..colon].eq_ignore_ascii_case(b"x-request-id") {
            continue;
        }
        let value = &line[colon + 1..];
        let value = trim_ows(value);
        return Some(String::from_utf8_lossy(value).into_owned());
    }
    None
}

fn trim_ows(mut value: &[u8]) -> &[u8] {
    while matches!(value.first(), Some(b' ' | b'\t')) {
        value = &value[1..];
    }
    while matches!(value.last(), Some(b' ' | b'\t')) {
        value = &value[..value.len() - 1];
    }
    value
}

/// Wire messages are normative: handler.error never leaks its cause, and
/// http.* messages are the exact contract strings. `details` never goes
/// on the wire. Other codes keep their own message.
pub(crate) fn wire_message(err: &KianError) -> &str {
    match err.code {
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
    }
}

/// Standard reason-phrase table (identical in both editions);
/// a status outside the table reads "Unknown".
pub(crate) fn reason_phrase(status: u16) -> &'static str {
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

/// JSON string escaping matching JSON.stringify (both editions).
pub(crate) fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Exact problem body, field order normative (slice 5 contract).
pub(crate) fn problem_body(status: u16, code: ErrorCode, detail: &str, request_id: &str) -> String {
    format!(
        "{{\"type\":\"about:blank\",\"title\":\"{}\",\"status\":{},\"detail\":\"{}\",\"code\":\"{}\",\"requestId\":\"{}\"}}",
        json_escape(reason_phrase(status)),
        status,
        json_escape(detail),
        json_escape(code.as_str()),
        json_escape(request_id)
    )
}

/// Problem response value for an error. Headers: content-type, allow
/// (405 only), x-request-id.
pub fn problem_response(err: &KianError, request_id: Option<&str>) -> Response {
    let id = resolve_request_id(request_id);
    let status = error_status(err.code);
    let mut headers = vec![(
        "content-type".to_string(),
        "application/problem+json".to_string(),
    )];
    if err.code == ErrorCode::RouteMethodNotAllowed {
        if let Some(allowed) = err.detail("allowedMethods") {
            // Only RFC 9110 token methods may reach the wire: a crafted
            // detail must not inject CRLF headers (Kiwi review).
            let joined = allowed
                .split(',')
                .map(str::trim)
                .filter(|method| {
                    !method.is_empty()
                        && method.bytes().all(|b| {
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
                })
                .collect::<Vec<_>>()
                .join(", ");
            if !joined.is_empty() {
                headers.push(("allow".to_string(), joined));
            }
        }
    }
    headers.push(("x-request-id".to_string(), id.clone()));
    Response {
        status,
        headers,
        body: problem_body(status, err.code, wire_message(err), &id),
    }
}
