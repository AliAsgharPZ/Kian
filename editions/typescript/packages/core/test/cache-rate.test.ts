import assert from "node:assert/strict";
import test from "node:test";
import {
  BUILTIN_CAPABILITIES,
  errorStatus,
  KianError,
  MemoryCache,
  RateLimiter,
  rateLimitMiddleware,
  Router,
} from "../src/index.ts";

function errOf(fn: () => unknown): KianError {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError, `expected KianError, got ${String(err)}`);
    return err;
  }
  assert.fail("expected throw");
}

test("cache: set/get/has/delete/size/keys LRU order", () => {
  const cache = new MemoryCache<string>({ maxEntries: 3 });
  cache.set("a", "1");
  cache.set("b", "2");
  cache.set("c", "3");
  assert.deepEqual(cache.keys(), ["a", "b", "c"]);
  assert.equal(cache.get("a"), "1");
  assert.deepEqual(cache.keys(), ["b", "c", "a"]);
  cache.set("d", "4"); // evicts b (LRU)
  assert.deepEqual(cache.keys(), ["c", "a", "d"]);
  assert.equal(cache.has("b"), false);
  assert.equal(cache.size(), 3);
  cache.set("c", "3x"); // refresh recency, no eviction
  assert.deepEqual(cache.keys(), ["a", "d", "c"]);
  assert.equal(cache.get("c"), "3x");
  assert.equal(cache.delete("d"), true);
  assert.equal(cache.delete("d"), false);
  assert.equal(cache.get("missing"), undefined);
  assert.deepEqual(cache.stats(), {
    hits: 2,
    misses: 1,
    sets: 5,
    evictions: 1,
    expirations: 0,
    deletes: 1,
  });
});

test("cache: TTL expiry at exact boundary, default vs explicit 0", () => {
  let now = 1000;
  const cache = new MemoryCache<number>({
    defaultTtlMs: 100,
    now: () => now,
  });
  cache.set("default", 1);
  cache.set("forever", 2, { ttlMs: 0 });
  cache.set("short", 3, { ttlMs: 10 });
  now = 1009;
  assert.equal(cache.get("short"), 3);
  now = 1010; // exact boundary: expired
  assert.equal(cache.get("short"), undefined);
  assert.equal(cache.has("short"), false);
  now = 1100;
  assert.equal(cache.has("default"), false);
  assert.equal(cache.get("forever"), 2);
  assert.equal(cache.stats().expirations, 2);
  assert.equal(cache.prune(), 0); // already counted/removed
  cache.set("x", 9, { ttlMs: 5 });
  now = 2000;
  assert.equal(cache.prune(), 1);
  assert.equal(cache.size(), 1);
  assert.equal(cache.delete("forever"), true);
  cache.set("y", 1, { ttlMs: 1 });
  now = 3000;
  assert.equal(cache.delete("y"), false); // expired, not a delete
  assert.equal(cache.stats().deletes, 1);
});

test("cache: remember hit/miss/loader error not cached", async () => {
  const cache = new MemoryCache<number>();
  let calls = 0;
  const loader = () => {
    calls++;
    return calls * 10;
  };
  assert.equal(await cache.remember("k", loader), 10);
  assert.equal(await cache.remember("k", loader), 10);
  assert.equal(calls, 1);
  await assert.rejects(
    cache.remember("bad", () => {
      throw new Error("boom");
    }),
    /boom/,
  );
  assert.equal(cache.has("bad"), false);
  assert.equal(await cache.remember("bad", async () => 7), 7);
  assert.deepEqual(cache.stats(), {
    hits: 1,
    misses: 3,
    sets: 2,
    evictions: 0,
    expirations: 0,
    deletes: 0,
  });
});

