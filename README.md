# Kian

**A unified, open-source development ecosystem with two independent, first-class editions: Rust and TypeScript.**

Kian is an ambitious, modular framework project for building software across the web, server, desktop, mobile, command-line, graphics, and embedded environments.

Its defining architectural promise is simple:

- **Kian Rust** is a complete Rust-native development edition. A developer should be able to build an end-to-end product without writing TypeScript or depending on the TypeScript edition.
- **Kian TypeScript** is a complete TypeScript-native development edition. A developer should be able to build an end-to-end product without writing Rust or depending on the Rust edition.

These are parallel implementations of one product vision—not a Rust backend with a TypeScript frontend, and not language bindings around one shared runtime.

> **Project status:** Pre-implementation / architecture and research phase. The roadmap describes intended capabilities, not features that are already shipped.

## Why Kian?

Today's development landscape is powerful, but fragmented. Teams often assemble a frontend framework, router, styling system, backend framework, database layer, build tool, desktop wrapper, mobile toolchain, test runner, and deployment adapters from separate projects. Each choice brings its own conventions, configuration, lifecycle, documentation, and compatibility constraints.

Kian aims to provide a coherent, modular path through that landscape while preserving choice and avoiding unnecessary lock-in.

## Two independent editions

| | Kian Rust | Kian TypeScript |
|---|---|---|
| Primary language | Rust | TypeScript |
| Own implementation | Yes | Yes |
| Own build and development tools | Yes | Yes |
| Own runtime / execution model | Yes | Yes |
| Own package and module strategy | Yes | Yes |
| End-to-end use without the other edition | Required | Required |
| Optional interoperability | Possible through documented boundaries | Possible through documented boundaries |

The editions may share **language-neutral specifications, design tokens, documentation concepts, compatibility tests, and product principles**. They must not require each other's source code, compiler, package manager, runtime, or build pipeline.

## Intended capability areas

Kian is planned as a modular ecosystem, not a UI library alone:

- **Application UI:** components, layouts, accessibility, forms, routing, state, styling, themes, animation, and design-system tooling.
- **Web platform:** browser rendering, DOM integration, SSR, streaming, hydration, static generation, PWA, and browser extensions.
- **Backend and full-stack:** HTTP, APIs, middleware, authentication, authorization, validation, realtime, server rendering, and background work.
- **Data:** database drivers, query tools, migrations, schema management, and optional ORM layers.
- **Native applications:** desktop and mobile application shells, native APIs, lifecycle integration, packaging, and signing workflows.
- **Graphics and interactive applications:** 2D/3D rendering, GPU access, animation, input, and game-oriented primitives.
- **Developer tooling:** CLI, project generator, dev server, compiler/build pipeline, diagnostics, debugging, testing, profiling, and documentation tools.
- **Deployment and operations:** target adapters, reproducible builds, release automation, and deployment integrations.
- **Extensibility:** plugins, adapters, integrations, templates, and a discoverable package ecosystem.

Not every capability will be available on every target at the same time. Platform support will be documented per feature and verified by conformance tests.

## Design principles

1. **Language independence:** neither edition is a wrapper or prerequisite for the other.
2. **Capability parity:** equivalent product capabilities and behavioral contracts across editions, with idiomatic APIs where appropriate.
3. **Modularity:** users can adopt only the layers they need.
4. **Standards first:** prefer established web, networking, accessibility, and platform standards over proprietary reinvention.
5. **Explicit trade-offs:** document performance, binary size, portability, maturity, and platform limitations.
6. **Predictability:** stable conventions, clear diagnostics, migration guides, and deliberate compatibility policies.
7. **AI-readable engineering:** machine-readable specifications, small packages, examples, deterministic tests, and clear repository conventions—without treating generated code as automatically correct.
8. **Open development:** public decisions, reproducible benchmarks, transparent roadmap, and community feedback.

## Repository layout

```text
.
├── editions/
│   ├── rust/             # Independent Rust workspace
│   └── typescript/       # Independent TypeScript workspace
├── specs/                # Language-neutral contracts and conformance cases
├── tools/                # Repository, parity, and release tooling
├── examples/             # End-to-end examples for both editions
├── docs/
│   ├── architecture/
│   ├── decisions/
│   └── research/
└── .github/
    ├── ISSUE_TEMPLATE/
    └── PULL_REQUEST_TEMPLATE.md
```

The implementation directories will be populated incrementally. The repository is intentionally not pretending that planned packages already exist.

## Research and architecture

- [Product requirements](docs/product-requirements.md)
- [Competitive landscape](docs/research/competitive-landscape.md)
- [Competitor dossiers](docs/research/competitor-dossiers.md)
- [Developer feedback and AI-assisted development](docs/research/developer-feedback-and-ai.md)
- [Research methodology and evidence policy](docs/research/methodology.md)
- [Architecture overview](docs/architecture/overview.md)
- [Independent editions](docs/architecture/dual-edition-model.md)
- [Platform capability matrix](docs/architecture/platform-matrix.md)
- [Architecture decision 0001: independent editions](docs/decisions/0001-independent-editions.md)
- [Roadmap](ROADMAP.md)

## Current status

Kian is at the foundation stage. The immediate work is to turn the vision into testable contracts, define the minimum vertical slice for each edition, validate platform assumptions, and only then begin implementation.

No performance, compatibility, security, or platform-support claims should be treated as established until they are backed by reproducible tests and published evidence.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Early contributions are especially useful in architecture review, competitor research, platform feasibility, specification design, and small proof-of-concept experiments.

## Security

Please report suspected vulnerabilities privately. See [SECURITY.md](SECURITY.md).

## License

Kian is licensed under the [Apache License 2.0](LICENSE). You may use, modify, and redistribute the project, including in commercial products, subject to the license terms. The license includes an explicit patent grant and requires preservation of applicable notices and notices of modified files.
