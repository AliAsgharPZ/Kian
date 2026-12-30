//! Slice 13 (part 1): in-process event bus with one-segment wildcard
//! patterns. Observable behavior matches the TypeScript edition;
//! zero external dependencies.

use std::sync::{Arc, Mutex, MutexGuard};

use crate::error::{ErrorCode, KianError, Result};
use crate::schema::Value;

const NAME_EXPECTED: &str = "a dotted lowercase name like \"user.created\" (segments of [a-z0-9_-] starting with a letter, or \"*\", max 128 chars)";

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::EventInvalid,
        format!("Invalid event: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One handler failure from an emit, in registration order. A
/// KianError keeps its code and message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventFailure {
    pub code: String,
    pub message: String,
}

/// Emit outcome: how many handlers completed, and every failure.
/// Emit itself only errors on an invalid event name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmitResult {
    pub delivered: usize,
    pub failures: Vec<EventFailure>,
}

type Handler = Arc<dyn Fn(&Value) -> Result<()> + Send + Sync>;

struct Listener {
    id: u64,
    pattern: String,
    segments: Vec<String>,
    once: bool,
    handler: Handler,
}

#[derive(Default)]
struct Inner {
    next_id: u64,
    /// Registration order.
    listeners: Vec<Listener>,
}

/// Dot-segment name: each segment `*` or `[a-z][a-z0-9_-]*`, whole
/// name 1..128 chars, no empty segment. Emitted names may not
/// contain `*`.
fn validate_name(name: &str, allow_wildcard: bool) -> Result<Vec<String>> {
    let valid = (1..=128).contains(&name.chars().count())
        && name.split('.').all(|segment| {
            if segment == "*" {
                return allow_wildcard;
            }
            let mut chars = segment.chars();
            matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
                && chars
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        });
    if valid {
        Ok(name.split('.').map(str::to_string).collect())
    } else {
        Err(invalid("event", NAME_EXPECTED))
    }
}

/// Thread-safe event bus: interior Mutex; handlers are cloned out
/// before running, so re-entrant on/off/emit inside a handler
/// cannot deadlock. Subscription ids start at 1, increase, and are
/// never reused.
pub struct EventBus {
    inner: Mutex<Inner>,
    max_listeners: usize,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    /// Default limit: 100 listeners per exact pattern.
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            max_listeners: 100,
        }
    }

    pub fn with_max_listeners(max_listeners: i64) -> Result<Self> {
        if !(1..=10_000).contains(&max_listeners) {
            return Err(invalid("maxListeners", "an integer between 1 and 10000"));
        }
        Ok(Self {
            inner: Mutex::new(Inner::default()),
            max_listeners: max_listeners as usize,
        })
    }

    fn subscribe(
        &self,
        pattern: &str,
        once: bool,
        handler: impl Fn(&Value) -> Result<()> + Send + Sync + 'static,
    ) -> Result<u64> {
        let segments = validate_name(pattern, true)?;
        let mut inner = lock(&self.inner);
        let existing = inner
            .listeners
            .iter()
            .filter(|listener| listener.pattern == pattern)
            .count();
        if existing >= self.max_listeners {
            return Err(invalid(
                "maxListeners",
                &format!("at most {} listeners per event", self.max_listeners),
            ));
        }
        inner.next_id += 1;
        let id = inner.next_id;
        inner.listeners.push(Listener {
            id,
            pattern: pattern.to_string(),
            segments,
            once,
            handler: Arc::new(handler),
        });
        Ok(id)
    }

    /// Register a handler for `pattern` (`*` matches exactly one
    /// segment; segment counts must be equal). Returns the
    /// subscription id.
    pub fn on(
        &self,
        pattern: &str,
        handler: impl Fn(&Value) -> Result<()> + Send + Sync + 'static,
    ) -> Result<u64> {
        self.subscribe(pattern, false, handler)
    }

    /// Like `on`, but the listener is removed before its handler
    /// runs, so a re-entrant emit cannot retrigger it.
    pub fn once(
        &self,
        pattern: &str,
        handler: impl Fn(&Value) -> Result<()> + Send + Sync + 'static,
    ) -> Result<u64> {
        self.subscribe(pattern, true, handler)
    }

    /// Remove a subscription by id; false for unknown or
    /// already-removed ids.
    pub fn off(&self, id: u64) -> bool {
        let mut inner = lock(&self.inner);
        match inner
            .listeners
            .iter()
            .position(|listener| listener.id == id)
        {
            Some(index) => {
                inner.listeners.remove(index);
                true
            }
            None => false,
        }
    }

    /// Run every matching handler from a snapshot taken at emit
    /// start, in registration order, sequentially, even if some
    /// fail. Listeners added during the emit are not called;
    /// listeners removed during the emit are still called from the
    /// snapshot (once listeners are removed up front, before any
    /// handler runs).
    pub fn emit(&self, event: &str, payload: &Value) -> Result<EmitResult> {
        let segments = validate_name(event, false)?;
        let snapshot: Vec<Handler> = {
            let mut inner = lock(&self.inner);
            let matching: Vec<(u64, bool, Handler)> = inner
                .listeners
                .iter()
                .filter(|listener| {
                    listener.segments.len() == segments.len()
                        && listener
                            .segments
                            .iter()
                            .zip(segments.iter())
                            .all(|(pattern, actual)| pattern == "*" || pattern == actual)
                })
                .map(|listener| (listener.id, listener.once, Arc::clone(&listener.handler)))
                .collect();
            let once_ids: Vec<u64> = matching
                .iter()
                .filter(|(_, once, _)| *once)
                .map(|(id, _, _)| *id)
                .collect();
            if !once_ids.is_empty() {
                inner
                    .listeners
                    .retain(|listener| !once_ids.contains(&listener.id));
            }
            matching
                .into_iter()
                .map(|(_, _, handler)| handler)
                .collect()
        };
        let mut result = EmitResult::default();
        for handler in &snapshot {
            match handler(payload) {
                Ok(()) => result.delivered += 1,
                Err(error) => result.failures.push(EventFailure {
                    code: error.code.as_str().to_string(),
                    message: error.message,
                }),
            }
        }
        Ok(result)
    }

    /// With a pattern: listeners registered for that exact pattern
    /// (validated). Without: total listeners.
    pub fn listener_count(&self, pattern: Option<&str>) -> Result<usize> {
        let inner = lock(&self.inner);
        match pattern {
            Some(pattern) => {
                validate_name(pattern, true)?;
                Ok(inner
                    .listeners
                    .iter()
                    .filter(|listener| listener.pattern == pattern)
                    .count())
            }
            None => Ok(inner.listeners.len()),
        }
    }

    /// Sorted unique patterns with at least one listener.
    pub fn event_names(&self) -> Vec<String> {
        let inner = lock(&self.inner);
        let mut names: Vec<String> = inner
            .listeners
            .iter()
            .map(|listener| listener.pattern.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Remove all listeners for `pattern`, or every listener when
    /// `None`. Returns how many were removed.
    pub fn clear(&self, pattern: Option<&str>) -> Result<usize> {
        if let Some(pattern) = pattern {
            validate_name(pattern, true)?;
        }
        let mut inner = lock(&self.inner);
        let before = inner.listeners.len();
        match pattern {
            Some(pattern) => inner
                .listeners
                .retain(|listener| listener.pattern != pattern),
            None => inner.listeners.clear(),
        }
        Ok(before - inner.listeners.len())
    }
}
