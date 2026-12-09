# Roadmap

This roadmap describes the intended sequence, not committed dates. Kian Rust and Kian TypeScript progress independently; a phase or feature may be reached at different times in each edition.

## Phase 0 — Product foundation
- [x] Establish project identity and initial repository structure.
- [x] Record the fully independent-editions constraint.
- [x] Publish initial competitive research and project requirements.
- [ ] Select and verify the project license.
- [ ] Define governance, maintainers, and contribution review rules.
- [ ] Select the first primary user segment for each edition.

## Phase 1 — Independent architecture
For each edition separately:
- [ ] Define internal architecture and package boundaries.
- [ ] Define its project configuration and module conventions.
- [ ] Define its compiler/transformation and build strategy.
- [ ] Define its runtime and host-platform boundaries.
- [ ] Define its public API and error model.
- [ ] Define its package/dependency strategy.
- [ ] Define its own testing, CI, debugging, and documentation workflow.
- [ ] Record edition-specific architecture decisions.

No shared internal specifications, toolchains, tests, dependencies, or CI are part of this phase.

## Phase 2 — Minimal vertical slice
Build and validate a small end-to-end workflow independently in each edition:
- [ ] Create a project using its own CLI.
- [ ] Render an accessible UI.
- [ ] Manage state and user input.
- [ ] Navigate between views or routes.
- [ ] Call a backend endpoint.
- [ ] Validate input and return structured errors.
- [ ] Run its own unit and integration tests.
- [ ] Produce a reproducible build.
- [ ] Verify the Rust workflow without TypeScript/Node tooling.
- [ ] Verify the TypeScript workflow without Rust/Cargo.
- [ ] Compare user-visible outcomes for selected workflows without coupling internals.

## Phase 3 — Web foundation
Each edition independently evaluates and implements:
- [ ] Development server and hot reload.
- [ ] Production build and source maps.
- [ ] Browser compatibility and accessibility tests.
- [ ] SSR and static generation strategy.
- [ ] Data fetching, caching, and forms.
- [ ] PWA and browser-extension feasibility.

## Phase 4 — Backend and data
- [ ] HTTP server and middleware.
- [ ] Authentication and authorization integrations.
- [ ] Database drivers and migrations.
- [ ] Realtime and background task APIs.
- [ ] API documentation and validation integrations.
- [ ] Security review and deployment adapters.

## Phase 5 — Desktop and mobile
- [ ] Select renderer/shell strategy using edition-specific prototypes.
- [ ] Desktop windowing, filesystem, notifications, menus, and packaging.
- [ ] Android and iOS lifecycle and native API adapters.
- [ ] Signing, release, update, and store workflows.
- [ ] Accessibility and platform-specific interaction tests.

## Phase 6 — Graphics, CLI/TUI, edge, and embedded
- [ ] Graphics abstraction and GPU capability detection.
- [ ] CLI and TUI capabilities.
- [ ] Edge/serverless adapters.
- [ ] Embedded feasibility study, especially for Rust.
- [ ] Explicit TypeScript host/runtime support policy.
- [ ] TV and wearable feasibility studies.

## Phase 7 — Ecosystem and stable releases
- [ ] Independent package discovery and distribution strategies.
- [ ] Edition-specific plugin and adapter APIs.
- [ ] Versioned documentation and migration tooling.
- [ ] Long-term support and deprecation policies.
- [ ] Release signing and supply-chain security.
- [ ] Independent adoption and usability evaluation.

## Release principles

- A feature is complete only when implemented, documented, and tested in the edition that claims it.
- Rust and TypeScript releases never depend on one another.
- A feature may ship in one edition before the other; describe the difference explicitly.
- Experimental targets must never be advertised as stable.
- Benchmarks must be reproducible and include negative results.
- Product-level outcome comparisons must not create shared internal infrastructure.
