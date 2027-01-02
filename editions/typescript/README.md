# Kian TypeScript

The independent TypeScript edition of Kian.

## Independence

Kian TypeScript owns its architecture, source code, APIs, compiler/transformation and build workflow, runtime strategy, UI and design-system implementation, package/dependency model, developer tools, tests, CI, documentation, examples, and release process.

It must not require the Rust edition, Rust source, Cargo, Rust tooling, or shared Kian internals to build and use its supported workflows.

TypeScript is transformed to JavaScript for execution in a JavaScript host/runtime. A browser or another compatible JavaScript execution environment is an explicit host facility, not a Kian shared runtime.

## Direction

The long-term goal is a TypeScript-native, end-to-end development ecosystem spanning UI, web, backend, data, native integrations, graphics, developer tooling, and distribution. These are roadmap areas, not shipped feature claims.

## Status

**Slices 20-22 — i18n, config files, CLI parser (2027-01-02).**
`normalizeLocale` / `localeFallbackChain` / `negotiateLocale(header,
available, default)` (Accept-Language q-values, wildcard, language
prefix match) and `new Translator({defaultLocale, catalogs, missing})`:
fallback chain lookup, `<key>.one` / `<key>.other` plurals by `count`,
`{name}` interpolation with `{{` / `}}` escapes, missing-key policy
(`"key"` returns the key, `"throw"` raises `i18n.missing`).
`parseDotEnv(text)` (export prefix, single/double quotes with escapes,
inline comments, duplicate last-wins, exact invalid-line errors),
`parseJsonConfig(text)`, `mergeConfig(base, override)` deep merge
(arrays/null replace), `configGet(config, "a.b.0", fallback)`,
`flattenConfig(config)` dotted leaf pairs. `parseCli(spec, argv)`:
long/short/cluster options, `--name=value`, `--no-<bool>`, `--`
terminator, choices, required, variadic positionals, `--help` /
`--version` skip required checks; `formatCliHelp(spec)` deterministic
help text. Codes `i18n.invalid` / `config.file_invalid` / `cli.invalid`
(400), `i18n.missing` (404); capabilities `i18n.translator`,
`config.file`, `cli.parser` (20 builtins). 288 tests total
(251 core + 37 data).

**Slices 17-19 — SSE, HTTP client, static files (2027-01-01).**
`encodeSseEvent({data, event?, id?, retryMs?})` /
`encodeSseComment(text)` / `parseSse(input)` (BOM stripped, comments
and unknown fields ignored, last-event-id persists across events,
retry per-block, incomplete tail discarded) and `new SseHub({
replayLimit})`: sequence ids from 1, buffered replay from
`lastEventId`, oldest evicted, listener exceptions isolated,
idempotent `close()`. `new HttpClient({baseUrl, timeoutMs,
maxRetries, baseDelayMs, maxDelayMs, headers, retryNonIdempotent,
transport?})` with `request({method, url|path, headers, body})` /
`get` / `post`: exponential backoff (`retryDelayMs`,
`shouldRetryStatus`, `parseRetryAfter` seconds or IMF-fixdate),
retryable statuses and transport failures retry for idempotent
methods, exhausted status returns its response, exhausted transport
failure throws `client.failed` / `client.timeout` with
`details.attempts`; default transport is real node:http/node:https
(chunked decoded, body UTF-8 lossy, per-attempt timeout also enforced
for injected transports). `serveStatic(root, urlPath, {method,
headers, index, maxAgeSec})` -> `{status, headers, body bytes}`:
strict percent-decoding, traversal/backslash/NUL and symlink escape
are `static.forbidden`, directory index, strong FNV-1a-64 ETag,
`last-modified`, cache-control, If-None-Match / If-Modified-Since 304
(wins over range), single byte range 206 / unsatisfiable 416 /
malformed ignored; `contentTypeFor(path)` extension table. Codes
`sse.invalid` / `client.invalid` / `static.invalid` (400),
`client.failed` (502), `client.timeout` (504), `static.not_found`
(404), `static.forbidden` (403); capabilities `realtime.sse`,
`http.client`, `http.static` (17 builtins). 278 tests total
(241 core + 37 data).

