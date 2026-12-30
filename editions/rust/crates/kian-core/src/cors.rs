//! Slice 15: CORS policy + middleware. Observable behavior is
//! identical in the TypeScript edition; no code is shared.
//!
//! Contract (both editions):
//! - `origins` is a non-empty allowlist: `"*"`, `"null"`, or
//!   `http(s)://host[:port]` with no path. `"*"` with credentials is
//!   invalid. Duplicates (after normalization) are invalid everywhere.
//! - `methods` defaults to DELETE, GET, HEAD, PATCH, POST, PUT
//!   (stored sorted); `allowed_headers`/`exposed_headers` default to
//!   empty (stored lowercase, sorted); `max_age_seconds` defaults to
//!   600 (0..=86400); `credentials` defaults to false.
//! - Bad config errors `cors.invalid` (400) with detail `key` naming
//!   the option. Validation order: origins, credentials, methods,
//!   allowedHeaders, exposedHeaders, maxAgeSeconds.
//! - No Origin header: no CORS headers, never a preflight.
//! - Disallowed origin: no `access-control-allow-origin`; actual
//!   requests pass through untouched (the browser blocks), preflights
//!   answer 204 with only the `vary` header.
//! - Preflight = OPTIONS + Origin + Access-Control-Request-Method,
//!   allowed only when the origin matches, the requested method is in
//!   `methods`, and every requested header is in `allowed_headers`.
//!   Allowed preflight: 204, empty body, deterministic sorted headers.
//! - Response header names are lowercase, sorted by name.
//!
//! Edition note: the Rust `Method` enum has no OPTIONS variant, so
//! `cors_middleware` covers actual requests; call
//! `preflight_response` before routing to answer preflights. The
//! TypeScript middleware short-circuits preflights itself.

use crate::error::{ErrorCode, KianError, Result};
use crate::router::{Middleware, Response};
use std::sync::Arc;

const VARY_ACTUAL: &str = "Origin";
const VARY_PREFLIGHT: &str =
    "Origin, Access-Control-Request-Method, Access-Control-Request-Headers";

#[derive(Debug, Clone, Default)]
pub struct CorsOptions {
    pub origins: Vec<String>,
    pub credentials: bool,
    pub methods: Option<Vec<String>>,
    pub allowed_headers: Vec<String>,
    pub exposed_headers: Vec<String>,
    pub max_age_seconds: Option<u32>,
}

impl CorsOptions {
    pub fn new(origins: Vec<String>) -> Self {
        Self {
            origins,
            ..Self::default()
        }
    }
}

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::CorsInvalid,
        format!("Invalid CORS: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
}

/// Normalized origin ("*", "null", lowercase scheme://host[:port]).
fn normalize_origin(value: &str) -> Option<String> {
    let origin = value.trim();
    if origin == "*" || origin == "null" {
        return Some(origin.to_string());
    }
    let lower = origin.to_ascii_lowercase();
    let (scheme, rest) = lower.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if rest.is_empty()
        || rest
            .chars()
            .any(|c| matches!(c, '/' | '?' | '#' | '@') || c.is_whitespace())
    {
        return None;
    }
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let label_ok = |label: &str| {
        !label.is_empty()
            && label
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    if !host.split('.').all(label_ok) {
        return None;
    }
    match port {
        Some(port) => {
            let n: u32 = port.parse().ok()?;
            if n == 0 || n > 65535 || n.to_string() != port {
                return None;
            }
            Some(format!("{scheme}://{host}:{port}"))
        }
        None => Some(format!("{scheme}://{host}")),
    }
}

fn is_header_token(value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '!' | '#'
                        | '$'
                        | '%'
                        | '&'
                        | '\''
                        | '*'
                        | '+'
                        | '-'
                        | '.'
                        | '^'
                        | '_'
                        | '`'
                        | '|'
                        | '~'
                )
        })
}

