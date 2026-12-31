//! Slice 17: security-headers middleware. Deterministic defaults,
//! identical in the TypeScript edition. Handler-set headers (any
//! case) are never overwritten. No dependencies.
//!
//! Defaults:
//!   content-security-policy: frame-ancestors 'none'
//!   cross-origin-opener-policy: same-origin
//!   cross-origin-resource-policy: same-origin
//!   referrer-policy: no-referrer
//!   x-content-type-options: nosniff
//!   x-frame-options: DENY
//! strict-transport-security and permissions-policy are opt-in only
//! (HSTS belongs on HTTPS responses). `Some(None)` omits a header;
//! outer `None` means "use the default" (or stay unset, for opt-ins).

use crate::error::{ErrorCode, KianError, Result};
use crate::router::{Middleware, Response};

/// One option: outer `None` = default/unset, `Some(None)` = omit,
/// `Some(Some(value))` = use this value.
pub type HeaderOption = Option<Option<String>>;

#[derive(Debug, Clone, Default)]
pub struct SecurityHeadersOptions {
    pub content_security_policy: HeaderOption,
    pub cross_origin_opener_policy: HeaderOption,
    pub cross_origin_resource_policy: HeaderOption,
    pub permissions_policy: HeaderOption,
    pub referrer_policy: HeaderOption,
    pub strict_transport_security: HeaderOption,
    pub x_content_type_options: HeaderOption,
    pub x_frame_options: HeaderOption,
    /// Extra headers, lowercase-normalized; must not collide with managed names.
    pub extra_headers: Vec<(String, String)>,
}

fn invalid(key: &str, message: String) -> KianError {
    KianError::new(ErrorCode::SecurityHeadersInvalid, message)
        .with_remediation(
            "Use an allowed value without CR/LF (max 512 chars), or omit the header.",
        )
        .with_detail("key", key)
}

fn allowed_values(key: &str) -> Option<&'static [&'static str]> {
    match key {
        "crossOriginOpenerPolicy" => {
            Some(&["same-origin", "same-origin-allow-popups", "unsafe-none"])
        }
        "crossOriginResourcePolicy" => Some(&["same-origin", "same-site", "cross-origin"]),
        "referrerPolicy" => Some(&[
            "no-referrer",
            "no-referrer-when-downgrade",
            "origin",
            "origin-when-cross-origin",
            "same-origin",
            "strict-origin",
            "strict-origin-when-cross-origin",
            "unsafe-url",
        ]),
        "xContentTypeOptions" => Some(&["nosniff"]),
        "xFrameOptions" => Some(&["DENY", "SAMEORIGIN"]),
        _ => None,
    }
}

fn validate_value(key: &str, value: &str) -> Result<String> {
    if value.trim().is_empty() || value.len() > 512 || value.contains(['\r', '\n']) {
        return Err(invalid(key, format!("Invalid {key} option.")));
    }
    let trimmed = value.trim();
    if let Some(allowed) = allowed_values(key) {
        if !allowed
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(trimmed))
        {
            return Err(invalid(key, format!("Invalid {key} option: \"{trimmed}\".")));
        }
    }
    Ok(trimmed.to_string())
}

fn is_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.'
                        | b'^' | b'_' | b'`' | b'|' | b'~'
                )
        })
}

/// Resolved security headers for the options, sorted by name
/// ascending. Errors with `security_headers.invalid` (detail key =
/// the offending option) on invalid config, at construction time.
pub fn security_headers(options: &SecurityHeadersOptions) -> Result<Vec<(String, String)>> {
    let defaults: [(&str, &str, &HeaderOption, &str); 6] = [
        (
            "contentSecurityPolicy",
            "content-security-policy",
            &options.content_security_policy,
            "frame-ancestors 'none'",
        ),
        (
            "crossOriginOpenerPolicy",
            "cross-origin-opener-policy",
            &options.cross_origin_opener_policy,
            "same-origin",
        ),
        (
            "crossOriginResourcePolicy",
            "cross-origin-resource-policy",
            &options.cross_origin_resource_policy,
            "same-origin",
        ),
        (
            "referrerPolicy",
            "referrer-policy",
            &options.referrer_policy,
            "no-referrer",
        ),
        (
            "xContentTypeOptions",
            "x-content-type-options",
            &options.x_content_type_options,
            "nosniff",
        ),
        (
            "xFrameOptions",
            "x-frame-options",
            &options.x_frame_options,
            "DENY",
        ),
    ];
    let opt_ins: [(&str, &str, &HeaderOption); 2] = [
        (
            "permissionsPolicy",
            "permissions-policy",
            &options.permissions_policy,
        ),
        (
            "strictTransportSecurity",
            "strict-transport-security",
            &options.strict_transport_security,
        ),
    ];
    let mut resolved: Vec<(String, String)> = Vec::new();
    for (key, name, value, fallback) in defaults {
        match value {
            None => resolved.push((name.to_string(), fallback.to_string())),
            Some(None) => {}
            Some(Some(value)) => resolved.push((name.to_string(), validate_value(key, value)?)),
        }
    }
    for (key, name, value) in opt_ins {
        if let Some(Some(value)) = value {
            resolved.push((name.to_string(), validate_value(key, value)?));
        }
    }
    let mut seen: Vec<String> = Vec::new();
    for (raw_name, raw_value) in &options.extra_headers {
        let name = raw_name.to_ascii_lowercase();
        if !is_header_name(raw_name)
            || seen.contains(&name)
            || resolved.iter().any(|(existing, _)| existing == &name)
        {
            return Err(invalid(
                "extraHeaders",
                format!("Invalid extraHeaders name: \"{raw_name}\"."),
            ));
        }
        seen.push(name.clone());
        resolved.push((name, validate_value("extraHeaders", raw_value)?));
    }
    resolved.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(resolved)
}

/// Applies the resolved headers to every response (any method or
/// status), never overwriting a header the handler already set
/// (compared case-insensitively). Invalid options fail here, at
/// construction.
pub fn security_headers_middleware(options: SecurityHeadersOptions) -> Result<Middleware> {
    let resolved = security_headers(&options)?;
    Ok(Box::new(move |_req, next| {
        let response = next()?;
        let mut headers = response.headers.clone();
        for (name, value) in &resolved {
            if !headers
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case(name))
            {
                headers.push((name.clone(), value.clone()));
            }
        }
        Ok(Response {
            status: response.status,
            headers,
            body: response.body,
        })
    }))
}
