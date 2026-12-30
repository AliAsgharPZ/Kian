//! Slice 12 vectors: memory cache + rate limiting. Fake clocks make
//! every TTL/window boundary exact; vectors mirror the TS suite.

use std::cell::Cell;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use kian_core::{
    builtin_registry, error_status, rate_limit_middleware, CacheStats, ErrorCode, KianError,
    MemoryCache, MemoryCacheOptions, Method, RateLimitOptions, RateLimiter, Request, Response,
    BUILTIN_CAPABILITIES,
};

fn fake_clock(start_ms: i64) -> (Arc<AtomicI64>, impl Fn() -> i64 + Send + Sync) {
    let now = Arc::new(AtomicI64::new(start_ms));
    let clock_now = Arc::clone(&now);
    (now, move || clock_now.load(Ordering::SeqCst))
}

fn assert_invalid(err: &KianError, code: ErrorCode, message: &str, key: &str) {
    assert_eq!(err.code, code, "{err:?}");
    assert_eq!(err.message, message, "{err:?}");
    assert_eq!(err.details, vec![("key".to_string(), key.to_string())]);
    let expected = message
        .split_once(" must be ")
        .map(|(_, rest)| rest.trim_end_matches('.'))
        .expect("message shape");
    assert_eq!(
        err.remediation.as_deref(),
        Some(format!("Set \"{key}\" to {expected}.").as_str())
    );
}

// ---------------------------------------------------------------------
// MemoryCache basics
// ---------------------------------------------------------------------

#[test]
fn cache_set_get_has_delete_size_keys() {
    let cache = MemoryCache::<i64>::new(MemoryCacheOptions::new()).unwrap();
    assert_eq!(cache.size(), 0);
    assert_eq!(cache.get("a").unwrap(), None);
    cache.set("a", 1, None).unwrap();
    cache.set("b", 2, None).unwrap();
    assert_eq!(cache.get("a").unwrap(), Some(1));
    assert!(cache.has("b").unwrap());
    assert!(!cache.has("missing").unwrap());
    assert_eq!(cache.size(), 2);
    // get("a") refreshed it: LRU -> MRU is b, a.
    assert_eq!(cache.keys(), vec!["b", "a"]);
    assert!(cache.delete("a").unwrap());
    assert!(!cache.delete("a").unwrap());
    assert_eq!(cache.size(), 1);
    assert_eq!(cache.keys(), vec!["b"]);
}

#[test]
fn cache_lru_eviction_with_get_and_set_refresh() {
    let cache = MemoryCache::<i64>::new(MemoryCacheOptions::new().with_max_entries(3)).unwrap();
    cache.set("a", 1, None).unwrap();
    cache.set("b", 2, None).unwrap();
    cache.set("c", 3, None).unwrap();
    assert_eq!(cache.get("a").unwrap(), Some(1)); // order b, c, a
    cache.set("d", 4, None).unwrap(); // evicts b
    assert_eq!(cache.keys(), vec!["c", "a", "d"]);
    assert_eq!(cache.get("b").unwrap(), None);
    cache.set("c", 30, None).unwrap(); // replace refreshes: a, d, c
    assert_eq!(cache.keys(), vec!["a", "d", "c"]);
    cache.set("e", 5, None).unwrap(); // evicts a
    assert_eq!(cache.keys(), vec!["d", "c", "e"]);
    assert_eq!(cache.get("c").unwrap(), Some(30));
    let stats = cache.stats();
    assert_eq!(stats.evictions, 2);
    assert_eq!(stats.sets, 6);
}

#[test]
fn cache_has_does_not_refresh_recency_or_stats() {
    let cache = MemoryCache::<i64>::new(MemoryCacheOptions::new().with_max_entries(2)).unwrap();
    cache.set("a", 1, None).unwrap();
    cache.set("b", 2, None).unwrap();
    assert!(cache.has("a").unwrap());
    cache.set("c", 3, None).unwrap(); // a still LRU: evicted
    assert_eq!(cache.keys(), vec!["b", "c"]);
    let stats = cache.stats();
    assert_eq!(stats.hits, 0);
    assert_eq!(stats.misses, 0);
}