**Slices 14-16 — CORS + security headers, OpenAPI, multipart (2026-12-31).**
`corsMiddleware({origins, credentials, methods, allowedHeaders,
exposedHeaders, maxAgeSec})`: exact/wildcard origin allowlist
(credentials + `"*"` rejected), preflight short-circuit (204 with
allow headers, or 403 problem), actual-response headers + `Vary`
merge. `securityHeadersMiddleware({...})`: CSP, frame options,
referrer/permissions policies, COOP, nosniff, opt-in HSTS; each
option individually disableable. `schemaToJsonSchema(schema)` +
`openApiDocument({title, version, description?, routes})` /
`openApiJson(...)`: deterministic OpenAPI 3.1 from route specs and
slice-2 schemas (params/query/headers/body/responses, nullable as
`anyOf`, defaults, enum). `parseMultipart(body, contentType,
{maxParts, maxFieldBytes, maxFileBytes, maxTotalBytes})` strict
multipart/form-data parser (fields + files with exact bytes) and
`safeFilename(name)`. HTTP adapter now also accepts PATCH and
OPTIONS; register an OPTIONS route for CORS preflight (middleware
runs on matched routes). Codes `cors.invalid` / `security.invalid`
/ `openapi.invalid` / `upload.invalid` (400), `upload.too_large`
(413); capabilities `http.cors`, `http.security_headers`,
`docs.openapi`, `upload.multipart`. 239 tests total
(202 core + 37 data).

**Slice 13 — event bus + metrics (2026-12-30).**
`new EventBus({maxListeners})` in `@kian/core`: `on`/`once` return
subscription ids (never reused), `off(id)`, wildcard patterns
(`user.*` matches exactly one segment), `emit(event, payload)` runs a
registration-order snapshot sequentially, collects handler failures
(`{delivered, failures}`; KianError code/message kept, anything else
`handler.error`), once listeners removed before their handler runs.
`new MetricsRegistry()`: counter/gauge/histogram with labels,
auto-registration on first use, help set once, type/help/bucket
conflicts rejected, deterministic `snapshot()` and Prometheus
`prometheus()` text (HELP/TYPE, cumulative buckets incl `le="+Inf"`,
label escaping). `metricsMiddleware(registry)` records
`http_requests_total{method,status}` and
`http_request_duration_seconds{method}` (thrown errors recorded with
their mapped status, then rethrown). Codes `event.invalid` /
`metric.invalid` (400); capabilities `events.bus`, `metrics.registry`.

**Slice 12 — cache + rate limiting (2026-12-30).**
`new MemoryCache({maxEntries, defaultTtlMs, now})`: LRU eviction
(get/set refresh recency), per-entry TTL (explicit `ttlMs: 0` never
expires), `remember(key, loader)` (loader errors not cached),
`keys()` LRU→MRU, exact `stats()` (hits/misses/sets/evictions/
expirations/deletes). `new RateLimiter({limit, windowMs, now})`:
fixed window anchored at first consume, `check`/`peek` decisions
`{allowed, limit, remaining, retryAfterMs, resetAtMs}`,
`rateLimitMiddleware(limiter, {header?})` buckets by `auth.subject`
(or a header, else `anonymous`), sets `x-ratelimit-*` headers and
returns a 429 problem response with `retry-after` when denied.
Codes `cache.invalid` / `rate.invalid` (400), `rate.limited` (429);
capabilities `cache.memory`, `rate.limit`. 201 tests total
(164 core + 37 data).

