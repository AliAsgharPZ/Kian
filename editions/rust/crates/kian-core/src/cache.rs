//! Slice 12 (part 1): in-memory LRU cache with per-entry TTL and
//! exact hit/miss/eviction/expiration statistics. Observable behavior
//! matches the TypeScript edition; zero external dependencies.

use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{ErrorCode, KianError, Result};

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::CacheInvalid,
        format!("Invalid cache: \"{key}\" must be {expected}."),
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

/// Key grammar shared with the rate limiter: 1..512 code points, no
/// control characters (U+0000..U+001F, U+007F).
pub(crate) fn is_valid_key(key: &str) -> bool {
    let count = key.chars().count();
    (1..=512).contains(&count) && !key.chars().any(|c| (c as u32) <= 0x1f || c == '\u{7f}')
}

const KEY_EXPECTED: &str = "a string of 1 to 512 characters without control characters";
const TTL_EXPECTED: &str = "an integer between 0 and 2147483647";

fn validate_key(key: &str) -> Result<()> {
    if is_valid_key(key) {
        Ok(())
    } else {
        Err(invalid("key", KEY_EXPECTED))
    }
}

fn validate_ttl(ttl_ms: Option<i64>, key: &str) -> Result<()> {
    match ttl_ms {
        Some(ttl) if !(0..=2_147_483_647).contains(&ttl) => Err(invalid(key, TTL_EXPECTED)),
        _ => Ok(()),
    }
}

/// Construction options. `None` max_entries = 1000; `None` or 0
/// default_ttl_ms = entries never expire by default. Values are i64
/// so out-of-range input is a structured error, not unrepresentable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryCacheOptions {
    pub max_entries: Option<i64>,
    pub default_ttl_ms: Option<i64>,
}

impl MemoryCacheOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_entries(mut self, max_entries: i64) -> Self {
        self.max_entries = Some(max_entries);
        self
    }

    pub fn with_default_ttl_ms(mut self, default_ttl_ms: i64) -> Self {
        self.default_ttl_ms = Some(default_ttl_ms);
        self
    }
}

/// Exact counters since construction. `sets` includes remember()
/// stores; `deletes` counts successful delete() calls only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub sets: u64,
    pub evictions: u64,
    pub expirations: u64,
    pub deletes: u64,
}

struct Entry<V> {
    key: String,
    value: V,
    /// Absolute ms instant at which the entry expires (now >= this);
    /// `None` never expires.
    expires_at_ms: Option<i64>,
}

struct Inner<V> {
    /// Least recently used first, most recently used last.
    entries: Vec<Entry<V>>,
    stats: CacheStats,
}

impl<V> Inner<V> {
    fn position(&self, key: &str) -> Option<usize> {
        self.entries.iter().position(|entry| entry.key == key)
    }

    fn is_expired(entry: &Entry<V>, now_ms: i64) -> bool {
        entry.expires_at_ms.is_some_and(|at| now_ms >= at)
    }

    /// Remove every expired entry, counting each once in expirations.
    fn prune_expired(&mut self, now_ms: i64) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|entry| !Self::is_expired(entry, now_ms));
        let removed = before - self.entries.len();
        self.stats.expirations += removed as u64;
        removed
    }

    /// If `key` holds an expired entry, remove and count it; returns
    /// true when a live entry remains under `key`.
    fn drop_if_expired(&mut self, key: &str, now_ms: i64) -> bool {
        match self.position(key) {
            Some(index) if Self::is_expired(&self.entries[index], now_ms) => {
                self.entries.remove(index);
                self.stats.expirations += 1;
                false
            }
            Some(_) => true,
            None => false,
        }
    }

    fn touch(&mut self, index: usize) {
        let entry = self.entries.remove(index);
        self.entries.push(entry);
    }

    /// Insert/replace as most-recently-used, then evict LRU entries
    /// while over capacity. Expired entries are pruned first so they
    /// count as expirations, never as evictions.
    fn store(
        &mut self,
        max_entries: usize,
        key: &str,
        value: V,
        expires_at_ms: Option<i64>,
        now_ms: i64,
    ) {
        self.prune_expired(now_ms);
        if let Some(index) = self.position(key) {
            self.entries.remove(index);
        }
        self.entries.push(Entry {
            key: key.to_string(),
            value,
            expires_at_ms,
        });
        self.stats.sets += 1;
        while self.entries.len() > max_entries {
            self.entries.remove(0);
            self.stats.evictions += 1;
        }
    }
}

/// Thread-safe LRU cache: interior Mutex, shareable via `Arc`.
/// The clock returns milliseconds since the epoch.
pub struct MemoryCache<V> {
    inner: Mutex<Inner<V>>,
    max_entries: usize,
    default_ttl_ms: Option<i64>,
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
}

impl<V> MemoryCache<V> {
    pub fn new(options: MemoryCacheOptions) -> Result<Self> {
        Self::with_clock(options, system_now_ms)
    }

