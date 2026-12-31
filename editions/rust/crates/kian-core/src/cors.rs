//! Slice 14: CORS and security-headers middleware. Observable
//! behavior matches the TypeScript edition; zero external
//! dependencies. Invalid options fail at construction with
//! `cors.invalid` / `security.invalid` and a `key` detail.

use crate::error::{ErrorCode, KianError, Result};
use crate::problem::problem_response;
use crate::router::{Method, Middleware, Request, Response};

fn invalid(code: ErrorCode, area: &str, key: &str, expected: &str) -> KianError {
    KianError::new(
        code,
        format!("Invalid {area}: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
}

fn cors_invalid(key: &str, expected: &str) -> KianError {
    invalid(ErrorCode::CorsInvalid, "CORS", key, expected)
}

fn security_invalid(key: &str, expected: &str) -> KianError {
    invalid(
        ErrorCode::SecurityInvalid,
        "security headers",
        key,
        expected,
    )
}

/// RFC 9110 token characters (header names, methods).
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

fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(is_token_char)
}

fn has_control(text: &str) -> bool {
    text.chars().any(|c| (c as u32) <= 0x1f || c == '\u{7f}')
}

fn set_header(response: &mut Response, name: &str, value: String) {
    response
        .headers
        .retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
    response.headers.push((name.to_string(), value));
}

fn request_header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(existing, _)| existing.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

// ---------------------------------------------------------------------
// CORS
// ---------------------------------------------------------------------

/// CORS options. Defaults: origins `["*"]`, credentials off, methods
/// GET/POST/PUT/PATCH/DELETE/OPTIONS, no allowed/exposed headers,
/// max age 600 seconds. `max_age_sec` is i64 so out-of-range input is
/// a structured error, not unrepresentable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorsOptions {
    pub origins: Vec<String>,
    pub credentials: bool,
    pub methods: Vec<String>,
    pub allowed_headers: Vec<String>,
    pub exposed_headers: Vec<String>,
    pub max_age_sec: i64,
}

impl Default for CorsOptions {
    fn default() -> Self {
        Self {
            origins: vec!["*".to_string()],
            credentials: false,
            methods: ["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"]
                .iter()
                .map(|method| method.to_string())
                .collect(),
            allowed_headers: Vec::new(),
            exposed_headers: Vec::new(),
            max_age_sec: 600,
        }
    }
}

impl CorsOptions {
    pub fn new() -> Self {
        Self::default()
    }
}

const ORIGINS_EXPECTED: &str =
    "a non-empty list of at most 100 origins (\"*\" or scheme://host[:port])";
const METHODS_EXPECTED: &str =
    "a non-empty list of uppercase HTTP method tokens (max 32 chars each)";
const HEADER_LIST_EXPECTED: &str = "a list of at most 100 valid HTTP header names";

/// One configured origin: `"*"` or `scheme://host[:port]` with a
/// lowercase scheme, no path/query/fragment/userinfo/trailing slash.
fn is_valid_origin(origin: &str) -> bool {
    if origin == "*" {
        return true;
    }
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false;
    };
    let mut scheme_chars = scheme.chars();
    if !matches!(scheme_chars.next(), Some(c) if c.is_ascii_lowercase())
        || !scheme_chars
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '-' | '.'))
    {
        return false;
    }
    if rest.is_empty() {
        return false;
    }
    // Host, then an optional :port; nothing else may follow.
    let port_part = if let Some(bracketed) = rest.strip_prefix('[') {
        let Some((inside, after)) = bracketed.split_once(']') else {
            return false;
        };
        if inside.is_empty()
            || !inside
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.'))
        {
            return false;
        }
        after
    } else {
        let host_end = rest.find(':').unwrap_or(rest.len());
        let host = &rest[..host_end];
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        {
            return false;
        }
        &rest[host_end..]
    };
    if port_part.is_empty() {
        return true;
    }
    let Some(port) = port_part.strip_prefix(':') else {
        return false;
    };
    !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port
            .parse::<u32>()
            .is_ok_and(|value| (1..=65535).contains(&value))
}