#[test]
fn cache_ttl_expiry_at_exact_boundary() {
    let (now, clock) = fake_clock(1_000);
    let cache = MemoryCache::<i64>::with_clock(MemoryCacheOptions::new(), clock).unwrap();
    cache.set("a", 1, Some(500)).unwrap();
    now.store(1_499, Ordering::SeqCst);
    assert_eq!(cache.get("a").unwrap(), Some(1));
    now.store(1_500, Ordering::SeqCst); // now >= setTime + ttl
    assert_eq!(cache.get("a").unwrap(), None);
    assert!(!cache.has("a").unwrap());
    assert_eq!(cache.size(), 0);
    let stats = cache.stats();
    assert_eq!(stats.hits, 1);
    assert_eq!(stats.misses, 1);
    assert_eq!(stats.expirations, 1);
}

#[test]
fn cache_default_ttl_vs_explicit_zero_vs_explicit_ttl() {
    let (now, clock) = fake_clock(0);
    let cache =
        MemoryCache::<i64>::with_clock(MemoryCacheOptions::new().with_default_ttl_ms(100), clock)
            .unwrap();
    cache.set("default", 1, None).unwrap();
    cache.set("never", 2, Some(0)).unwrap(); // explicit 0 overrides default
    cache.set("long", 3, Some(1_000)).unwrap();
    now.store(100, Ordering::SeqCst);
    assert_eq!(cache.keys(), vec!["never", "long"]);
    now.store(1_000, Ordering::SeqCst);
    assert_eq!(cache.keys(), vec!["never"]);
    assert_eq!(cache.stats().expirations, 2);

    // Default 0 = never expires.
    let (now, clock) = fake_clock(0);
    let cache =
        MemoryCache::<i64>::with_clock(MemoryCacheOptions::new().with_default_ttl_ms(0), clock)
            .unwrap();
    cache.set("a", 1, None).unwrap();
    now.store(10_000_000, Ordering::SeqCst);
    assert_eq!(cache.get("a").unwrap(), Some(1));
}

#[test]
fn cache_replacing_refreshes_expiry() {
    let (now, clock) = fake_clock(0);
    let cache = MemoryCache::<i64>::with_clock(MemoryCacheOptions::new(), clock).unwrap();
    cache.set("a", 1, Some(100)).unwrap();
    now.store(90, Ordering::SeqCst);
    cache.set("a", 2, Some(100)).unwrap();
    now.store(150, Ordering::SeqCst);
    assert_eq!(cache.get("a").unwrap(), Some(2));
    now.store(190, Ordering::SeqCst);
    assert_eq!(cache.get("a").unwrap(), None);
}

#[test]
fn cache_expired_invisible_expirations_counted_once_prune_count() {
    let (now, clock) = fake_clock(0);
    let cache = MemoryCache::<i64>::with_clock(MemoryCacheOptions::new(), clock).unwrap();
    cache.set("a", 1, Some(10)).unwrap();
    cache.set("b", 2, Some(10)).unwrap();
    cache.set("c", 3, None).unwrap();
    now.store(10, Ordering::SeqCst);
    assert!(!cache.has("a").unwrap()); // first observation counts it
    assert_eq!(cache.stats().expirations, 1);
    assert!(!cache.delete("a").unwrap()); // already gone, no double count
    assert_eq!(cache.stats().expirations, 1);
    assert_eq!(cache.prune(), 1); // only b remains to prune
    assert_eq!(cache.prune(), 0);
    assert_eq!(cache.keys(), vec!["c"]);
    assert_eq!(cache.stats().expirations, 2);
    assert_eq!(cache.stats().deletes, 0);
}