fn normalize_list(
    key: &str,
    values: &[String],
    normalize: impl Fn(&str) -> Option<String>,
    expected: &str,
    allow_empty: bool,
) -> Result<Vec<String>> {
    if !allow_empty && values.is_empty() {
        return Err(invalid(key, expected));
    }
    let mut out: Vec<String> = Vec::new();
    for item in values {
        let normalized = normalize(item).ok_or_else(|| invalid(key, expected))?;
        if out.contains(&normalized) {
            return Err(invalid(key, &format!("{expected} without duplicates")));
        }
        out.push(normalized);
    }
    out.sort();
    Ok(out)
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

#[derive(Debug, Clone)]
pub struct CorsPolicy {
    origins: Vec<String>,
    credentials: bool,
    methods: Vec<String>,
    allowed_headers: Vec<String>,
    exposed_headers: Vec<String>,
    max_age_seconds: u32,
}

impl CorsPolicy {
    pub fn new(options: CorsOptions) -> Result<Self> {
        let origins = normalize_list(
            "origins",
            &options.origins,
            normalize_origin,
            "a non-empty array of \"*\", \"null\", or http(s)://host[:port] origins",
            false,
        )?;
        if options.credentials && origins.iter().any(|o| o == "*") {
            return Err(invalid(
                "origins",
                "an allowlist without \"*\" when credentials are enabled",
            ));
        }
        let methods = match &options.methods {
            None => ["DELETE", "GET", "HEAD", "PATCH", "POST", "PUT"]
                .iter()
                .map(|m| m.to_string())
                .collect(),
            Some(methods) => normalize_list(
                "methods",
                methods,
                |item| {
                    let upper = item.trim().to_ascii_uppercase();
                    let mut chars = upper.chars();
                    let ok = matches!(chars.next(), Some(c) if c.is_ascii_uppercase())
                        && chars
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == '-');
                    ok.then_some(upper)
                },
                "a non-empty array of HTTP method names",
                false,
            )?,
        };
        let header_list = |key: &str, values: &[String]| {
            normalize_list(
                key,
                values,
                |item| {
                    let trimmed = item.trim();
                    is_header_token(trimmed).then(|| trimmed.to_ascii_lowercase())
                },
                "an array of HTTP header names",
                true,
            )
        };
        let allowed_headers = header_list("allowedHeaders", &options.allowed_headers)?;
        let exposed_headers = header_list("exposedHeaders", &options.exposed_headers)?;
        let max_age_seconds = options.max_age_seconds.unwrap_or(600);
        if max_age_seconds > 86400 {
            return Err(invalid(
                "maxAgeSeconds",
                "an integer between 0 and 86400",
            ));
        }
        Ok(Self {
            origins,
            credentials: options.credentials,
            methods,
            allowed_headers,
            exposed_headers,
            max_age_seconds,
        })
    }

    pub fn origins(&self) -> &[String] {
        &self.origins
    }
    pub fn credentials(&self) -> bool {
        self.credentials
    }
    pub fn methods(&self) -> &[String] {
        &self.methods
    }
    pub fn allowed_headers(&self) -> &[String] {
        &self.allowed_headers
    }
    pub fn exposed_headers(&self) -> &[String] {
        &self.exposed_headers
    }
    pub fn max_age_seconds(&self) -> u32 {
        self.max_age_seconds
    }

    /// ACAO value for this Origin header, or None when not allowed.
    fn allow_origin(&self, origin: &str) -> Option<String> {
        if self.origins.iter().any(|o| o == "*") {
            return Some("*".to_string());
        }
        let normalized = normalize_origin(origin)?;
        self.origins
            .contains(&normalized)
            .then(|| origin.to_string())
    }

    pub fn is_preflight(&self, method: &str, headers: &[(String, String)]) -> bool {
        method.eq_ignore_ascii_case("OPTIONS")
            && header_value(headers, "origin").is_some()
            && header_value(headers, "access-control-request-method").is_some()
    }

    /// Headers for an actual (non-preflight) request; empty without Origin.
    pub fn actual_headers(&self, headers: &[(String, String)]) -> Vec<(String, String)> {
        let Some(origin) = header_value(headers, "origin") else {
            return Vec::new();
        };
        let Some(allow) = self.allow_origin(origin) else {
            return vec![("vary".to_string(), VARY_ACTUAL.to_string())];
        };
        let mut out = vec![
            ("access-control-allow-origin".to_string(), allow),
            ("vary".to_string(), VARY_ACTUAL.to_string()),
        ];
        if self.credentials {
            out.push((
                "access-control-allow-credentials".to_string(),
                "true".to_string(),
            ));
        }
        if !self.exposed_headers.is_empty() {
            out.push((
                "access-control-expose-headers".to_string(),
                self.exposed_headers.join(", "),
            ));
        }
        out.sort();
        out
    }

    /// 204 preflight response, or None when not a preflight.
    pub fn preflight_response(
        &self,
        method: &str,
        headers: &[(String, String)],
    ) -> Option<Response> {
        if !self.is_preflight(method, headers) {
            return None;
        }
        let denied = || Response {
            status: 204,
            headers: vec![("vary".to_string(), VARY_PREFLIGHT.to_string())],
            body: String::new(),
        };
        let origin = header_value(headers, "origin").unwrap_or("");
        let Some(allow) = self.allow_origin(origin) else {
            return Some(denied());
        };
        let requested_method = header_value(headers, "access-control-request-method")
            .unwrap_or("")
            .to_ascii_uppercase();
        if !self.methods.contains(&requested_method) {
            return Some(denied());
        }
        if let Some(requested) = header_value(headers, "access-control-request-headers") {
            if !requested.is_empty() {
                for name in requested.split(',') {
                    let normalized = name.trim().to_ascii_lowercase();
                    if !is_header_token(&normalized)
                        || !self.allowed_headers.contains(&normalized)
                    {
                        return Some(denied());
                    }
                }
            }
        }
        let mut out = vec![
            (
                "access-control-allow-methods".to_string(),
                self.methods.join(", "),
            ),
            ("access-control-allow-origin".to_string(), allow),
            (
                "access-control-max-age".to_string(),
                self.max_age_seconds.to_string(),
            ),
            ("vary".to_string(), VARY_PREFLIGHT.to_string()),
        ];
        if !self.allowed_headers.is_empty() {
            out.push((
                "access-control-allow-headers".to_string(),
                self.allowed_headers.join(", "),
            ));
        }
        if self.credentials {
            out.push((
                "access-control-allow-credentials".to_string(),
                "true".to_string(),
            ));
        }
        out.sort();
        Some(Response {
            status: 204,
            headers: out,
            body: String::new(),
        })
    }

    /// Merge actual-request CORS headers into a response (ours win).
    pub fn apply(&self, headers: &[(String, String)], response: Response) -> Response {
        let cors = self.actual_headers(headers);
        let mut merged: Vec<(String, String)> = response
            .headers
            .into_iter()
            .filter(|(key, _)| {
                !cors
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(key))
            })
            .collect();
        merged.extend(cors);
        Response {
            headers: merged,
            ..response
        }
    }
}

/// Middleware for actual requests (see edition note above): continues
/// the chain and merges CORS headers into the response.
pub fn cors_middleware(policy: CorsPolicy) -> Middleware {
    let policy = Arc::new(policy);
    Box::new(move |req, next| {
        let response = next()?;
        Ok(policy.apply(&req.headers, response))
    })
}