**Slice 11 — authentication core (2026-12-29).**
Three backend capabilities in `@kian/core`, zero dependencies.
Passwords: `hashPassword(password, {iterations, salt})` is
PBKDF2-HMAC-SHA256 (default 600,000 iterations, 16-byte random salt)
encoded `kian-pbkdf2-sha256$v1$<iterations>$<salt>$<hash>` (base64url,
no padding); `verifyPassword` compares in constant time and returns
false for any malformed encoding, never throws;
`passwordNeedsRehash` flags malformed or below-target encodings.
Tokens: `signToken(secret, {subject, roles, claims, issuer, audience,
expiresInSec, notBeforeSec, nowSec})` mints a compact
header.payload.signature token (HMAC-SHA256, header exactly
`{"alg":"HS256","typ":"KIAN"}`, normative payload field order, custom
string claims sorted); `verifyToken` checks structure, signature
(constant time), expiry (`auth.expired`), not-before, issued-at and
issuer/audience in that order — duplicate payload keys, non-plain-
decimal timestamps and tampering are `auth.unauthenticated`.
Sessions: `new SessionStore({ttlSec, absoluteTtlSec})` issues
`ses_` + 64 hex ids, stores only their SHA-256, sliding expiry via
`get(id, {touch: true})` capped by the absolute lifetime, plus
`revoke` / `revokeAll` / `prune` / `count`. `authMiddleware({secret,
...})` requires exactly `Bearer <token>` and sets `auth.subject` /
`auth.roles` / `auth.expires_at` context; `requireRoles(...)` guards
roles (`auth.forbidden`); `currentSubject` / `currentRoles` read them
back. Codes `auth.invalid` (400) / `auth.unauthenticated` (401) /
`auth.forbidden` (403) / `auth.expired` (401); capability `auth.core`
is a built-in. 179 tests total (142 core + 37 data).

**Slice 10 — background jobs (2026-12-28).**
`new JobQueue({concurrency})` (default 1) in `@kian/core`:
`register(name, handler)` / `enqueue(name, payload, {id, maxAttempts,
retryDelayMs, delayMs})` returns the job id (auto `job-1`, `job-2`,
...; explicit ids are never reusable, even after finishing). Jobs run
FIFO within the concurrency limit; delayed and retry-waiting jobs do
not block ready ones. Handlers receive `(payload, context)` with
`context.attempt` (1-based) and cooperative `context.isCancelled()`.
`status(id)` snapshots `{id, name, state, attempts, maxAttempts,
error?}` (`queued|running|succeeded|failed|cancelled`; `error`
`{code, message}` only when failed — a handler `KianError` keeps its
code/message, anything else is `job.failed`). `cancel(id)` cancels
queued/delayed/retry-waiting jobs outright; a running job ends
`cancelled` when its handler settles, return or throw. `wait(id)`
resolves the terminal snapshot, `drain()` resolves when nothing is
queued/delayed/running, and idempotent `close()` rejects further
register/enqueue with `job.closed`, cancels queued work and resolves
when running jobs finish. Structured codes `job.invalid` (400) /
`job.not_found` (404) / `job.duplicate` (409) / `job.cancelled` (409)
/ `job.failed` (500) / `job.closed` (503) in the complete status
mapping; capability `jobs.queue` is a built-in.
152 tests total (115 core + 37 data).

**Slice 9 — data layer IIb: typed queries (2026-12-28).**
`db.queryTyped(sql, params, schema)` / `db.queryOneTyped(...)` (also on
the transaction facade) validate each row against a slice-2 schema by
column name, no coercion (TEXT `"1"` is not an integer, INTEGER `7` is
not a string, NULL only where nullable, unknown columns rejected,
missing required column is `validation.required`, defaults/optional as
slice 2) and return `Infer<schema>` values. Duplicate column names are
`data.invalid` (`{key: "columns"}`) before validation — never the raw
layer's last-wins — including on empty results. The first failing row
throws `validation.failed` with slice-2 details plus `row` (0-based);
no partial result. `queryOneTyped` validates the first row only. An
INTEGER beyond ±(2^53-1) into a number/integer field is
`validation.range`, never a lossy float; a BLOB fails every schema
type. Executor/closed/pool/constraint errors propagate unchanged and
a SQL error outranks validation. Capability `data.typed_queries`.
134 tests total (97 core + 37 data).

