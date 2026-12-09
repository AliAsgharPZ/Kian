# Independent Rust and TypeScript Editions

## Decision

Kian has two independent first-class editions. Neither is the frontend, backend, wrapper, compatibility layer, or prerequisite of the other.

## The only shared point

The only intended commonality is the externally observable result: for agreed use cases, both editions should let users achieve equivalent outcomes and behavior.

This does **not** mean shared APIs, internal contracts, source, architecture, toolchains, or tests. Each edition is free to solve the same user problem differently.

## Complete implementation independence

Each edition independently owns and develops:

- Source code and internal architecture.
- Language processing and compilation/transformation.
- Runtime and execution strategy.
- UI engine, component system, styling engine, and design-system implementation.
- Routing, state, forms, data, networking, backend, and API implementations.
- CLI, development server, build system, package manager, dependency resolution, and registry strategy.
- Testing, debugging, profiling, diagnostics, and CI infrastructure.
- Documentation, examples, tutorials, and developer tools.
- Dependencies and release workflows.
- Internal specifications and implementation plans.

There must be no mandatory shared source, generated code, internal specification, design token implementation, test harness, CI workflow, development tool, dependency, or package.

The editions may have entirely different repository layouts, development methods, release cycles, API shapes, and implementation priorities.

## Host-platform facilities

Kian should build its own framework-owned capabilities rather than wrapping an unrelated framework as its core. Some facilities necessarily come from the execution host or platform. Examples include a browser engine, the operating system's native APIs, a JavaScript engine for TypeScript execution, and an external database server.

These are explicit host/platform facilities, not shared Kian implementations. Each edition may rely on different host facilities where appropriate. Their use, constraints, and security boundaries must be documented independently.

The TypeScript edition ultimately executes through a JavaScript host/runtime. TypeScript source is transformed to JavaScript for execution; Kian must not claim that TypeScript can execute without a JavaScript execution environment.

## Equivalent outcomes

Each edition defines and validates its own implementation. Product-level comparisons may assess whether agreed user workflows produce equivalent results, but this must not introduce shared internal test infrastructure or force identical APIs.

Where a capability differs by platform or edition, document that difference honestly. Do not claim parity based only on package names or roadmap entries.

## Non-goals

- A Rust core with a TypeScript-only UI presented as two complete editions.
- A TypeScript edition that shells out to Cargo for normal development.
- One shared runtime with two thin language bindings.
- A shared lowest-common-denominator architecture.
- Shared implementation specifications or test harnesses.
- Mandatory dependencies on the other edition.

## Validation principle

Each edition must be independently installable, buildable, testable, and usable for its supported workflows using only its own development environment and explicitly documented host facilities.