#[test]
fn cache_delete_expired_returns_false_counts_expiration() {
    let (now, clock) = fake_clock(0);
    let cache = MemoryCache::<i64>::with_clock(MemoryCacheOptions::new(), clock).unwrap();
    cache.set("a", 1, Some(10)).unwrap();
    now.store(10, Ordering::SeqCst);
    assert!(!cache.delete("a").unwrap());
    let stats = cache.stats();
    assert_eq!(stats.expirations, 1);
    assert_eq!(stats.deletes, 0);
}

#[test]
fn cache_stats_exact_after_scripted_sequence() {
    let (now, clock) = fake_clock(0);
    let cache =
        MemoryCache::<i64>::with_clock(MemoryCacheOptions::new().with_max_entries(2), clock)
            .unwrap();
    cache.set("a", 1, Some(50)).unwrap(); // sets 1
    cache.set("b", 2, None).unwrap(); // sets 2
    assert_eq!(cache.get("a").unwrap(), Some(1)); // hits 1, order b a
    assert_eq!(cache.get("zz").unwrap(), None); // misses 1
    cache.set("c", 3, None).unwrap(); // sets 3, evicts b
    now.store(50, Ordering::SeqCst);
    assert_eq!(cache.get("a").unwrap(), None); // misses 2, expirations 1
    assert!(cache.delete("c").unwrap()); // deletes 1
    assert_eq!(
        cache.stats(),
        CacheStats {
            hits: 1,
            misses: 2,
            sets: 3,
            evictions: 1,
            expirations: 1,
            deletes: 1,
        }
    );
}

#[test]
fn cache_clear_keeps_stats() {
    let cache = MemoryCache::<i64>::new(MemoryCacheOptions::new()).unwrap();
    cache.set("a", 1, None).unwrap();
    assert_eq!(cache.get("a").unwrap(), Some(1));
    cache.clear();
    assert_eq!(cache.size(), 0);
    assert_eq!(cache.keys(), Vec::<String>::new());
    let stats = cache.stats();
    assert_eq!(stats.sets, 1);
    assert_eq!(stats.hits, 1);
}