**Slice 7 — data layer I: SQL executor (2026-12-22).**
New package `packages/data` (`@kian/data`, zero npm dependencies, built on
`node:sqlite`): raw SQL stays visible and verbatim, connection pool
(`openDatabase({path, poolSize, busyTimeoutMs})`, `:memory:` shared across
the pool, file databases in WAL with foreign keys on), `query`/`queryOne`/
`execute` with bare `?` parameters only (named/numbered rejected, count
checked), exactly one statement per call (CREATE TRIGGER counts as one),
transaction-control SQL rejected in favor of `transaction(fn)` (commit on
return, rollback on throw, async fn rejected; nesting = savepoints; pool
exhaustion is `data.pool_exhausted`, never a deadlock). Structured codes
`data.invalid`/`data.open_failed`/`data.query_failed`/`data.constraint`
(409)/`data.closed`/`data.pool_exhausted` in the complete status mapping;
capabilities `data.sql` + `data.sqlite` + `data.migrations` +
`data.typed_queries` via
`registerDataCapabilities`. Migrations (slice 8):
`db.migrate([{id, statements}])` applies in list order, each new migration
in its own immediate transaction recorded in `_kian_migrations(id, seq)`,
already-applied ids are skipped, an applied id missing from the list is
`data.invalid`, and a failing migration rolls back fully while earlier
ones stay applied; returns `{applied, skipped}` in list order.
Transaction-control statements (BEGIN/COMMIT/END/ROLLBACK/SAVEPOINT/
RELEASE as a statement's first token, after whitespace/BOM/comments,
case-insensitive) are rejected with `data.invalid` before any statement
of that migration executes — the whole migration is pre-scanned before
its transaction starts, so a COMMIT/ROLLBACK can never break the
tracking insert's atomicity; earlier migrations stay applied and
already-applied (skipped) migrations are not re-scanned.
Parity rules (FireFox re-review): integer parameters bind as INTEGER,
`changes` counts direct INSERT/UPDATE/DELETE only (0 for SELECT/PRAGMA/
DDL/EXPLAIN/REPLACE/VALUES, never stale, trigger/FK-cascade side effects
not counted; `changes` is not a general "did anything change" measure —
REPLACE reports 0 while its `lastInsertRowid` still moves), pool checkout is LIFO (TEMP tables and PRAGMAs are
connection-scoped), validation (scan/count/types) runs before prepare,
`file:` URI paths are rejected, pragma settings are read back at open, a
failed COMMIT/ROLLBACK discards the dirty connection, and a transaction
handle expires with its transaction (`data.invalid`, or `data.closed`
after close). Scanner parity (Amendments 2–4): a BOM is skipped at any
token start, $-start named parameters (`$$`, `@$`, `:$`) are rejected
like any named parameter, and columns named `by`/`like`/`glob`/
`regexp`/`match` inside a trigger CASE — including as the pattern or
escape-char right before the CASE-closing END — do not swallow the
next statement. Known residual (identical in both editions, false
rejection, no divergence): valid SQLite forms where the pattern itself
is a column named `like`/`glob`/`regexp`/`match` followed by
`ESCAPE end` (`by LIKE like ESCAPE end END`) or a chained pattern
operator (`by LIKE like LIKE end END`, likewise GLOB/REGEXP/MATCH)
inside a trigger CASE are currently
rejected with `data.invalid` in both editions. 134 tests total (97 core + 37 data).

**Slice 6 — config profiles & capabilities (2026-12-21).**
`profile: "development" | "test" | "production"` (default development)
with per-profile defaults (test: `warn`/1000 ms; production: `info`/
10000 ms; development unchanged `info`/5000 ms); explicit values always
win. `loadConfig(input, env)` applies `KIAN_NAME`/`KIAN_PROFILE`/
`KIAN_LOG_LEVEL`/`KIAN_SHUTDOWN_TIMEOUT_MS` overrides (env > explicit >
profile defaults), unknown `KIAN_*` keys fail fast with `config.invalid`,
`loadConfigFromEnv` reads the real environment (`process.env`
values are always strings, so the Rust non-UTF8 `KIAN_*` fail-fast
case cannot arise here). Capability registry
(`app.capabilities`, `app.requireCapability(name)`): built-ins
`config.profiles`, `error.problem`, `http.server`, `schema.validation`;
unsupported/unknown is `capability.unsupported` (501), never a silent
fallback; duplicate/invalid registration are structured errors too.
93 tests total.

