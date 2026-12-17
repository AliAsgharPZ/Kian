# Kian TypeScript

The independent TypeScript edition of Kian.

## Independence

Kian TypeScript owns its architecture, source code, APIs, compiler/transformation and build workflow, runtime strategy, UI and design-system implementation, package/dependency model, developer tools, tests, CI, documentation, examples, and release process.

It must not require the Rust edition, Rust source, Cargo, Rust tooling, or shared Kian internals to build and use its supported workflows.

TypeScript is transformed to JavaScript for execution in a JavaScript host/runtime. A browser or another compatible JavaScript execution environment is an explicit host facility, not a Kian shared runtime.

## Direction

The long-term goal is a TypeScript-native, end-to-end development ecosystem spanning UI, web, backend, data, native integrations, graphics, developer tooling, and distribution. These are roadmap areas, not shipped feature claims.

## Status

**Slice 2 — schema & validation (2026-12-17).** `s.string/number/integer/boolean/enum/array/object` + `optional()/nullable()/default()`, `validate()` collects every field error (`validation.required|type|enum|range|length|unknown_field`, deterministic order, unknown fields rejected, no coercion, string length in code points), `parse()` throws one `validation.failed`; invalid schemas fail at construction with `schema.invalid`. `Infer<typeof schema>` gives the typed value. 20 tests.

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
npm test      # node:test, 20 tests
npm run typecheck
node examples/demo.ts   # 200 {"id":"42"}
```

See the repository [README](../../README.md) for product context.
