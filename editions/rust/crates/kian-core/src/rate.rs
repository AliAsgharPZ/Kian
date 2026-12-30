//! Slice 12 (part 2): fixed-window rate limiter and its HTTP
//! middleware. Observable behavior matches the TypeScript edition;
//! zero external dependencies.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::cache::is_valid_key;
use crate::error::{ErrorCode, KianError, Result};
use crate::problem::problem_response;
use crate::router::{Middleware, Response};

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::RateInvalid,
        format!("Invalid rate limit: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn system_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn validate_key(key: &str) -> Result<()> {
    if is_valid_key(key) {
        Ok(())
    } else {
        Err(invalid(
            "key",
            "a string of 1 to 512 characters without control characters",
        ))
    }
}

/// Outcome of a check/peek. `reset_at_ms` is the end of the current
/// window; `retry_after_ms` is 0 when allowed and the exact wait
/// until the window resets when denied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitDecision {
    pub allowed: bool,
    pub limit: u64,
    pub remaining: u64,
    pub retry_after_ms: i64,
    pub reset_at_ms: i64,
}

#[derive(Clone, Copy)]
struct Window {
    start_ms: i64,
    used: u64,
}

/// Fixed-window limiter: each key's window anchors at its first
/// consumed request and resets once `now >= start + window_ms`.
/// Interior Mutex, shareable via `Arc`. The clock returns
/// milliseconds since the epoch.
pub struct RateLimiter {
    limit: u64,
    window_ms: i64,
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
    windows: Mutex<HashMap<String, Window>>,
}

impl RateLimiter {
    pub fn new(limit: i64, window_ms: i64) -> Result<Self> {
        Self::with_clock(limit, window_ms, system_now_ms)
    }

    pub fn with_clock(
        limit: i64,
        window_ms: i64,
        clock: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Result<Self> {
        if !(1..=1_000_000).contains(&limit) {
            return Err(invalid("limit", "an integer between 1 and 1000000"));
        }
        if !(1..=86_400_000).contains(&window_ms) {
            return Err(invalid("windowMs", "an integer between 1 and 86400000"));
        }
        Ok(Self {
            limit: limit as u64,
            window_ms,
            clock: Box::new(clock),
            windows: Mutex::new(HashMap::new()),
        })
    }

    fn reset_at(&self, window: Window) -> i64 {
        window.start_ms.saturating_add(self.window_ms)
    }

    fn is_live(&self, window: Window, now_ms: i64) -> bool {
        now_ms < self.reset_at(window)
    }

    /// `allowed` is explicit: a check that consumes the last unit is
    /// allowed with remaining 0, while a peek at a full window is not.
    fn decision(&self, window: Window, now_ms: i64, allowed: bool) -> RateLimitDecision {
        let reset_at_ms = self.reset_at(window);
        RateLimitDecision {
            allowed,
            limit: self.limit,
            remaining: self.limit.saturating_sub(window.used),
            retry_after_ms: if allowed {
                0
            } else {
                reset_at_ms.saturating_sub(now_ms)
            },
            reset_at_ms,
        }
    }

    /// Consume one unit for `key` if the current window allows it.
    /// A denied check consumes nothing.
    pub fn check(&self, key: &str) -> Result<RateLimitDecision> {
        validate_key(key)?;
        let now_ms = (self.clock)();
        let mut windows = lock(&self.windows);
        let window = match windows.get(key).copied() {
            Some(window) if self.is_live(window, now_ms) => window,
            _ => Window {
                start_ms: now_ms,
                used: 0,
            },
        };
        if window.used >= self.limit {
            windows.insert(key.to_string(), window);
            return Ok(self.decision(window, now_ms, false));
        }
        let consumed = Window {
            used: window.used + 1,
            ..window
        };
        windows.insert(key.to_string(), consumed);
        Ok(self.decision(consumed, now_ms, true))
    }

    /// The decision `check` would report, without consuming and
    /// without creating or dropping a window. With no live window:
    /// allowed, full limit remaining, reset at `now + window_ms`.
    pub fn peek(&self, key: &str) -> Result<RateLimitDecision> {
        validate_key(key)?;
        let now_ms = (self.clock)();
        let windows = lock(&self.windows);
        match windows.get(key).copied() {
            Some(window) if self.is_live(window, now_ms) => {
                Ok(self.decision(window, now_ms, window.used < self.limit))
            }
            _ => Ok(RateLimitDecision {
                allowed: true,
                limit: self.limit,
                remaining: self.limit,
                retry_after_ms: 0,
                reset_at_ms: now_ms.saturating_add(self.window_ms),
            }),
        }
    }

    /// Drop `key`'s window. True only if a live window was dropped
    /// (an expired window is removed and reads as absent, mirroring
    /// cache delete).
    pub fn reset(&self, key: &str) -> Result<bool> {
        validate_key(key)?;
        let now_ms = (self.clock)();
        let mut windows = lock(&self.windows);
        match windows.remove(key) {
            Some(window) => Ok(self.is_live(window, now_ms)),
            None => Ok(false),
        }
    }

    /// Drop expired windows; returns how many were removed.
    pub fn prune(&self) -> usize {
        let now_ms = (self.clock)();
        let mut windows = lock(&self.windows);
        let before = windows.len();
        windows.retain(|_, window| self.is_live(*window, now_ms));
        before - windows.len()
    }

    /// Live window count (expired windows pruned first).
    pub fn size(&self) -> usize {
        self.prune();
        lock(&self.windows).len()
    }
}

/// Middleware options. With `header`, the bucket key is the first
/// header of that name (case-insensitive), trimmed; without it, the
/// `auth.subject` context value. Missing/empty/invalid keys fall
/// back to `anonymous`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RateLimitOptions {
    pub header: Option<String>,
}