fn dedupe(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

fn validate_header_list(values: &[String], key: &str) -> Result<Vec<String>> {
    if values.len() > 100 || values.iter().any(|value| !is_valid_header_name(value)) {
        return Err(cors_invalid(key, HEADER_LIST_EXPECTED));
    }
    Ok(dedupe(
        values
            .iter()
            .map(|value| value.to_ascii_lowercase())
            .collect(),
    ))
}

struct CorsConfig {
    origins: Vec<String>,
    wildcard: bool,
    credentials: bool,
    methods: Vec<String>,
    allowed_headers: Vec<String>,
    exposed_headers: Vec<String>,
    max_age_sec: i64,
}

fn validate_cors(options: CorsOptions) -> Result<CorsConfig> {
    if options.origins.is_empty()
        || options.origins.len() > 100
        || options
            .origins
            .iter()
            .any(|origin| !is_valid_origin(origin))
    {
        return Err(cors_invalid("origins", ORIGINS_EXPECTED));
    }
    let origins = dedupe(options.origins);
    let wildcard = origins.iter().any(|origin| origin == "*");
    if options.credentials && wildcard {
        return Err(cors_invalid(
            "credentials",
            "false when origins contains \"*\"",
        ));
    }
    if options.methods.is_empty()
        || options.methods.iter().any(|method| {
            method.is_empty()
                || method.chars().count() > 32
                || !method
                    .bytes()
                    .all(|b| is_token_char(b) && !b.is_ascii_lowercase())
        })
    {
        return Err(cors_invalid("methods", METHODS_EXPECTED));
    }
    let methods = dedupe(options.methods);
    let allowed_headers = validate_header_list(&options.allowed_headers, "allowedHeaders")?;
    let exposed_headers = validate_header_list(&options.exposed_headers, "exposedHeaders")?;
    if !(0..=86400).contains(&options.max_age_sec) {
        return Err(cors_invalid("maxAgeSec", "an integer between 0 and 86400"));
    }
    Ok(CorsConfig {
        origins,
        wildcard,
        credentials: options.credentials,
        methods,
        allowed_headers,
        exposed_headers,
        max_age_sec: options.max_age_sec,
    })
}

const PREFLIGHT_VARY: &str =
    "Origin, Access-Control-Request-Method, Access-Control-Request-Headers";

/// Merge `Origin` into the response `Vary` header: appended to the
/// first vary header unless some vary header already lists `Origin`
/// (or `*`); created as `vary: Origin` when absent.
fn merge_vary_origin(response: &mut Response) {
    let mut first_vary: Option<usize> = None;
    for (index, (name, value)) in response.headers.iter().enumerate() {
        if !name.eq_ignore_ascii_case("vary") {
            continue;
        }
        if first_vary.is_none() {
            first_vary = Some(index);
        }
        if value
            .split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("origin") || token.trim() == "*")
        {
            return;
        }
    }
    match first_vary {
        Some(index) => {
            let value = &mut response.headers[index].1;
            if value.trim().is_empty() {
                *value = "Origin".to_string();
            } else {
                value.push_str(", Origin");
            }
        }
        None => response
            .headers
            .push(("vary".to_string(), "Origin".to_string())),
    }
}