**Slice 5 — error→HTTP mapping, problem responses, request-id (2026-12-20).**
Complete explicit status mapping for every error code (`errorStatus(code)`).
Every HTTP error is an RFC 9457 problem body, exact field order
(`{"type":"about:blank","title","status","detail","code","requestId"}`),
`content-type: application/problem+json`, normative detail messages,
`details`/`remediation`/`cause` never on the wire, 405 keeps `allow`.
`problemResponse(err, requestId?)` builds the same value in-process.
Request-id: a valid first `x-request-id` (1–128 chars of `[A-Za-z0-9._~-]`)
propagates, otherwise `req_` + 32 hex is generated; every response carries
server-authoritative `x-request-id` (handler-set value stripped), handlers
see `req.requestId`, and a complete id line received within the header cap
propagates even on parse errors, 431 overflow and idle timeout.
80 tests total.

**Slice 4 — extractors + middleware (2026-12-19).** `router.use(mw)` onion
middleware (first registered is outermost; short-circuit; `next()` twice
is `handler.error`; runs only on matched routes) with a per-dispatch
null-prototype string state bag `req.context` (`__proto__` is an ordinary
key). Extractors are manual functions the handler/middleware calls
(`query()` — `+` is space, duplicates last-wins, bare key is `""`, strict
percent-decoding: invalid percent/UTF-8 is `http.bad_request`, raw
non-BMP preserved, null-prototype map; `header()` — ASCII case-insensitive,
duplicates join `", "`; `extractParams/extractQuery/extractHeaders(req,
schema)` — no coercion, a repeated param name (`/:id/:id`) collapses
last-wins; `extractJsonBody(req, schema?)` — Content-Type not
required, primitive JSON accepted, empty/invalid JSON is
`http.bad_request` with `details.reason`, lone surrogates and nesting
deeper than 128 rejected iteratively). Extractor errors put code + message
on the wire, never `details`. Idiomatic difference: integer-like keys
order first in TS objects (query/JSON); Rust keeps insertion order.
73 tests total.

**Slice 3 — HTTP server adapter (2026-12-18).** `serve(app, { host, port, maxBodyBytes,
requestTimeoutMs })` on `node:http` (zero runtime dependencies): HTTP/1.1, one request
per connection, `content-length` + `connection: close` on every response, JSON error
bodies (`{"error":{"code","message"}}`) mapped from structured error codes
(`http.bad_request`, `http.method_not_supported`, `http.payload_too_large`,
`http.headers_too_large`, `http.request_timeout`, `http.bind_failed`), 1 MiB default
body limit, 16 KiB header-block limit, `Expect: 100-continue`, graceful `stop()` that
drains in-flight requests up to `shutdownTimeoutMs` then force-closes. The app must be
`running` to serve; stopping the server does not stop the app. FireFox parity
locks applied (exact wire messages, validation order, 2^31-1 option caps,
strict HTTP/1.1 parser, handler status 200..599, absolute accept timeout).
Unknown option keys, a non-string host and a port above 65535 are TS-only
rejections. 61 tests total.

**Slice 2 — schema & validation (2026-12-17).** `s.string/number/integer/boolean/enum/array/object` + `optional()/nullable()/default()`, `validate()` collects every field error (`validation.required|type|enum|range|length|unknown_field`, deterministic order, unknown fields rejected, no coercion, string length in code points), `parse()` throws one `validation.failed`; invalid schemas fail at construction with `schema.invalid`. `Infer<typeof schema>` gives the typed value.

**Slice 1 — kernel skeleton (2026-12-16).** `packages/core` (`@kian/core`): structured
errors (`config.invalid`, `route.not_found`, `route.method_not_allowed`, `route.duplicate`,
`app.invalid_state`, `handler.error`), validated config (`name` required, `logLevel`
default `info`, `shutdownTimeoutMs` default `5000`, unknown keys rejected), leveled
structured logger with injectable sink, app lifecycle
(`created -> configured -> running -> stopping -> stopped`, idempotent `stop()`), and an
in-memory router (`/users/:id` params). Zero runtime dependencies; Node LTS host.

## Development

```sh
cd editions/typescript/packages/core
npm install   # dev-only: typescript + @types/node
npm test      # node:test, 251 tests
npm run typecheck
node examples/demo.ts   # 200 {"id":"42"}
```

See the repository [README](../../README.md) for product context.
