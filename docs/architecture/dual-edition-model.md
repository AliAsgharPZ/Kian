# Independent Rust and TypeScript Editions

## Decision

Kian will maintain two independent first-class editions. Neither is the frontend of the other, and neither is required to build or run the other.

## User-facing promise

A developer choosing Kian Rust should be able to:
- Create and manage a project with Rust-oriented tools.
- Build UI and application logic in Rust.
- Build backend services and data access in Rust.
- Build and test supported targets using the Rust edition's own workflow.
- Ship without authoring TypeScript or installing the TypeScript edition.

A developer choosing Kian TypeScript should be able to do the equivalent entirely in TypeScript, without requiring Rust or the Rust edition.

This promise is a product requirement and must be tested, not merely stated in marketing.

## Independent implementation

Each edition owns:
- Its public APIs and idiomatic language bindings.
- Its compiler/transformation and build pipeline.
- Its development server and CLI.
- Its runtime/execution strategy for supported targets.
- Its package and dependency model.
- Its test and debugging integrations.
- Its release artifacts and installation requirements.

Underlying platform components may differ. For example, a TypeScript web target may rely on browser JavaScript execution, while a Rust web target may compile to WebAssembly. That is acceptable if the user-facing capability contract is met and the difference is documented.

## Parity without forced identical internals

Parity means comparable capabilities and behavior, not identical source code or identical API syntax.

For each capability, define:
- User story and expected behavior.
- API-level contract.
- Error and edge-case behavior.
- Security and permission model.
- Platform availability.
- Performance expectations and measurement method.
- Conformance tests.

Each edition can implement the contract idiomatically. Any intentional difference must be documented and approved.

## Shared specifications

Use language-neutral formats where practical:
- Markdown and structured RFCs for design.
- JSON/YAML schemas for configuration and fixtures.
- OpenAPI/JSON Schema or protocol definitions for network contracts.
- Token formats for design systems.
- Golden test cases for serialization, routing, validation, and rendering behavior.

Do not force all internal data structures into a lowest-common-denominator model.

## Interoperability

Optional integration may use:
- HTTP and WebSocket APIs.
- JSON, CBOR, or protocol buffers.
- WebAssembly and component-model boundaries.
- FFI or platform-native interfaces.

The default install and build path for each edition must remain independent.

## CI requirements

CI must include:
- Rust edition build/test jobs that do not install Node or TypeScript toolchains unless a clearly isolated test utility requires it.
- TypeScript edition build/test jobs that do not install Rust or Cargo.
- Shared specification validation.
- Cross-edition conformance tests that compare observable behavior without sharing runtime dependencies.
- Platform matrix jobs with explicit unsupported/experimental labels.

## Anti-patterns

- Rust core with a TypeScript-only UI presented as a complete Rust edition.
- TypeScript APIs that shell out to Cargo for normal builds.
- A single runtime with two thin language bindings.
- Shared generated code that makes one edition impossible to build alone.
- A parity claim based only on package names rather than tested user workflows.
