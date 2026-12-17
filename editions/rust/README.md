# Kian Rust

The independent Rust edition of Kian.

## Independence

Kian Rust owns its architecture, source code, APIs, compiler/build workflow, runtime strategy, UI and design-system implementation, package/dependency model, developer tools, tests, CI, documentation, examples, and release process.

It must not require the TypeScript edition, Node.js, TypeScript source, TypeScript tooling, or shared Kian internals to build and use its supported workflows.

Host facilities such as operating-system APIs, browser engines, or external database servers may be used where technically necessary and must be documented.

## Direction

The long-term goal is a Rust-native, end-to-end development ecosystem spanning UI, web, backend, data, native integrations, graphics, developer tooling, and distribution. These are roadmap areas, not shipped feature claims.

## Status

**Slice 2 — schema & validation (2026-12-17).** `Schema::string/number/integer/boolean/enumeration/array/object` + `optional()/nullable()/default()`, `validate()` collects every field error (`validation.required|type|enum|range|length|unknown_field`, deterministic order, unknown fields rejected, no coercion, string length in code points), `parse()` returns one `validation.failed`; invalid schemas fail at construction with `schema.invalid`. Input/output is the kernel `Value` enum (adapters convert at the boundary). 20 tests.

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
