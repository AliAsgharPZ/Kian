# Roadmap

This roadmap describes the intended sequence. Dates and release numbers are deliberately omitted until scope and capacity are validated.

## Phase 0 — Foundation and evidence
- [x] Establish project identity and initial repository structure.
- [x] Record the two-independent-editions constraint.
- [x] Publish a first-pass competitive landscape and research methodology.
- [ ] Select an explicit open-source license.
- [ ] Define governance, maintainers, and contribution review rules.
- [ ] Turn the broad vision into a scoped product requirements document.
- [ ] Establish a competitor inventory with versioned evidence.

## Phase 1 — Architecture and specifications
- [ ] Define package boundaries for each edition.
- [ ] Define configuration and project manifest formats.
- [ ] Define error taxonomy and diagnostic format.
- [ ] Define component, state, event, and lifecycle contracts.
- [ ] Define routing and data-loading contracts.
- [ ] Define backend, validation, and serialization contracts.
- [ ] Define capability detection and platform support vocabulary.
- [ ] Define the conformance test format.
- [ ] Publish architecture decision records for major trade-offs.

## Phase 2 — Minimal vertical slice in both editions
The first vertical slice should prove independence, not breadth:
- [ ] Create a project using the edition-specific CLI.
- [ ] Render a small accessible UI.
- [ ] Manage state and user input.
- [ ] Navigate between two routes or views.
- [ ] Call a backend endpoint.
- [ ] Validate input and return structured errors.
- [ ] Run unit and integration tests.
- [ ] Produce a reproducible build.
- [ ] Demonstrate the Rust edition without Node/TypeScript.
- [ ] Demonstrate the TypeScript edition without Rust/Cargo.

## Phase 3 — Web foundation
- [ ] Development server and hot reload.
- [ ] Production build and source maps.
- [ ] Browser compatibility and accessibility tests.
- [ ] SSR and static generation strategy.
- [ ] Data fetching, caching, and forms.
- [ ] PWA and browser extension feasibility prototypes.

## Phase 4 — Backend and data
- [ ] HTTP server and middleware.
- [ ] Authentication and authorization primitives.
- [ ] Database drivers and migrations.
- [ ] Realtime and background task APIs.
- [ ] OpenAPI/JSON Schema integration.
- [ ] Security review and deployment adapters.

## Phase 5 — Desktop and mobile
- [ ] Select renderer/shell strategy based on prototypes.
- [ ] Desktop windowing, filesystem, notifications, menus, and packaging.
- [ ] Android and iOS lifecycle and native API adapters.
- [ ] Signing, release, update, and store workflows.
- [ ] Accessibility and platform-specific interaction tests.

## Phase 6 — Graphics, CLI/TUI, edge, and embedded
- [ ] Graphics abstraction and GPU capability detection.
- [ ] CLI and TUI packages.
- [ ] Edge/serverless adapters.
- [ ] Embedded feasibility study for Rust.
- [ ] Explicit TypeScript host/runtime support policy.
- [ ] TV and wearable feasibility studies.

## Phase 7 — Ecosystem and stable release
- [ ] Package registry/discovery strategy.
- [ ] Plugin and adapter APIs.
- [ ] Versioned documentation and migration tooling.
- [ ] Long-term support and deprecation policy.
- [ ] Release signing and supply-chain security.
- [ ] Independent adoption and usability evaluation.

## Release principles

- A feature is not complete until documented, tested, and supported on its declared targets.
- Rust and TypeScript releases must not depend on one another.
- A feature may ship in one edition before the other only when the difference is explicit in the parity matrix.
- Experimental targets must never be advertised as stable.
- Benchmarks must be reproducible and include negative results.
