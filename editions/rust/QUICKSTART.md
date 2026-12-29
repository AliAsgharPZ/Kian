# Kian Rust — Quickstart

Kian Rust is the independent Rust edition of Kian. It needs nothing from the
TypeScript edition: no Node.js, no TypeScript source, no shared internals.
The core crate (`kian-core`) has zero external crates and forbids `unsafe`;
the data crate (`kian-data`) talks to the system `libsqlite3` through FFI
confined to that crate.

## Prerequisites

- A stable Rust toolchain (`cargo`, `rustc`)
- For the data crate only: the system SQLite library (`libsqlite3`);
  `build.rs` locates it, including versioned-only runtime libraries —
  override with `KIAN_SQLITE3_LIB_DIR` if needed

## Run the examples

```sh
git clone https://github.com/AliAsgharPZ/Kian.git
cd Kian/editions/rust
cargo run --example demo       # smallest route: 200 {"id":"42"}
cargo run --example task_api   # practical example, see below
cargo test                     # full workspace test suite
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

## The practical example: `crates/kian-core/examples/task_api.rs`

A tiny in-memory task API that exercises the pieces you will use daily:

1. **Config + profile** — `AppConfig::new("task-api").with_profile(Profile::Test)`.
   Profiles (`Development` | `Test` | `Production`) set log-level and
   shutdown-timeout defaults; explicit builder values always win in any
   order, and `apply_env` / `AppConfig::from_env` layer `KIAN_*` environment
   overrides on top. Unknown `KIAN_*` keys fail fast with `config.invalid`.
2. **Capabilities** — `app.require_capability("jobs.queue")?` checks a
   built-in capability at boot. Unsupported names are a structured
   `capability.unsupported` error, never a silent fallback.
3. **Middleware** — `app.router_mut().use_middleware(...)` onion middleware,
   first registered is outermost, runs only on matched routes, shares a
   per-request context (`req.context_set` / `req.context_get`) with the
   handler.
4. **Routing** — `app.router_mut().post("/tasks", handler)?` and
   `.get("/tasks/:id", handler)?` with `:param` segments
   (`req.param("id")`).
5. **Schema-validated input** — `extract_json_body_with(req, &schema)`
   parses the JSON body and validates it against a `Schema::object(...)`:
   defaults are applied (`priority: "normal"`, `done: false`), unknown
   fields are rejected, and there is no coercion (`"1"` is not an integer).
   Values are the kernel `Value` enum — zero crates, no serde.
6. **Problem responses** — returned `KianError`s become RFC 9457 problem
   bodies via `problem_response(&err, Some(request_id))`: validation
   failures are `422 validation.failed`, missing routes
   `404 route.not_found`, and error details never reach the wire.
7. **Background jobs** — `JobQueue::with_concurrency(1)?`,
   `register(name, handler)?`, `enqueue(name, payload, JobOptions::default()
   .with_max_attempts(2).with_retry_delay(...))?`, `wait(&id)?` for the
   terminal status. The example's `notify` job fails once and succeeds on
   retry.

Expected output (request ids are pinned in the example, so it is stable):

```text
201 {"id":1,"title":"Write the quickstart","priority":"high","done":false}
200 {"id":1,"title":"Write the quickstart","priority":"high","done":false}
422 {"type":"about:blank","title":"Unprocessable Entity","status":422,"detail":"Validation failed with 2 error(s); first at \"title\": expected string with at least 1 characters.","code":"validation.failed","requestId":"example-1"}
404 {"type":"about:blank","title":"Not Found","status":404,"detail":"No task 99.","code":"route.not_found","requestId":"example-1"}
notified {"taskId":1} attempt 2
job job-1 succeeded attempts 2
```

The `detail` text of the 422 line is the validation message; the status,
code, and shape are the contract. The user-visible behavior matches the
TypeScript edition's `task-api.ts` example — equivalent results, independent
implementations.

## From in-process dispatch to real HTTP

The example dispatches in-process (`app.dispatch(request)`) so it runs
anywhere with no sockets. The same handlers serve real HTTP through the
server adapter on `std::net`:

```rust
use std::sync::Arc;
use kian_core::{HttpServer, ServerConfig};

app.start()?;
let server = HttpServer::bind(Arc::new(app), ServerConfig::default())?;
println!("listening on {}", server.port());
// ... later:
server.stop()?;  // drains in-flight requests, then force-closes
```

Every HTTP error is the same problem body the example prints, and every
response carries a server-authoritative `x-request-id` (a valid incoming
`x-request-id` header propagates).

## Data layer

`crates/kian-data` is the SQL layer on SQLite: `Database::open(path,
PoolConfig::default())`, raw SQL with bare `?` parameters via `query` /
`query_one` / `execute`, `transaction(mode, f)` with savepoint nesting,
`db.migrate(&[Migration { id, statements }])`, and typed queries
(`db.query_typed(sql, params, &schema)`) that validate rows against the
same schemas used for HTTP input. See the edition README for the exact
contract and `crates/kian-data/tests/` for executable specifications.

## Where to go next

- Edition README (`README.md` next to this file): slice-by-slice status and
  the precise behavioral contract.
- `crates/kian-core/tests/`: the test suite is the executable specification.
- Repository README (`../../README.md`): product context and the
  independent-editions rule.
