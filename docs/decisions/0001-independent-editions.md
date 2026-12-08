# ADR 0001: Two Independent First-Class Editions

- **Status:** Accepted as a product constraint
- **Date:** 2026-12-08
- **Decision owners:** Kian maintainers

## Context

Kian is intended to provide a coherent development ecosystem in both Rust and TypeScript. A split architecture in which Rust only provides a backend and TypeScript only provides the frontend would not satisfy the product goal. Neither should be a required implementation dependency of the other.

## Decision

Maintain two independent editions:
- Kian Rust
- Kian TypeScript

Both editions target equivalent product capabilities where technically applicable. They may use different internal architectures and idiomatic APIs.

## Allowed shared assets

- Specifications and behavioral contracts.
- Design tokens and neutral asset formats.
- Documentation structure and terminology.
- Test fixtures and conformance data.
- Compatibility and governance policies.

## Prohibited mandatory coupling

- Rust edition requiring TypeScript source or toolchain.
- TypeScript edition requiring Rust source, Cargo, or a Rust runtime.
- Shared runtime or compiler that makes one edition a wrapper around the other.
- Build pipelines that require the opposite edition.

## Consequences

**Positive**
- Users can choose one language and remain within it.
- Each edition can use the best native ecosystem foundations.
- Product behavior can remain consistent through shared contracts.

**Costs**
- Implementation and maintenance effort is higher.
- Parity must be continuously tested.
- Some platform capabilities will differ because host runtimes and OS APIs differ.

## Validation

A clean environment with only the relevant language toolchain must be able to install, build, test, and run each edition's supported vertical slice.
