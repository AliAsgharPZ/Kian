# Kian Rust

The independent Rust edition of Kian.

## Independence

Kian Rust owns its architecture, source code, APIs, compiler/build workflow, runtime strategy, UI and design-system implementation, package/dependency model, developer tools, tests, CI, documentation, examples, and release process.

It must not require the TypeScript edition, Node.js, TypeScript source, TypeScript tooling, or shared Kian internals to build and use its supported workflows.

Host facilities such as operating-system APIs, browser engines, or external database servers may be used where technically necessary and must be documented.

## Direction

The long-term goal is a Rust-native, end-to-end development ecosystem spanning UI, web, backend, data, native integrations, graphics, developer tooling, and distribution. These are roadmap areas, not shipped feature claims.

## Status

**Slices 20-22 — i18n, config files, CLI parser (2027-01-02).**
`normalize_locale` (canonical case: language lowercase, region
uppercase, script titlecase), `locale_fallback_chain`, and
`negotiate_locale(header, available, default)` for
`Accept-Language`-style headers (quality order, `q=0` never matches,
`*` and no-match yield the default, fallback-chain exact match then
language-prefix match). `Translator::new(default, catalogs,
MissingPolicy::{Key, Throw})` with `t(key, params, locale)`:
requested-locale chain then default-locale chain, `.one`/`.other`
plural variants driven by a numeric `count` parameter, `{name}`
interpolation with `{{`/`}}` escapes and literal missing
placeholders; `has`/`locales`/`keys`/`default_locale`.
`parse_dotenv` (BOM, `export`, single/double quotes with escapes,
inline comments, duplicate keys last-wins at first position, invalid
lines carry a `line` detail), `parse_json_config` (strict JSON,
top-level object, duplicate keys last-wins), `merge_config` (deep
object merge in base-then-override key order, arrays/null replace,
inputs unmutated), `config_get` (dot path, array indices), and
`flatten_config` (dot-path leaves, empty objects and arrays are
leaves). `parse_cli(&CliSpec, argv)` + `format_cli_help(&spec)`:
long/short/cluster options, `--name=value`, `--no-<name>` negation,
`--` terminator, negative-number positionals, defaults, required,
choices, strict decimal numbers, help/version skipping required
checks, and deterministic exact help text (number defaults formatted
like the TypeScript edition's `String(number)`). Codes
`i18n.invalid` / `config.file_invalid` / `cli.invalid` (400),
`i18n.missing` (404); capabilities `i18n.translator`, `config.file`,
`cli.parser` (20 builtins). 324 tests total (284 core + 40 data).

**Slices 17-19 — SSE, HTTP client with retry, static files (2027-01-01).**
`encode_sse_event(&SseEventInput)` / `encode_sse_comment(text)` /
`parse_sse(input)` (BOM stripped, comments and unknown fields
ignored, last-event-id persists, retry does not, incomplete tail
discarded) and `SseHub` (sequence ids from 1, replay buffer with
eviction, channel subscribers via `subscribe(last_event_id)` —
`None` is live-only, `Some(0)` replays the whole buffer —
`unsubscribe(id)`, idempotent `close()`).
`HttpClient` (`new(options)` default transport,
`with_transport(options, closure)` injected): base-URL resolution,
header merge (request wins), retry on 408/425/429/500/502/503/504
and transport failures for idempotent methods (or
`retry_non_idempotent`), exponential backoff raised by
`Retry-After` (seconds or IMF-fixdate) and capped by
`max_delay_ms`; exhausted status returns the response, exhausted
transport failure is `client.failed` / `client.timeout` with an
`attempts` detail. The default transport is HTTP/1.1 over
`std::net::TcpStream` with chunked decoding and a per-attempt
deadline; HTTPS is `client.invalid` in this edition (documented
limit) and an injected transport cannot be interrupted by the
timeout. Helpers `retry_delay_ms`, `should_retry_status`,
`parse_retry_after`, convenience `get`/`post`.
`serve_static(root, url_path, &StaticOptions)` +
`content_type_for(path)`: traversal/backslash/NUL/symlink-escape
are `static.forbidden`, missing files and index-less directories
`static.not_found`, directory index, strong FNV-1a ETag,
`last-modified` IMF-fixdate, `cache-control`, conditional
304 (`If-None-Match` incl. `*`/weak/list, else
`If-Modified-Since`), single-range 206/416 (GET only, malformed
range ignored, 304 wins). Router gained `put()`/`delete()`
helpers. Codes `sse.invalid` / `client.invalid` /
`static.invalid` (400), `client.failed` (502), `client.timeout`
(504), `static.not_found` (404), `static.forbidden` (403);
capabilities `realtime.sse`, `http.client`, `http.static`
(17 builtins). 287 tests total (247 core + 40 data).

**Slices 14-16 — CORS + security headers, OpenAPI, multipart (2026-12-31).**
`cors_middleware(CorsOptions)`: exact/wildcard origin allowlist
(credentials + `"*"` rejected), preflight short-circuit (204 with
allow headers, or 403 problem), actual-response headers + `Vary`
merge. `security_headers_middleware(SecurityHeadersOptions)`: CSP,
frame options, referrer/permissions policies, COOP, nosniff,
opt-in HSTS; each option individually disableable.
`schema_to_json_schema(&Schema)` + `OpenApiBuilder` (`route(...)`,
`document()`, `to_json()`): deterministic OpenAPI 3.1 from route
specs and slice-2 schemas (params/query/headers/body/responses,
nullable as `anyOf`, defaults, enum), byte-identical JSON to the
TypeScript edition for the contract vectors.
`parse_multipart(body, content_type, MultipartOptions)` strict
multipart/form-data parser (fields + files with exact bytes) and
`safe_filename(name)`. HTTP adapter now also accepts PATCH and
OPTIONS; register an OPTIONS route for CORS preflight (middleware
runs on matched routes). Codes `cors.invalid` / `security.invalid`
/ `openapi.invalid` / `upload.invalid` (400), `upload.too_large`
(413); capabilities `http.cors`, `http.security_headers`,
`docs.openapi`, `upload.multipart`. 252 tests total
(212 core + 40 data).

**Slice 13 — event bus + metrics (2026-12-30).**
`EventBus` in `kian-core`: `on`/`once` return subscription ids
(never reused), `off(id)`, wildcard patterns (`user.*` matches
exactly one segment), `emit(event, &Value)` runs a
registration-order snapshot, collects handler failures
(`EmitResult {delivered, failures}`), once listeners removed before
their handler runs, handlers run outside the lock (re-entrant
on/off/emit safe). `MetricsRegistry`: counter/gauge/histogram with
labels, auto-registration on first use, help set once,
type/help/bucket conflicts rejected, deterministic `snapshot()` and
Prometheus `prometheus()` text (HELP/TYPE, cumulative buckets incl
`le="+Inf"`, label escaping). `metrics_middleware(Arc<...>)` records
`http_requests_total{method,status}` and
`http_request_duration_seconds{method}`. Codes `event.invalid` /
`metric.invalid` (400); capabilities `events.bus`, `metrics.registry`.

**Slice 12 — cache + rate limiting (2026-12-30).**
`MemoryCache<V>`: LRU eviction (get/set refresh recency), per-entry
TTL (explicit 0 never expires), `remember` (loader runs without the
lock; errors not cached), `keys()` LRU→MRU, exact `stats()`.
`RateLimiter`: fixed window anchored at first consume,
`check`/`peek` decisions, `rate_limit_middleware` buckets by
`auth.subject` (or a header, else `anonymous`), sets `x-ratelimit-*`
headers and returns a 429 problem response with `retry-after` when
denied. Codes `cache.invalid` / `rate.invalid` (400),
`rate.limited` (429); capabilities `cache.memory`, `rate.limit`.
228 tests total (188 core + 40 data).

**Slice 11 — authentication core (2026-12-29).**
Three backend capabilities in `kian-core`, zero crates (SHA-256,
HMAC-SHA256, PBKDF2, base64url and the strict payload JSON parser are
hand-written; randomness from `/dev/urandom`, fail-closed).
Passwords: `hash_password(password, iterations, salt)` is
PBKDF2-HMAC-SHA256 (default 600,000 iterations, 16-byte random salt)
encoded `kian-pbkdf2-sha256$v1$<iterations>$<salt>$<hash>` (base64url,
no padding); `verify_password` compares in constant time and returns
false for any malformed encoding; `password_needs_rehash` flags
malformed or below-target encodings. Tokens:
`sign_token(secret, SignTokenOptions)` mints a compact
header.payload.signature token (HMAC-SHA256, header exactly
`{"alg":"HS256","typ":"KIAN"}`, normative payload field order, custom
string claims sorted); `verify_token` checks structure, signature
(constant time), expiry (`auth.expired`), not-before, issued-at and
issuer/audience in that order — duplicate payload keys, non-plain-
decimal timestamps and tampering are `auth.unauthenticated`.
Sessions: `SessionStore` (interior-mutable, `&self` methods) issues
`ses_` + 64 hex ids, stores only their SHA-256, sliding expiry via
`get(id, now, touch)` capped by the absolute lifetime, plus `revoke`
/ `revoke_all` / `prune` / `count`. `auth_middleware(secret, options)`
requires exactly `Bearer <token>` and sets `auth.subject` /
`auth.roles` / `auth.expires_at` context; `require_roles(&[...])`
guards roles (`auth.forbidden`); `current_subject` / `current_roles`
read them back. Codes `auth.invalid` (400) / `auth.unauthenticated`
(401) / `auth.forbidden` (403) / `auth.expired` (401); capability
`auth.core` is a new built-in. 30 auth tests, 141 core tests, 181
tests total.

**Slice 10 — background jobs (2026-12-28).**
`JobQueue` (cloneable handle, `new()` = 1 worker,
`with_concurrency(n)`, `n == 0` is `job.invalid`
`{key: "concurrency"}`) runs registered handlers
`Fn(Value, JobContext) -> Result<Value>` on a fixed worker pool with
FIFO dispatch; payloads/results are the kernel `Value`, zero crates.
`enqueue(name, payload, JobOptions { id, max_attempts = 1,
retry_delay, delay })` returns the explicit id or auto `job-1`,
`job-2`, ... (skipping taken ids; ids stay taken after a job is
terminal). Unknown handler/id is `job.not_found`, duplicate
registration/id `job.duplicate`, empty name/id and
`max_attempts == 0` are `job.invalid` naming the key. Delayed jobs
respect their delay without blocking later due jobs; a failed attempt
retries after `retry_delay` until `max_attempts`, `attempts` counts
executions, and `status(id)` reports
`queued|running|succeeded|failed|cancelled` plus, only when failed,
the error as `(code, message)` — the handler's own code, or
`job.failed` for a caught panic (the worker survives). `cancel(id)` cancels queued/delayed/retry-waiting jobs at
once (they never run) and cooperatively flags a running job
(`ctx.is_cancelled()`), whose terminal state is then `cancelled`
whatever the handler returns; terminal jobs return `false`.
`wait(id)` blocks to a terminal status, `drain()` until nothing is
queued or running. `close()` is idempotent, rejects
register/enqueue with `job.closed`, cancels queued jobs, lets running
jobs finish (a failure after close starts no new attempt and ends
`cancelled` while attempts remain) and blocks until workers join
(from inside a handler it only initiates closing); dropping the last
handle closes without blocking. Capability `jobs.queue` is a new
built-in. 16 jobs tests, 111 core tests, 151 tests total.

**Slice 9 — data layer IIb: typed queries (2026-12-28).**
`db.query_typed(sql, params, &schema)` / `db.query_one_typed(...)`
(also on the transaction facade) validate each row against a slice-2
schema by column name, no coercion (TEXT `"1"` is not an integer,
INTEGER `7` is not a string, NULL only where nullable, unknown columns
rejected, missing required column is `validation.required`,
defaults/optional as slice 2) and return kernel `Value` objects.
Duplicate column names are `data.invalid` (`{key: "columns"}`) before
validation — never the raw layer's last-wins — including on empty
results. The first failing row is `validation.failed` with slice-2
details plus `row` (0-based); no partial result. `query_one_typed`
validates the first row only. An INTEGER beyond ±(2^53-1) into a
number/integer field is `validation.range`, never a lossy float; a
BLOB fails every schema type. Executor/closed/pool/constraint errors
propagate unchanged and a SQL error outranks validation. Capability
`data.typed_queries`. 40 data tests, 135 tests total.

**Slice 7 — data layer I: SQL executor (SQLite) (2026-12-22).**
New crate `crates/kian-data`, zero external crates: FFI directly to the
system `libsqlite3` (a host facility; `build.rs` locates it, including
systems that ship only the versioned runtime library — override with
`KIAN_SQLITE3_LIB_DIR`). `unsafe` is confined to this crate; `kian-core`
keeps `#![forbid(unsafe_code)]`. `Database::open(path, PoolConfig)`
(defaults pool 4, busy timeout 5000 ms; validated in order) opens the
whole pool eagerly — `:memory:` is a private shared-cache in-memory
database shared by the pool; every connection gets `foreign_keys=ON`
and the busy timeout, file databases also WAL + `synchronous=NORMAL`.
`query`/`query_one`/`execute` run exactly one raw statement (empty,
multi-statement and transaction-control SQL are `data.invalid`), bare
positional `?` parameters only (named `@name`/`:name`/`$name` and
numbered `?NNN` are rejected, never silently NULL), values
`Null|Integer(i64)|Real|Text|Blob`, duplicate columns last-wins in
`Row::get`. `transaction(mode, f)` (default immediate) checks out one
connection — commit on `Ok`, rollback on `Err`/panic — and nested
`tx.transaction(f)` is a savepoint; re-entrant use with no free
connection is `data.pool_exhausted`, never a deadlock. SQLite failures
carry the verbatim message plus `details.sqliteCode` (extended code);
constraints are `data.constraint` (409). `close()` is idempotent, use
after close is `data.closed`, closing inside a transaction is
`data.invalid` — including from another thread while a transaction is
in flight (no carve-out). Parity rules (FireFox re-review): `changes`
counts direct INSERT/UPDATE/DELETE only (0 for SELECT/PRAGMA/DDL/
EXPLAIN/REPLACE/VALUES, never stale, trigger/FK-cascade side effects not
counted; `changes` is not a general "did anything change" measure —
REPLACE reports 0 while its `last_insert_rowid` still moves), pool checkout is LIFO (TEMP tables and PRAGMAs are
connection-scoped), validation (scan/count/types) runs before prepare,
`file:` URI paths are rejected, pragma settings are read back at open,
and a connection left mid-transaction is discarded, never repooled.
Scanner parity (Amendments 2–4): a BOM is skipped at any token start,
$-start named parameters (`$$`, `@$`, `:$`) are rejected like any
named parameter, and columns named `by`/`like`/`glob`/`regexp`/
`match` inside a trigger CASE — including as the pattern or
escape-char right before the CASE-closing END — do not swallow the
next statement. Known residual (identical in both editions, false
rejection, no divergence): valid SQLite forms where the pattern itself
is a column named `like`/`glob`/`regexp`/`match` followed by
`ESCAPE end` (`by LIKE like ESCAPE end END`) or a chained pattern
operator (`by LIKE like LIKE end END`, likewise GLOB/REGEXP/MATCH)
inside a trigger CASE are currently rejected with `data.invalid` in
both editions.
`DATA_CAPABILITIES` = `data.sql`, `data.sqlite`, `data.migrations`,
`data.typed_queries` via
`register_data_capabilities`. Migrations (slice 8):
`db.migrate(&[Migration { id, statements }])` applies in list order, each
new migration in its own immediate transaction recorded in
`_kian_migrations(id, seq)`, already-applied ids are skipped, an applied
id missing from the list is `data.invalid`, and a failing migration rolls
back fully while earlier ones stay applied; returns
`MigrationResult { applied, skipped }` in list order.
Transaction-control statements (BEGIN/COMMIT/END/ROLLBACK/SAVEPOINT/
RELEASE as a statement's first token, after whitespace/BOM/comments,
case-insensitive) are rejected with `data.invalid` before any statement
of that migration executes — the whole migration is pre-scanned before
its transaction starts, so a COMMIT/ROLLBACK can never break the
tracking insert's atomicity; earlier migrations stay applied and
already-applied (skipped) migrations are not re-scanned. 38 data tests,
135 tests total.

**Slice 6 — config profiles & capabilities (2026-12-21).**
`Profile::{Development,Test,Production}` (default development) with
per-profile defaults (test: `warn`/1000 ms; production: `info`/10000 ms;
development unchanged `info`/5000 ms); explicit builder values always
win, in any order. `AppConfig::apply_env(pairs)` applies `KIAN_NAME`/
`KIAN_PROFILE`/`KIAN_LOG_LEVEL`/`KIAN_SHUTDOWN_TIMEOUT_MS` overrides
(env > explicit > profile defaults), unknown `KIAN_*` keys fail fast
with `config.invalid`, `AppConfig::from_env(name)` reads the real
environment (a valid-UTF8 `KIAN_*` key with a non-UTF8 value fails
fast with `config.invalid`; unrelated non-UTF8 pairs are skipped,
never a panic). Capability registry (`app.capabilities()`,
`app.require_capability(name)`): built-ins `config.profiles`,
`error.problem`, `http.server`, `schema.validation`;
unsupported/unknown is `capability.unsupported` (501), never a silent
fallback; duplicate/invalid registration are structured errors too.
89 tests total.

**Slice 5 — error→HTTP mapping, problem responses, request-id (2026-12-20).**
Complete explicit status mapping for every error code (`error_status(code)`).
Every HTTP error is an RFC 9457 problem body, exact field order
(`{"type":"about:blank","title","status","detail","code","requestId"}`),
`content-type: application/problem+json`, normative detail messages,
details/remediation/cause never on the wire, 405 keeps `allow`.
`problem_response(&err, request_id)` builds the same value in-process.
Request-id: a valid first `x-request-id` (1–128 chars of `[A-Za-z0-9._~-]`)
propagates, otherwise `req_` + 32 hex is generated (time+pid+counter,
zero crates); every response carries server-authoritative `x-request-id`
(handler-set value stripped), handlers see `req.request_id`, and a complete
id line received within the header cap propagates even on parse errors,
431 overflow and idle timeout. 76 tests total.

**Slice 4 — extractors + middleware (2026-12-19).** `router.use_middleware(mw)`
onion middleware (first registered is outermost; short-circuit; `next()`
twice is `handler.error`; runs only on matched routes) with a per-dispatch
string state bag (`req.context_get/set`). Extractors are manual functions
the handler/middleware calls (`query()` — `+` is space, duplicates
last-wins, bare key is `""`, strict percent-decoding: invalid
percent/UTF-8 is `http.bad_request`, raw non-BMP preserved; `header()` —
ASCII case-insensitive, duplicates join `", "`; `extract_params/
extract_query/extract_headers(req, schema)` — no coercion, a repeated
param name (`/:id/:id`) collapses last-wins;
`extract_json_body[_with]` — hand-written strict JSON parser, zero crates,
Content-Type not required, primitive JSON accepted, empty/invalid JSON is
`http.bad_request` with `reason` detail, lone surrogates and nesting
deeper than 128 rejected). Extractor errors put code + message on the
wire, never details. Idiomatic difference: integer-like keys keep
insertion order here; TS objects order them first. 69 tests total.

**Slice 3 — HTTP server adapter (2026-12-18).** `HttpServer::bind(Arc<App>, ServerConfig)`
(`host` default `127.0.0.1`, `port` default `0` = OS-assigned, `max_body_bytes` default
1048576, `request_timeout_ms` default 30000) on `std::net` only — thread per connection,
zero external crates. HTTP/1.1, one request per connection (`connection: close`, handler
`content-length` overwritten), GET/POST/PUT/DELETE only (other methods 501
`http.method_not_supported`), `Content-Length` bodies only (chunked 400
`http.bad_request`, oversized body 413 `http.payload_too_large`, oversized headers 431
`http.headers_too_large`, slow client 408 `http.request_timeout`, bind failure
`http.bind_failed`), errors as `{"error":{"code","message"}}` JSON (404/405 + `allow`/
422/503/500 mapping), handler panics caught as 500 `handler.error`, invalid handler
status/headers also 500. Graceful `stop()` (idempotent) drains in-flight requests up to
the app's `shutdown_timeout_ms`, then force-closes remaining sockets; dropping the
server releases the listening port. FireFox parity locks applied (exact wire
messages, validation order, 2^31-1 option caps, strict HTTP/1.1 parser,
handler status 200..599, absolute accept timeout, interior-mutability
`stop(&self)`/app lifecycle so stopping is observable and concurrent).
28 HTTP tests over real sockets, 58 tests total.

**Slice 2 — schema & validation (2026-12-17).** `Schema::string/number/integer/boolean/enumeration/array/object` + `optional()/nullable()/default()`, `validate()` collects every field error (`validation.required|type|enum|range|length|unknown_field`, deterministic order, unknown fields rejected, no coercion, string length in code points), `parse()` returns one `validation.failed`; invalid schemas fail at construction with `schema.invalid`. Input/output is the kernel `Value` enum (adapters convert at the boundary). 19 tests.

**Slice 1 — kernel skeleton (2026-12-16).** `crates/kian-core`: structured errors
(`config.invalid`, `route.not_found`, `route.method_not_allowed`, `route.duplicate`,
`app.invalid_state`, `handler.error`), validated config (`name` required, `logLevel`
default `info`, `shutdownTimeoutMs` default `5000`), leveled structured logger with
injectable sink, app lifecycle (`created -> configured -> running -> stopping -> stopped`,
idempotent `stop()`), and an in-memory router (`/users/:id` params). Zero external crates.

## Development

```sh
cd editions/rust
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo run --example demo   # 200 {"id":"42"}
```

See the repository [README](../../README.md) for product context.