    pub fn with_clock(
        options: MemoryCacheOptions,
        clock: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Result<Self> {
        let max_entries = options.max_entries.unwrap_or(1000);
        if !(1..=1_000_000).contains(&max_entries) {
            return Err(invalid("maxEntries", "an integer between 1 and 1000000"));
        }
        validate_ttl(options.default_ttl_ms, "defaultTtlMs")?;
        Ok(Self {
            inner: Mutex::new(Inner {
                entries: Vec::new(),
                stats: CacheStats::default(),
            }),
            max_entries: max_entries as usize,
            default_ttl_ms: options.default_ttl_ms,
            clock: Box::new(clock),
        })
    }

    fn expires_at(&self, ttl_ms: Option<i64>, now_ms: i64) -> Option<i64> {
        // Explicit ttl wins over the default; 0 (either place) means
        // never expires, so an explicit 0 overrides a default TTL.
        match ttl_ms.or(self.default_ttl_ms) {
            Some(ttl) if ttl > 0 => Some(now_ms.saturating_add(ttl)),
            _ => None,
        }
    }

    /// Insert or replace; replacing refreshes recency and expiry.
    pub fn set(&self, key: &str, value: V, ttl_ms: Option<i64>) -> Result<()> {
        validate_key(key)?;
        validate_ttl(ttl_ms, "ttlMs")?;
        let now_ms = (self.clock)();
        let expires_at_ms = self.expires_at(ttl_ms, now_ms);
        lock(&self.inner).store(self.max_entries, key, value, expires_at_ms, now_ms);
        Ok(())
    }

    /// Presence check with no hit/miss and no recency change. An
    /// expired entry is invisible and its expiration is counted here
    /// (first observation), exactly once.
    pub fn has(&self, key: &str) -> Result<bool> {
        validate_key(key)?;
        let now_ms = (self.clock)();
        Ok(lock(&self.inner).drop_if_expired(key, now_ms))
    }

    /// True only if a live entry was removed. Removing an expired
    /// entry counts an expiration and returns false.
    pub fn delete(&self, key: &str) -> Result<bool> {
        validate_key(key)?;
        let now_ms = (self.clock)();
        let mut inner = lock(&self.inner);
        if !inner.drop_if_expired(key, now_ms) {
            return Ok(false);
        }
        let index = inner.position(key).expect("live entry present");
        inner.entries.remove(index);
        inner.stats.deletes += 1;
        Ok(true)
    }

    /// Remove all entries; statistics are kept.
    pub fn clear(&self) {
        lock(&self.inner).entries.clear();
    }

    /// Live entry count (expired entries pruned first).
    pub fn size(&self) -> usize {
        let now_ms = (self.clock)();
        let mut inner = lock(&self.inner);
        inner.prune_expired(now_ms);
        inner.entries.len()
    }

    /// Live keys, least recently used first (expired pruned first).
    pub fn keys(&self) -> Vec<String> {
        let now_ms = (self.clock)();
        let mut inner = lock(&self.inner);
        inner.prune_expired(now_ms);
        inner
            .entries
            .iter()
            .map(|entry| entry.key.clone())
            .collect()
    }

    /// Remove expired entries; returns how many were removed now.
    pub fn prune(&self) -> usize {
        let now_ms = (self.clock)();
        lock(&self.inner).prune_expired(now_ms)
    }

    pub fn stats(&self) -> CacheStats {
        lock(&self.inner).stats
    }
}

impl<V: Clone> MemoryCache<V> {
    /// Hit refreshes recency and returns a clone; miss (absent or
    /// expired) returns None.
    pub fn get(&self, key: &str) -> Result<Option<V>> {
        validate_key(key)?;
        let now_ms = (self.clock)();
        let mut inner = lock(&self.inner);
        if !inner.drop_if_expired(key, now_ms) {
            inner.stats.misses += 1;
            return Ok(None);
        }
        let index = inner.position(key).expect("live entry present");
        inner.touch(index);
        inner.stats.hits += 1;
        Ok(Some(
            inner.entries.last().expect("touched entry").value.clone(),
        ))
    }

    /// Return the cached value on hit (loader not called); on miss
    /// run the loader WITHOUT the lock held (re-entrant cache use
    /// inside the loader cannot deadlock), store and return its
    /// value. A loader error propagates unchanged and stores nothing;
    /// the miss is still counted. Key and TTL are validated before
    /// the loader runs.
    pub fn remember(
        &self,
        key: &str,
        ttl_ms: Option<i64>,
        loader: impl FnOnce() -> Result<V>,
    ) -> Result<V> {
        validate_key(key)?;
        validate_ttl(ttl_ms, "ttlMs")?;
        {
            let now_ms = (self.clock)();
            let mut inner = lock(&self.inner);
            if inner.drop_if_expired(key, now_ms) {
                let index = inner.position(key).expect("live entry present");
                inner.touch(index);
                inner.stats.hits += 1;
                return Ok(inner.entries.last().expect("touched entry").value.clone());
            }
            inner.stats.misses += 1;
        }
        let value = loader()?;
        let now_ms = (self.clock)();
        let expires_at_ms = self.expires_at(ttl_ms, now_ms);
        lock(&self.inner).store(self.max_entries, key, value.clone(), expires_at_ms, now_ms);
        Ok(value)
    }
}