/// CORS middleware. Requests without an `Origin` header pass through
/// untouched. Preflight requests are answered (204) or rejected
/// (403 problem) without calling next; actual requests gain
/// `access-control-*` headers when the origin is allowed and always
/// gain the `Vary: Origin` merge.
pub fn cors_middleware(options: CorsOptions) -> Result<Middleware> {
    let config = validate_cors(options)?;
    Ok(Box::new(move |request, next| {
        let Some(origin) = request_header(request, "origin")
            .map(str::trim)
            .filter(|origin| !origin.is_empty())
        else {
            return next();
        };
        let origin = origin.to_string();
        let allowed = config.wildcard || config.origins.contains(&origin);
        let allow_origin = if config.wildcard {
            "*".to_string()
        } else {
            origin.clone()
        };
        let requested_method = request_header(request, "access-control-request-method")
            .map(str::trim)
            .filter(|method| !method.is_empty());
        if request.method == Method::Options {
            if let Some(requested_method) = requested_method {
                let requested_headers: Vec<String> =
                    match request_header(request, "access-control-request-headers") {
                        Some(value) => value
                            .split(',')
                            .map(|header| header.trim().to_ascii_lowercase())
                            .filter(|header| !header.is_empty())
                            .collect(),
                        None => Vec::new(),
                    };
                let preflight_ok = allowed
                    && config
                        .methods
                        .contains(&requested_method.to_ascii_uppercase())
                    && requested_headers
                        .iter()
                        .all(|header| config.allowed_headers.contains(header));
                if !preflight_ok {
                    let error =
                        KianError::new(ErrorCode::AuthForbidden, "CORS preflight rejected.");
                    let mut response = problem_response(&error, Some(&request.request_id));
                    response
                        .headers
                        .push(("vary".to_string(), PREFLIGHT_VARY.to_string()));
                    return Ok(response);
                }
                let mut headers = vec![
                    ("access-control-allow-origin".to_string(), allow_origin),
                    (
                        "access-control-allow-methods".to_string(),
                        config.methods.join(", "),
                    ),
                ];
                if !config.allowed_headers.is_empty() {
                    headers.push((
                        "access-control-allow-headers".to_string(),
                        config.allowed_headers.join(", "),
                    ));
                }
                if config.max_age_sec > 0 {
                    headers.push((
                        "access-control-max-age".to_string(),
                        config.max_age_sec.to_string(),
                    ));
                }
                if config.credentials {
                    headers.push((
                        "access-control-allow-credentials".to_string(),
                        "true".to_string(),
                    ));
                }
                headers.push(("vary".to_string(), PREFLIGHT_VARY.to_string()));
                return Ok(Response {
                    status: 204,
                    headers,
                    body: String::new(),
                });
            }
        }
        let mut response = next()?;
        if allowed {
            set_header(&mut response, "access-control-allow-origin", allow_origin);
            if !config.exposed_headers.is_empty() {
                set_header(
                    &mut response,
                    "access-control-expose-headers",
                    config.exposed_headers.join(", "),
                );
            }
            if config.credentials {
                set_header(
                    &mut response,
                    "access-control-allow-credentials",
                    "true".to_string(),
                );
            }
        }
        merge_vary_origin(&mut response);
        Ok(response)
    }))
}

// ---------------------------------------------------------------------
// Security headers
// ---------------------------------------------------------------------

/// HSTS settings. `preload` requires `include_sub_domains` and a
/// `max_age_sec` of at least 31536000. `max_age_sec` is i64 so
/// out-of-range input is a structured error.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HstsOptions {
    pub max_age_sec: i64,
    pub include_sub_domains: bool,
    pub preload: bool,
}

impl HstsOptions {
    pub fn new(max_age_sec: i64) -> Self {
        Self {
            max_age_sec,
            include_sub_domains: false,
            preload: false,
        }
    }
}

/// Security-header options. `None` disables a header (the handler's
/// value is left untouched); configured headers overwrite handler
/// values. Defaults: CSP `default-src 'self'`, frame `DENY`, referrer
/// `no-referrer`, permissions `camera=(), microphone=(),
/// geolocation=()`, opener `same-origin`, content-type `nosniff`,
/// HSTS off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityHeadersOptions {
    pub content_security_policy: Option<String>,
    pub frame_options: Option<String>,
    pub referrer_policy: Option<String>,
    pub permissions_policy: Option<String>,
    pub cross_origin_opener_policy: Option<String>,
    pub content_type_options: bool,
    pub hsts: Option<HstsOptions>,
}

impl Default for SecurityHeadersOptions {
    fn default() -> Self {
        Self {
            content_security_policy: Some("default-src 'self'".to_string()),
            frame_options: Some("DENY".to_string()),
            referrer_policy: Some("no-referrer".to_string()),
            permissions_policy: Some("camera=(), microphone=(), geolocation=()".to_string()),
            cross_origin_opener_policy: Some("same-origin".to_string()),
            content_type_options: true,
            hsts: None,
        }
    }
}

impl SecurityHeadersOptions {
    pub fn new() -> Self {
        Self::default()
    }
}

