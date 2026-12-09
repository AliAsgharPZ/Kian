# ADR 0001: Fully Independent Rust and TypeScript Editions

- **Status:** Accepted
- **Date:** 2026-12-09
- **Decision owners:** Kian maintainers

## Context

Kian is intended to provide a complete development ecosystem in both Rust and TypeScript. The two editions must not be a split frontend/backend product, two bindings over one runtime, or implementations coupled through shared internal infrastructure.

## Decision

Kian will maintain two fully independent editions:

- Kian Rust
- Kian TypeScript

**The only thing shared is the intended externally observable result:** equivalent outcomes and behavior for agreed user workflows.

There is no shared implementation layer or mandatory internal artifact.

## Independence requirements

The editions do not share:

- Source code or generated implementation code.
- Internal architecture or implementation specifications.
- Compiler, runtime, toolchain, or build system.
- Package manager, registry, dependency graph, or required dependencies.
- UI engine, component implementation, styling engine, or design-system implementation.
- API, backend, database, networking, or platform integration implementation.
- Documentation implementation, examples, or tutorials.
- Test infrastructure, test harnesses, CI pipelines, debugging tools, or developer tooling.
- Repository structure, development process, or release workflow.

Each edition may use a different architecture, API design, folder layout, development method, and implementation sequence.

## Host facilities

Unavoidable host facilities are allowed and are not considered shared Kian components. Examples include browser engines, operating-system APIs, JavaScript execution environments, and external database servers. Each edition must document its own host dependencies and limitations.

The TypeScript edition uses JavaScript execution as its host environment after TypeScript transformation. Kian must not claim TypeScript executes without a JavaScript engine.

## Consequences

**Benefits**
- Each edition can pursue the architecture best suited to its language.
- Users can choose one edition without installing or learning the other.
- No hidden coupling makes one implementation a prerequisite for the other.

**Costs**
- The same product capabilities may need to be designed and implemented twice.
- Maintenance and research costs are higher.
- Equivalent behavior must be evaluated independently for each edition.
- Platform support and maturity may differ.

## Validation

Each edition must independently install, build, test, and run its supported workflows using its own development environment and explicitly documented host facilities. No shared internal test infrastructure may be required.