test("cache: invalid options and keys, exact code/message", () => {
  const e1 = errOf(() => new MemoryCache({ maxEntries: 0 }));
  assert.equal(e1.code, "cache.invalid");
  assert.equal(
    e1.message,
    'Invalid cache: "maxEntries" must be an integer between 1 and 1000000.',
  );
  assert.deepEqual(e1.details, { key: "maxEntries" });
  assert.equal(
    errOf(() => new MemoryCache({ defaultTtlMs: -1 })).message,
    'Invalid cache: "defaultTtlMs" must be an integer between 0 and 2147483647.',
  );
  const cache = new MemoryCache<string>();
  for (const bad of ["", "x".repeat(513), "a\nb", "a\u007fb"]) {
    const err = errOf(() => cache.set(bad, "v"));
    assert.equal(err.code, "cache.invalid");
    assert.equal(
      err.message,
      'Invalid cache: "key" must be a string of 1 to 512 characters without control characters.',
    );
  }
  cache.set("کلید", "v"); // unicode key ok
  assert.equal(cache.get("کلید"), "v");
  assert.equal(
    errOf(() => cache.set("k", "v", { ttlMs: 1.5 })).message,
    'Invalid cache: "ttlMs" must be an integer between 0 and 2147483647.',
  );
  cache.clear();
  assert.equal(cache.size(), 0);
  assert.equal(cache.stats().sets, 1); // stats kept after clear
});

test("rate: consume to limit, denied exact values, window reset", () => {
  let now = 10_000;
  const limiter = new RateLimiter({ limit: 2, windowMs: 1000, now: () => now });
  assert.deepEqual(limiter.peek("u1"), {
    allowed: true,
    limit: 2,
    remaining: 2,
    retryAfterMs: 0,
    resetAtMs: 11_000,
  });
  assert.deepEqual(limiter.check("u1"), {
    allowed: true,
    limit: 2,
    remaining: 1,
    retryAfterMs: 0,
    resetAtMs: 11_000,
  });
  assert.deepEqual(limiter.check("u1"), {
    allowed: true,
    limit: 2,
    remaining: 0,
    retryAfterMs: 0,
    resetAtMs: 11_000,
  });
  now = 10_400;
  assert.deepEqual(limiter.check("u1"), {
    allowed: false,
    limit: 2,
    remaining: 0,
    retryAfterMs: 600,
    resetAtMs: 11_000,
  });
  assert.equal(limiter.peek("u1").allowed, false);
  assert.equal(limiter.check("u2").allowed, true); // keys independent
  now = 11_000; // exact boundary: window resets
  assert.deepEqual(limiter.check("u1"), {
    allowed: true,
    limit: 2,
    remaining: 1,
    retryAfterMs: 0,
    resetAtMs: 12_000,
  });
  assert.equal(limiter.size(), 2); // u1 new window + u2 still live
  assert.equal(limiter.reset("u1"), true);
  assert.equal(limiter.reset("u1"), false);
  limiter.check("u3");
  now = 99_000;
  assert.equal(limiter.prune(), 2); // u2 and u3 windows expired
  assert.equal(limiter.size(), 0);
});

test("rate: invalid options and keys", () => {
  assert.equal(
    errOf(() => new RateLimiter({ limit: 0, windowMs: 1000 })).message,
    'Invalid rate limit: "limit" must be an integer between 1 and 1000000.',
  );
  assert.equal(
    errOf(() => new RateLimiter({ limit: 1, windowMs: 86_400_001 })).message,
    'Invalid rate limit: "windowMs" must be an integer between 1 and 86400000.',
  );
  const limiter = new RateLimiter({ limit: 1, windowMs: 1000 });
  const err = errOf(() => limiter.check(""));
  assert.equal(err.code, "rate.invalid");
  assert.equal(
    err.message,
    'Invalid rate limit: "key" must be a string of 1 to 512 characters without control characters.',
  );
});