const STRING_OPTION_EXPECTED: &str =
    "a non-empty string of at most 2048 characters without control characters, or false";
const REFERRER_POLICIES: [&str; 8] = [
    "no-referrer",
    "no-referrer-when-downgrade",
    "origin",
    "origin-when-cross-origin",
    "same-origin",
    "strict-origin",
    "strict-origin-when-cross-origin",
    "unsafe-url",
];

fn validate_string_option(value: &Option<String>, key: &str) -> Result<Option<String>> {
    match value {
        None => Ok(None),
        Some(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 2048 || has_control(trimmed) {
                Err(security_invalid(key, STRING_OPTION_EXPECTED))
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
    }
}

fn validate_enum_option(
    value: &Option<String>,
    key: &str,
    allowed: &[&str],
    expected: &str,
) -> Result<Option<String>> {
    match value {
        None => Ok(None),
        Some(text) if allowed.contains(&text.as_str()) => Ok(Some(text.clone())),
        Some(_) => Err(security_invalid(key, expected)),
    }
}

/// Security-headers middleware: calls next, then applies the
/// configured headers to the response. Errors from next propagate
/// unchanged with no headers applied.
pub fn security_headers_middleware(options: SecurityHeadersOptions) -> Result<Middleware> {
    let content_security_policy =
        validate_string_option(&options.content_security_policy, "contentSecurityPolicy")?;
    let frame_options = validate_enum_option(
        &options.frame_options,
        "frameOptions",
        &["DENY", "SAMEORIGIN"],
        "\"DENY\", \"SAMEORIGIN\" or false",
    )?;
    let referrer_policy = validate_enum_option(
        &options.referrer_policy,
        "referrerPolicy",
        &REFERRER_POLICIES,
        "one of no-referrer, no-referrer-when-downgrade, origin, origin-when-cross-origin, same-origin, strict-origin, strict-origin-when-cross-origin, unsafe-url or false",
    )?;
    let permissions_policy =
        validate_string_option(&options.permissions_policy, "permissionsPolicy")?;
    let cross_origin_opener_policy = validate_enum_option(
        &options.cross_origin_opener_policy,
        "crossOriginOpenerPolicy",
        &["same-origin", "same-origin-allow-popups", "unsafe-none"],
        "\"same-origin\", \"same-origin-allow-popups\", \"unsafe-none\" or false",
    )?;
    let hsts = match options.hsts {
        None => None,
        Some(hsts) => {
            if !(0..=63_072_000).contains(&hsts.max_age_sec) {
                return Err(security_invalid(
                    "hsts",
                    "false or an object {maxAgeSec, includeSubDomains?, preload?} with maxAgeSec an integer between 0 and 63072000",
                ));
            }
            if hsts.preload && (!hsts.include_sub_domains || hsts.max_age_sec < 31_536_000) {
                return Err(security_invalid(
                    "hsts",
                    "preload only with includeSubDomains true and maxAgeSec at least 31536000",
                ));
            }
            let mut value = format!("max-age={}", hsts.max_age_sec);
            if hsts.include_sub_domains {
                value.push_str("; includeSubDomains");
            }
            if hsts.preload {
                value.push_str("; preload");
            }
            Some(value)
        }
    };
    let content_type_options = options.content_type_options;
    Ok(Box::new(move |_request, next| {
        let mut response = next()?;
        if let Some(value) = &content_security_policy {
            set_header(&mut response, "content-security-policy", value.clone());
        }
        if let Some(value) = &frame_options {
            set_header(&mut response, "x-frame-options", value.clone());
        }
        if let Some(value) = &referrer_policy {
            set_header(&mut response, "referrer-policy", value.clone());
        }
        if let Some(value) = &permissions_policy {
            set_header(&mut response, "permissions-policy", value.clone());
        }
        if let Some(value) = &cross_origin_opener_policy {
            set_header(&mut response, "cross-origin-opener-policy", value.clone());
        }
        if content_type_options {
            set_header(
                &mut response,
                "x-content-type-options",
                "nosniff".to_string(),
            );
        }
        if let Some(value) = &hsts {
            set_header(&mut response, "strict-transport-security", value.clone());
        }
        Ok(response)
    }))
}
