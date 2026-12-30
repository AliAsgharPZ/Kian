//! Slice 16: ETag / conditional requests. Strong ETags are FNV-1a 64
//! over the UTF-8 body bytes: `"<16 hex>-<byte length>"`, deterministic
//! and identical in the TypeScript edition. No dependencies.

use crate::error::{ErrorCode, KianError, Result};
use crate::router::{Method, Middleware, Response};

#[derive(Debug, Clone, Default)]
pub struct EtagOptions {
    /// Cache-Control value to set when the response has none.
    pub cache_control: Option<String>,
}

/// Strong ETag for a body: FNV-1a 64 of its UTF-8 bytes.
pub fn etag_for(body: &str) -> String {
    let bytes = body.as_bytes();
    let mut hash: u64 = 14695981039346656037;
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(1099511628211);
    }
    format!("\"{hash:016x}-{}\"", bytes.len())
}

fn opaque(tag: &str) -> &str {
    let trimmed = tag.trim();
    match trimmed.strip_prefix("W/") {
        Some(rest) => rest.trim(),
        None => trimmed,
    }
}

/// Weak comparison (RFC 9110): `W/` prefixes are ignored, `*` matches
/// any current representation, comma-separated lists match any entry.
/// Malformed entries simply do not match; never errors.
pub fn etag_matches(if_none_match: Option<&str>, etag: &str) -> bool {
    let Some(value) = if_none_match else {
        return false;
    };
    let target = opaque(etag);
    value.split(',').any(|entry| {
        let candidate = entry.trim();
        candidate == "*" || (!candidate.is_empty() && opaque(candidate) == target)
    })
}

fn validate_cache_control(value: &Option<String>) -> Result<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.trim().is_empty() || value.len() > 256 || value.contains(['\r', '\n']) {
        return Err(KianError::new(
            ErrorCode::EtagInvalid,
            "Invalid cacheControl option.",
        )
        .with_remediation(
            "Use a non-empty Cache-Control value without CR/LF, max 256 chars.",
        )
        .with_detail("key", "cacheControl"));
    }
    Ok(Some(value.trim().to_string()))
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// Conditional-request middleware. For GET 200 responses (the Rust
/// `Method` enum has no HEAD variant) it sets a strong `etag` (unless
/// the handler set one, which is respected) and the configured
/// `cache-control` (unless already present). When the request
/// `if-none-match` matches, it answers 304 with an empty body,
/// keeping only etag/cache-control (plus handler headers other than
/// content-type/content-length). Other methods and statuses pass
/// through untouched. Invalid options fail here, at construction.
pub fn etag_middleware(options: EtagOptions) -> Result<Middleware> {
    let cache_control = validate_cache_control(&options.cache_control)?;
    Ok(Box::new(move |req, next| {
        let response = next()?;
        if req.method != Method::Get || response.status != 200 {
            return Ok(response);
        }
        let mut headers = response.headers.clone();
        let etag = match header_value(&headers, "etag") {
            Some(existing) => existing.to_string(),
            None => {
                let etag = etag_for(&response.body);
                headers.push(("etag".to_string(), etag.clone()));
                etag
            }
        };
        if let Some(cache_control) = &cache_control {
            if header_value(&headers, "cache-control").is_none() {
                headers.push(("cache-control".to_string(), cache_control.clone()));
            }
        }
        if etag_matches(header_value(&req.headers, "if-none-match"), &etag) {
            headers.retain(|(key, _)| {
                !key.eq_ignore_ascii_case("content-type")
                    && !key.eq_ignore_ascii_case("content-length")
            });
            return Ok(Response {
                status: 304,
                headers,
                body: String::new(),
            });
        }
        Ok(Response {
            status: response.status,
            headers,
            body: response.body,
        })
    }))
}