#[test]
fn cache_remember_hit_miss_and_loader_error_not_cached() {
    let cache = MemoryCache::<i64>::new(MemoryCacheOptions::new()).unwrap();
    let calls = Cell::new(0);
    let value = cache
        .remember("a", None, || {
            calls.set(calls.get() + 1);
            Ok(7)
        })
        .unwrap();
    assert_eq!(value, 7);
    let value = cache
        .remember("a", None, || {
            calls.set(calls.get() + 1);
            Ok(8)
        })
        .unwrap();
    assert_eq!(value, 7); // hit: loader not called again
    assert_eq!(calls.get(), 1);

    let err = cache
        .remember("b", None, || {
            Err(KianError::new(ErrorCode::HandlerError, "boom"))
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::HandlerError);
    assert_eq!(err.message, "boom");
    assert!(!cache.has("b").unwrap()); // nothing stored
    let stats = cache.stats();
    assert_eq!(stats.hits, 1);
    assert_eq!(stats.misses, 2);
    assert_eq!(stats.sets, 1);
}

#[test]
fn cache_remember_loader_reentrant_use_no_deadlock() {
    let cache = Arc::new(MemoryCache::<i64>::new(MemoryCacheOptions::new()).unwrap());
    let inner = Arc::clone(&cache);
    let value = cache
        .remember("outer", None, move || {
            inner.set("inner", 1, None)?;
            Ok(inner.get("inner")?.unwrap_or(0) + 1)
        })
        .unwrap();
    assert_eq!(value, 2);
    assert_eq!(cache.get("outer").unwrap(), Some(2));
}

#[test]
fn cache_remember_validates_before_loader() {
    let cache = MemoryCache::<i64>::new(MemoryCacheOptions::new()).unwrap();
    let called = Cell::new(false);
    let err = cache
        .remember("", None, || {
            called.set(true);
            Ok(1)
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::CacheInvalid);
    assert!(!called.get());
    assert_eq!(cache.stats().misses, 0);
}

#[test]
fn cache_invalid_options_exact_errors() {
    let err = MemoryCache::<i64>::new(MemoryCacheOptions::new().with_max_entries(0))
        .err()
        .unwrap();
    assert_invalid(
        &err,
        ErrorCode::CacheInvalid,
        "Invalid cache: \"maxEntries\" must be an integer between 1 and 1000000.",
        "maxEntries",
    );
    let err = MemoryCache::<i64>::new(MemoryCacheOptions::new().with_max_entries(1_000_001))
        .err()
        .unwrap();
    assert_eq!(err.detail("key"), Some("maxEntries"));
    let err = MemoryCache::<i64>::new(MemoryCacheOptions::new().with_default_ttl_ms(-1))
        .err()
        .unwrap();
    assert_invalid(
        &err,
        ErrorCode::CacheInvalid,
        "Invalid cache: \"defaultTtlMs\" must be an integer between 0 and 2147483647.",
        "defaultTtlMs",
    );
    let cache = MemoryCache::<i64>::new(MemoryCacheOptions::new()).unwrap();
    let err = cache.set("a", 1, Some(2_147_483_648)).unwrap_err();
    assert_invalid(
        &err,
        ErrorCode::CacheInvalid,
        "Invalid cache: \"ttlMs\" must be an integer between 0 and 2147483647.",
        "ttlMs",
    );
    assert_eq!(cache.size(), 0); // validated before any state change
}

#[test]
fn cache_invalid_keys_and_unicode_key() {
    let cache = MemoryCache::<i64>::new(MemoryCacheOptions::new()).unwrap();
    let message =
        "Invalid cache: \"key\" must be a string of 1 to 512 characters without control characters.";
    for bad in ["", &"x".repeat(513), "a\u{1}b", "a\u{7f}b", "a\nb"] {
        assert_invalid(
            &cache.set(bad, 1, None).unwrap_err(),
            ErrorCode::CacheInvalid,
            message,
            "key",
        );
        assert_eq!(cache.get(bad).unwrap_err().code, ErrorCode::CacheInvalid);
        assert_eq!(cache.has(bad).unwrap_err().code, ErrorCode::CacheInvalid);
        assert_eq!(cache.delete(bad).unwrap_err().code, ErrorCode::CacheInvalid);
    }
    // 512 multi-byte code points are fine.
    let unicode_key = "é".repeat(512);
    cache.set(&unicode_key, 9, None).unwrap();
    assert_eq!(cache.get(&unicode_key).unwrap(), Some(9));
    cache.set("کلید", 10, None).unwrap();
    assert_eq!(cache.get("کلید").unwrap(), Some(10));
}

// ---------------------------------------------------------------------
// RateLimiter
// ---------------------------------------------------------------------

#[test]
fn rate_validation_exact_errors() {
    let err = RateLimiter::new(0, 1_000).err().unwrap();
    assert_invalid(
        &err,
        ErrorCode::RateInvalid,
        "Invalid rate limit: \"limit\" must be an integer between 1 and 1000000.",
        "limit",
    );
    let err = RateLimiter::new(1_000_001, 1_000).err().unwrap();
    assert_eq!(err.detail("key"), Some("limit"));
    let err = RateLimiter::new(1, 0).err().unwrap();
    assert_invalid(
        &err,
        ErrorCode::RateInvalid,
        "Invalid rate limit: \"windowMs\" must be an integer between 1 and 86400000.",
        "windowMs",
    );
    let err = RateLimiter::new(1, 86_400_001).err().unwrap();
    assert_eq!(err.detail("key"), Some("windowMs"));
    let limiter = RateLimiter::new(1, 1_000).unwrap();
    assert_invalid(
        &limiter.check("").unwrap_err(),
        ErrorCode::RateInvalid,
        "Invalid rate limit: \"key\" must be a string of 1 to 512 characters without control characters.",
        "key",
    );
    assert_eq!(
        limiter.peek("a\u{2}b").unwrap_err().code,
        ErrorCode::RateInvalid
    );
    assert_eq!(limiter.reset("").unwrap_err().code, ErrorCode::RateInvalid);
}

#[test]
fn rate_consume_to_limit_then_denied_exact() {
    let (now, clock) = fake_clock(10_000);
    let limiter = RateLimiter::with_clock(3, 60_000, clock).unwrap();
    let d = limiter.check("k").unwrap();
    assert!(d.allowed);
    assert_eq!(d.limit, 3);
    assert_eq!(d.remaining, 2);
    assert_eq!(d.retry_after_ms, 0);
    assert_eq!(d.reset_at_ms, 70_000);
    now.store(20_000, Ordering::SeqCst);
    assert_eq!(limiter.check("k").unwrap().remaining, 1);
    let d = limiter.check("k").unwrap();
    assert!(d.allowed);
    assert_eq!(d.remaining, 0);
    assert_eq!(d.reset_at_ms, 70_000); // window anchored at first request
    now.store(25_000, Ordering::SeqCst);
    let d = limiter.check("k").unwrap();
    assert!(!d.allowed);
    assert_eq!(d.remaining, 0);
    assert_eq!(d.retry_after_ms, 45_000);
    assert_eq!(d.reset_at_ms, 70_000);
}

#[test]
fn rate_window_resets_at_boundary() {
    let (now, clock) = fake_clock(0);
    let limiter = RateLimiter::with_clock(1, 1_000, clock).unwrap();
    assert!(limiter.check("k").unwrap().allowed);
    now.store(999, Ordering::SeqCst);
    let d = limiter.check("k").unwrap();
    assert!(!d.allowed);
    assert_eq!(d.retry_after_ms, 1);
    now.store(1_000, Ordering::SeqCst); // now >= start + window
    let d = limiter.check("k").unwrap();
    assert!(d.allowed);
    assert_eq!(d.remaining, 0);
    assert_eq!(d.reset_at_ms, 2_000);
}

#[test]
fn rate_peek_does_not_consume_or_create_window() {
    let (_now, clock) = fake_clock(5_000);
    let limiter = RateLimiter::with_clock(2, 10_000, clock).unwrap();
    let d = limiter.peek("k").unwrap();
    assert!(d.allowed);
    assert_eq!(d.remaining, 2);
    assert_eq!(d.retry_after_ms, 0);
    assert_eq!(d.reset_at_ms, 15_000);
    assert_eq!(limiter.size(), 0); // peek created nothing
    limiter.check("k").unwrap();
    assert_eq!(limiter.peek("k").unwrap().remaining, 1);
    assert_eq!(limiter.peek("k").unwrap().remaining, 1);
    limiter.check("k").unwrap();
    let d = limiter.peek("k").unwrap();
    assert!(!d.allowed);
    assert_eq!(d.remaining, 0);
    assert_eq!(d.retry_after_ms, 10_000);
}

#[test]
fn rate_keys_independent_reset_prune_size() {
    let (now, clock) = fake_clock(0);
    let limiter = RateLimiter::with_clock(1, 1_000, clock).unwrap();
    assert!(limiter.check("a").unwrap().allowed);
    assert!(limiter.check("b").unwrap().allowed);
    assert!(!limiter.check("a").unwrap().allowed);
    assert_eq!(limiter.size(), 2);
    assert!(limiter.reset("a").unwrap());
    assert!(!limiter.reset("a").unwrap());
    assert!(limiter.check("a").unwrap().allowed);
    now.store(1_000, Ordering::SeqCst);
    assert_eq!(limiter.prune(), 2);
    assert_eq!(limiter.prune(), 0);
    assert_eq!(limiter.size(), 0);
    // Expired window reads as absent for reset.
    limiter.check("c").unwrap();
    now.store(2_000, Ordering::SeqCst);
    assert!(!limiter.reset("c").unwrap());
    assert_eq!(limiter.size(), 0);
}

// ---------------------------------------------------------------------
// rate_limit_middleware
// ---------------------------------------------------------------------

fn header<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

#[test]
fn rate_middleware_allowed_headers_exact_and_overwrite() {
    let (_now, clock) = fake_clock(1_700_000_000_123);
    let limiter = Arc::new(RateLimiter::with_clock(10, 60_000, clock).unwrap());
    let mw = rate_limit_middleware(limiter, RateLimitOptions::new()).unwrap();
    let request = Request::new(Method::Get, "/x");
    let next = || {
        let mut response = Response::new(200, "ok");
        response
            .headers
            .push(("x-ratelimit-limit".to_string(), "999".to_string()));
        Ok(response)
    };
    let response = mw(&request, &next).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(header(&response, "x-ratelimit-limit"), Some("10"));
    assert_eq!(header(&response, "x-ratelimit-remaining"), Some("9"));
    // resetAtMs = 1700000060123 -> ceil(/1000) = 1700000061
    assert_eq!(header(&response, "x-ratelimit-reset"), Some("1700000061"));
    assert_eq!(
        response
            .headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("x-ratelimit-limit"))
            .count(),
        1
    );
}

#[test]
fn rate_middleware_denied_429_problem_exact_next_not_called() {
    let (now, clock) = fake_clock(0);
    let limiter = Arc::new(RateLimiter::with_clock(1, 1_500, clock).unwrap());
    let mw = rate_limit_middleware(Arc::clone(&limiter), RateLimitOptions::new()).unwrap();
    let request = Request::new(Method::Get, "/x").with_request_id("req-1");
    let next = || Ok(Response::new(200, "ok"));
    assert_eq!(mw(&request, &next).unwrap().status, 200);
    let called = Cell::new(false);
    let denied_next = || {
        called.set(true);
        Ok(Response::new(200, "ok"))
    };
    let response = mw(&request, &denied_next).unwrap();
    assert!(!called.get());
    assert_eq!(response.status, 429);
    assert_eq!(
        response.body,
        "{\"type\":\"about:blank\",\"title\":\"Too Many Requests\",\"status\":429,\
         \"detail\":\"Rate limit exceeded.\",\"code\":\"rate.limited\",\"requestId\":\"req-1\"}"
    );
    assert_eq!(
        header(&response, "content-type"),
        Some("application/problem+json")
    );
    assert_eq!(header(&response, "x-request-id"), Some("req-1"));
    assert_eq!(header(&response, "retry-after"), Some("2")); // ceil(1500/1000)
    assert_eq!(header(&response, "x-ratelimit-limit"), Some("1"));
    assert_eq!(header(&response, "x-ratelimit-remaining"), Some("0"));
    assert_eq!(header(&response, "x-ratelimit-reset"), Some("2")); // ceil(1500/1000)
    now.store(1_499, Ordering::SeqCst);
    let response = mw(&request, &next).unwrap();
    assert_eq!(header(&response, "retry-after"), Some("1")); // min 1
}

#[test]
fn rate_middleware_subject_bucketing_and_anonymous_fallback() {
    let (_now, clock) = fake_clock(0);
    let limiter = Arc::new(RateLimiter::with_clock(1, 60_000, clock).unwrap());
    let mw = rate_limit_middleware(limiter, RateLimitOptions::new()).unwrap();
    let next = || Ok(Response::new(200, "ok"));
    let alice = Request::new(Method::Get, "/x");
    alice.context_set("auth.subject", "alice");
    let bob = Request::new(Method::Get, "/x");
    bob.context_set("auth.subject", "bob");
    let anon = Request::new(Method::Get, "/x");
    assert_eq!(mw(&alice, &next).unwrap().status, 200);
    assert_eq!(mw(&bob, &next).unwrap().status, 200); // independent bucket
    assert_eq!(mw(&alice, &next).unwrap().status, 429);
    assert_eq!(mw(&anon, &next).unwrap().status, 200);
    assert_eq!(mw(&anon, &next).unwrap().status, 429); // shared anonymous
                                                       // Invalid subject (control char) falls back to anonymous, never throws.
    let weird = Request::new(Method::Get, "/x");
    weird.context_set("auth.subject", "a\u{1}b");
    assert_eq!(mw(&weird, &next).unwrap().status, 429);
}

#[test]
fn rate_middleware_header_bucketing() {
    let (_now, clock) = fake_clock(0);
    let limiter = Arc::new(RateLimiter::with_clock(1, 60_000, clock).unwrap());
    let mw =
        rate_limit_middleware(limiter, RateLimitOptions::new().with_header("X-Api-Key")).unwrap();
    let next = || Ok(Response::new(200, "ok"));
    let mut first = Request::new(Method::Get, "/x");
    first
        .headers
        .push(("x-api-key".to_string(), "  key-1  ".to_string()));
    let mut second = Request::new(Method::Get, "/x");
    second
        .headers
        .push(("X-API-KEY".to_string(), "key-2".to_string()));
    let missing = Request::new(Method::Get, "/x");
    let mut empty = Request::new(Method::Get, "/x");
    empty
        .headers
        .push(("x-api-key".to_string(), "   ".to_string()));
    assert_eq!(mw(&first, &next).unwrap().status, 200);
    assert_eq!(mw(&first, &next).unwrap().status, 429); // trimmed, same bucket
    assert_eq!(mw(&second, &next).unwrap().status, 200);
    assert_eq!(mw(&missing, &next).unwrap().status, 200);
    assert_eq!(mw(&empty, &next).unwrap().status, 429); // anonymous shared
}

#[test]
fn rate_middleware_invalid_header_option() {
    let limiter = Arc::new(RateLimiter::new(1, 1_000).unwrap());
    for bad in ["", "bad header", "x:y", "héader"] {
        let err = rate_limit_middleware(
            Arc::clone(&limiter),
            RateLimitOptions::new().with_header(bad),
        )
        .err()
        .unwrap();
        assert_invalid(
            &err,
            ErrorCode::RateInvalid,
            "Invalid rate limit: \"header\" must be a valid HTTP header name.",
            "header",
        );
    }
}

#[test]
fn rate_middleware_next_error_propagates_unit_consumed() {
    let (_now, clock) = fake_clock(0);
    let limiter = Arc::new(RateLimiter::with_clock(2, 60_000, clock).unwrap());
    let mw = rate_limit_middleware(Arc::clone(&limiter), RateLimitOptions::new()).unwrap();
    let request = Request::new(Method::Get, "/x");
    let next = || Err(KianError::new(ErrorCode::HandlerError, "boom"));
    let err = mw(&request, &next).unwrap_err();
    assert_eq!(err.code, ErrorCode::HandlerError);
    assert_eq!(err.message, "boom");
    assert_eq!(limiter.peek("anonymous").unwrap().remaining, 1);
}

#[test]
fn slice12_capabilities_and_error_statuses() {
    let tail = &BUILTIN_CAPABILITIES[BUILTIN_CAPABILITIES.len() - 6..BUILTIN_CAPABILITIES.len() - 1];
    assert_eq!(
        tail,
        [
            "cache.memory",
            "rate.limit",
            "events.bus",
            "metrics.registry",
            "openapi.document"
        ]
    );
    assert_eq!(BUILTIN_CAPABILITIES[5], "auth.core");
    assert!(builtin_registry().has("cache.memory"));
    assert!(builtin_registry().has("rate.limit"));
    assert_eq!(error_status(ErrorCode::CacheInvalid), 400);
    assert_eq!(error_status(ErrorCode::RateInvalid), 400);
    assert_eq!(error_status(ErrorCode::RateLimited), 429);
    assert_eq!(ErrorCode::CacheInvalid.as_str(), "cache.invalid");
    assert_eq!(ErrorCode::RateInvalid.as_str(), "rate.invalid");
    assert_eq!(ErrorCode::RateLimited.as_str(), "rate.limited");
}
