# Kian TypeScript — Quickstart

Kian TypeScript is the independent TypeScript edition of Kian. It needs
nothing from the Rust edition: no Cargo, no Rust source, no shared internals.
The core package (`@kian/core`) has zero runtime dependencies and runs on a
Node.js LTS host; the data package (`@kian/data`) builds on `node:sqlite`.

## Prerequisites

- Node.js LTS (the examples run TypeScript directly, as the test suite does)
- npm, only for the dev-only tooling (`typescript`, `@types/node`)

## Run the examples

```sh
git clone https://github.com/AliAsgharPZ/Kian.git
cd Kian/editions/typescript/packages/core
npm install            # dev-only: typescript + @types/node
node examples/demo.ts        # smallest route: 200 {"id":"42"}
node examples/task-api.ts    # practical example, see below
npm test                     # full core test suite
npm run typecheck
```

## The practical example: `examples/task-api.ts`

A tiny in-memory task API that exercises the pieces you will use daily:

1. **Config + profile** — `createApp({ name: "task-api", profile: "test" })`.
   Profiles (`development` | `test` | `production`) set log-level and
   shutdown-timeout defaults; explicit values always win, and
   `loadConfig` / `loadConfigFromEnv` layer `KIAN_*` environment overrides
   on top. Unknown keys fail fast with `config.invalid`.
2. **Capabilities** — `app.requireCapability("jobs.queue")` checks a built-in
   capability at boot. Unsupported names are a structured
   `capability.unsupported` error, never a silent fallback.
3. **Middleware** — `app.router.use(...)` onion middleware, first registered
   is outermost, runs only on matched routes, shares a per-request
   `req.context` string bag with the handler.
4. **Routing** — `app.router.post("/tasks", handler)` and
   `app.router.get("/tasks/:id", handler)` with `:param` segments.
5. **Schema-validated input** — `extractJsonBody(req, schema)` parses the
   JSON body and validates it against an `s.object({...})` schema: defaults
   are applied (`priority: "normal"`, `done: false`), unknown fields are
   rejected, and there is no coercion (`"1"` is not an integer).
   `Infer<typeof schema>` gives you the typed value.
6. **Problem responses** — thrown `KianError`s become RFC 9457 problem
   bodies via `problemResponse(err, requestId)`: validation failures are
   `422 validation.failed`, missing routes `404 route.not_found`, and error
   details never reach the wire.
7. **Background jobs** — `new JobQueue({ concurrency: 1 })`,
   `register(name, handler)`, `enqueue(name, payload, { maxAttempts,
   retryDelayMs })`, `wait(id)` for the terminal snapshot. The example's
   `notify` job fails once and succeeds on retry.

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
code, and shape are the contract.

## From in-process dispatch to real HTTP

The example dispatches in-process (`app.dispatch(...)`) so it runs anywhere
with no sockets. The same handlers serve real HTTP through the server
adapter:

```ts
import { serve } from "../src/index.ts";

app.start();
const server = await serve(app, { host: "127.0.0.1", port: 3000 });
// ... later:
await server.stop();  // drains in-flight requests, then force-closes
app.stop();
```

Every HTTP error is the same problem body the example prints, and every
response carries a server-authoritative `x-request-id` (a valid incoming
`x-request-id` header propagates).

## Data layer

`packages/data` (`@kian/data`) is the SQL layer on `node:sqlite`:
`openDatabase({ path, poolSize, busyTimeoutMs })`, raw SQL with bare `?`
parameters via `query` / `queryOne` / `execute`, `transaction(fn)`,
`db.migrate([{ id, statements }])`, and typed queries
(`db.queryTyped(sql, params, schema)`) that validate rows against the same
schemas used for HTTP input. See the edition README for the exact contract
and `packages/data/test/` for executable specifications.

## Where to go next

- Edition README (`README.md` next to this file): slice-by-slice status and
  the precise behavioral contract.
- `packages/core/test/`: the test suite is the executable specification.
- Repository README (`../../README.md`): product context and the
  independent-editions rule.