test("rate middleware: allowed headers, denied 429 problem, buckets", async () => {
  let now = 60_000;
  const limiter = new RateLimiter({ limit: 1, windowMs: 30_000, now: () => now });
  const router = new Router();
  router.use(rateLimitMiddleware(limiter));
  let handled = 0;
  router.get("/x", () => {
    handled++;
    return { status: 200, headers: {}, body: "ok" };
  });
  const first = await router.dispatch({
    method: "GET",
    path: "/x",
    requestId: "req-fixed-1",
  });
  assert.equal(first.status, 200);
  assert.equal(first.headers["x-ratelimit-limit"], "1");
  assert.equal(first.headers["x-ratelimit-remaining"], "0");
  assert.equal(first.headers["x-ratelimit-reset"], "90");
  now = 75_000;
  const denied = await router.dispatch({
    method: "GET",
    path: "/x",
    requestId: "req-fixed-1",
  });
  assert.equal(handled, 1); // next not called when denied
  assert.equal(denied.status, 429);
  assert.equal(denied.headers["retry-after"], "15");
  assert.equal(denied.headers["x-ratelimit-remaining"], "0");
  assert.equal(denied.headers["content-type"], "application/problem+json");
  assert.deepEqual(JSON.parse(denied.body), {
    type: "about:blank",
    title: "Too Many Requests",
    status: 429,
    detail: "Rate limit exceeded.",
    code: "rate.limited",
    requestId: "req-fixed-1",
  });
});

test("rate middleware: subject and header bucketing, invalid header", async () => {
  const limiter = new RateLimiter({ limit: 1, windowMs: 60_000 });
  const router = new Router();
  router.use(async (req, next) => {
    req.context["auth.subject"] = String(req.headers?.["x-user"] ?? "");
    return next();
  });
  router.use(rateLimitMiddleware(limiter));
  router.get("/y", () => ({ status: 200, headers: {}, body: "ok" }));
  const a1 = await router.dispatch({ method: "GET", path: "/y", headers: { "x-user": "ali" } });
  const b1 = await router.dispatch({ method: "GET", path: "/y", headers: { "x-user": "sara" } });
  const a2 = await router.dispatch({ method: "GET", path: "/y", headers: { "x-user": "ali" } });
  assert.equal(a1.status, 200);
  assert.equal(b1.status, 200);
  assert.equal(a2.status, 429);

  const headerLimiter = new RateLimiter({ limit: 1, windowMs: 60_000 });
  const router2 = new Router();
  router2.use(rateLimitMiddleware(headerLimiter, { header: "x-api-key" }));
  router2.get("/z", () => ({ status: 200, headers: {}, body: "ok" }));
  assert.equal(
    (await router2.dispatch({ method: "GET", path: "/z", headers: { "X-Api-Key": " k1 " } })).status,
    200,
  );
  assert.equal(
    (await router2.dispatch({ method: "GET", path: "/z", headers: { "x-api-key": "k1" } })).status,
    429,
  );
  assert.equal(
    errOf(() => rateLimitMiddleware(headerLimiter, { header: "bad header" })).message,
    'Invalid rate limit: "header" must be a valid HTTP header name.',
  );
});

test("slice 12 capabilities and error statuses", () => {
  assert.deepEqual(BUILTIN_CAPABILITIES.slice(-14), [
    "cache.memory",
    "rate.limit",
    "events.bus",
    "metrics.registry",
    "http.cors",
    "http.security_headers",
    "docs.openapi",
    "upload.multipart",
    "realtime.sse",
    "http.client",
    "http.static",
    "i18n.translator",
    "config.file",
    "cli.parser",
  ]);
  assert.equal(errorStatus("cache.invalid"), 400);
  assert.equal(errorStatus("rate.invalid"), 400);
  assert.equal(errorStatus("rate.limited"), 429);
});

test("parity: set prunes expired entries instead of evicting live ones", () => {
  let now = 0;
  const cache = new MemoryCache<string>({ maxEntries: 2, now: () => now });
  cache.set("old", "x", { ttlMs: 10 });
  cache.set("live", "y");
  now = 20;
  cache.set("new", "z");
  assert.deepEqual(cache.keys(), ["live", "new"]);
  assert.equal(cache.stats().expirations, 1);
  assert.equal(cache.stats().evictions, 0);
});