impl RateLimitOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_header(mut self, header: impl Into<String>) -> Self {
        self.header = Some(header.into());
        self
    }
}

/// RFC 9110 token: the grammar of an HTTP field name.
fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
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

fn ceil_div(value: i64, divisor: i64) -> i64 {
    value.div_euclid(divisor) + i64::from(value.rem_euclid(divisor) > 0)
}

fn set_header(response: &mut Response, name: &str, value: String) {
    response
        .headers
        .retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
    response.headers.push((name.to_string(), value));
}

fn set_rate_headers(response: &mut Response, decision: &RateLimitDecision) {
    set_header(response, "x-ratelimit-limit", decision.limit.to_string());
    set_header(
        response,
        "x-ratelimit-remaining",
        decision.remaining.to_string(),
    );
    set_header(
        response,
        "x-ratelimit-reset",
        ceil_div(decision.reset_at_ms, 1000).to_string(),
    );
}

/// Rate-limit middleware. Allowed requests run the rest of the chain
/// and gain `x-ratelimit-*` headers (overwriting the handler's);
/// a thrown error propagates unchanged with the unit consumed.
/// Denied requests never call next: they return the slice-5 problem
/// response (429, `rate.limited`) plus `retry-after` and the
/// `x-ratelimit-*` headers, so Retry-After reaches the wire.
pub fn rate_limit_middleware(
    limiter: Arc<RateLimiter>,
    options: RateLimitOptions,
) -> Result<Middleware> {
    if let Some(header) = &options.header {
        if !is_valid_header_name(header) {
            return Err(invalid("header", "a valid HTTP header name"));
        }
    }
    Ok(Box::new(move |request, next| {
        let resolved = match &options.header {
            Some(header) => request
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(header))
                .map(|(_, value)| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            None => request
                .context_get("auth.subject")
                .filter(|subject| !subject.is_empty()),
        };
        // Client-supplied values never throw: anything outside the
        // key grammar shares the anonymous bucket.
        let key = match resolved {
            Some(value) if is_valid_key(&value) => value,
            _ => "anonymous".to_string(),
        };
        let decision = limiter.check(&key)?;
        if decision.allowed {
            let mut response = next()?;
            set_rate_headers(&mut response, &decision);
            Ok(response)
        } else {
            let error = KianError::new(ErrorCode::RateLimited, "Rate limit exceeded.");
            let mut response = problem_response(&error, Some(&request.request_id));
            let retry_after = ceil_div(decision.retry_after_ms, 1000).max(1);
            set_header(&mut response, "retry-after", retry_after.to_string());
            set_rate_headers(&mut response, &decision);
            Ok(response)
        }
    }))
}
