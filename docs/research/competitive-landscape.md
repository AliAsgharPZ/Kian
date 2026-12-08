# Competitive Landscape: Kian

**Research snapshot:** 8 December 2026  
**Scope:** Application frameworks, languages, UI/rendering, build systems, runtimes, backend/data, native targets, deployment, testing, security, and developer tooling.  
**Status:** Broad strategic review, not an exhaustive census or a substitute for version-pinned audits and controlled benchmarks.

## 1. Executive summary

Kian does not face one competitor. Its ambition spans several markets usually served by specialized products. It competes directly with some frameworks, indirectly with complete stacks, and indirectly again with the tools developers already trust.

**Kian's opportunity is integration quality and predictable cross-platform capability, not a blanket claim of superiority.** A new ecosystem cannot realistically outcompete React's package breadth, Node's compatibility, Cargo's maturity, Flutter's mobile workflow, or Godot's game-production tooling at launch. It can earn adoption by making selected workflows simpler, more coherent, more inspectable, and more reliable.

Non-negotiable product constraints:
- Kian Rust and Kian TypeScript are independent, first-class editions.
- Either edition must build, test, deploy, and run without installing or invoking the other edition's language toolchain.
- Shared language-neutral contracts and conformance tests are allowed; runtime/build dependencies between editions are not.
- APIs may be idiomatic per language while observable behavior remains consistent.
- Cross-platform claims must be capability-specific: OS, renderer, native APIs, packaging, accessibility, lifecycle, and minimum versions all matter.
- Modularity must be real: UI, router, server, data, and CLI layers should be independently adoptable.
- Open source also requires governance, security response, compatibility policy, documentation, and sustainable maintenance.

Kian should be a **modular application-development platform with two independent language editions**, not a new programming language, a single UI framework, or a thin wrapper around one runtime.

Its most defensible promises:
1. One coherent project lifecycle: create, develop, test, build, inspect, package, deploy.
2. Independent Rust and TypeScript experiences with measurable behavioral parity.
3. Explicit execution boundaries and platform capability reporting.
4. Actionable diagnostics, tested examples, migration guarantees, predictable releases.
5. A small stable core, optional integrations, and escape hatches to established ecosystems.
6. Human- and agent-readable documentation backed by executable examples and machine-readable specifications.

## 2. Scope and research method

### Relationship types
- **Direct competitor:** solves substantially the same task or owns a similar layer.
- **Substitute:** a different approach that can solve the same user problem.
- **Foundation:** lower-level tool/runtime Kian may build on, integrate with, or compete against.
- **Adjacent ecosystem:** specialized platform whose capabilities overlap with only part of Kian's scope.

### Evidence hierarchy
1. Official documentation, release notes, compatibility tables, specifications, maintainer statements.
2. Primary developer surveys with published sample sizes and question wording.
3. Reproducible issue reports, pull requests, technical discussions.
4. Community discussions as qualitative signals only.
5. Third-party commentary and benchmarks as leads, not proof.

Do not infer quality from GitHub stars, marketing claims, a single benchmark, or one viral complaint. Benchmarks must disclose hardware, versions, configuration, workload, warm/cold state, and measurement method.

### Freshness
This snapshot is dated **8 December 2026**. The State of JavaScript 2026 results are scheduled for 10 December 2026, so this report uses the published 2025 edition rather than treating future results as available: https://stateofjs.com/en-US. Stack Overflow Developer Survey 2026 and the 2025 State of Rust survey results published in March 2026 are available. Survey populations differ and must not be compared as one controlled sample.

## 3. Market map

| Domain | Representative projects | What they solve | Relationship |
|---|---|---|---|
| Web UI | React, Vue, Angular, Svelte, Solid, Qwik, Preact, Lit, Ember, Alpine, HTMX | Components, state, rendering, browser interaction | Direct/substitute |
| Full-stack web | Next.js, Nuxt, SvelteKit, React Router/Remix, TanStack Start, Astro, Qwik City, Fresh, Analog, Redwood | Routing, SSR, data loading, actions, adapters | Direct |
| Build/compile | Vite, webpack, Rspack, Rollup, esbuild, SWC, Babel, Oxc, Turbopack, Rolldown, Parcel | Transform, bundle, dev server, optimize, source maps | Foundation/direct |
| Runtimes | Node.js, Bun, Deno, browser engines, Wasmtime, Wasmer | Execute JS/TS, native code, Wasm | Foundation/substitute |
| Package systems | npm, pnpm, Yarn, Bun, Cargo | Resolve, lock, cache, publish, workspaces | Foundation/direct |
| Type systems/languages | TypeScript, Rust, JavaScript, WebAssembly component model | Static guarantees, compilation, interop | Foundational |
| TS backend | Express, Fastify, NestJS, Hono, Elysia, AdonisJS, tRPC, GraphQL | HTTP, middleware, validation, APIs | Direct |
| Rust backend | Axum, Actix Web, Rocket, Poem, Salvo, Warp, Tokio | HTTP, async services, middleware | Direct |
| Data | Prisma, Drizzle, TypeORM, MikroORM, Kysely, SQLx, Diesel, SeaORM | Query, schema, migration, mapping | Direct/integration |
| Desktop | Electron, Tauri, Wails, Neutralino, Flutter, Dioxus, Slint, Iced, egui, GPUI, GTK, Qt | Windowing, rendering, native bridge, packaging | Direct/adjacent |
| Mobile | SwiftUI/UIKit, Jetpack Compose, React Native, Expo, Flutter, Kotlin Multiplatform, Capacitor | Lifecycle, UI, device APIs, distribution | Direct/substitute |
| Graphics/games | wgpu, WebGPU, Three.js, Babylon.js, PixiJS, Bevy, Fyrox, Godot, Unity, Unreal | GPU, 2D/3D, scene, assets, physics, editor | Adjacent/integration |
| CLI/TUI | clap, ratatui, Commander, oclif, Ink, yargs | Terminal apps and project tools | Direct |
| Edge/serverless | Cloudflare Workers, Deno Deploy, Lambda, Vercel Functions, Fastly Compute, Spin | Constrained deployment/runtime APIs | Integration target |
| Embedded/IoT | embedded-hal, Embassy, esp-hal, probe-rs, Zephyr, Slint | Firmware, hardware interfaces, constrained UI | Long-term/Rust-biased |
| Quality/security | Vitest, Jest, Playwright, WebdriverIO, Criterion, cargo-fuzz, OWASP tooling, SAST/DAST | Test, profile, fuzz, audit | Required layer |

## 4. Web UI frameworks

### React
**Strengths:** ecosystem gravity, broad hiring pool, flexible composition, mature integrations and community knowledge.  
**Trade-offs:** flexibility transfers choices about state, routing, forms, data, and styling to teams. Effects, state ownership, server/client boundaries, and ecosystem conventions require careful understanding.  
**Kian lesson:** ship a coherent default stack with modular escape hatches; make state, lifecycle, side effects, and execution boundaries inspectable.

### Vue
**Strengths:** approachable templates, progressive adoption, integrated reactivity, single-file components, strong docs, Nuxt ecosystem.  
**Trade-offs:** smaller ecosystem/hiring pool than React; advanced applications still need architecture choices; compiler/editor integration is important.  
**Kian lesson:** optimize onboarding, readable component authoring, incremental adoption, and language-server quality.

### Angular
**Strengths:** integrated TypeScript platform: CLI, router, forms, DI, testing conventions, enterprise patterns.  
**Trade-offs:** broad framework surface, prescribed architecture, steeper learning curve for small apps.  
**Kian lesson:** learn from coherent conventions and first-party tooling, but keep the minimal path small and enterprise patterns optional.

### Svelte / SvelteKit
**Strengths:** compiler-led concise component model, integrated reactivity, routing, loading, actions, SSR, adapters.  
**Trade-offs:** smaller package ecosystem than React; specialized syntax requires excellent editor, source-map, and compiler-aware debugging support.  
**Kian lesson:** syntax ergonomics must be matched by diagnostics, IDE support, and stable component contracts.

### SolidJS
**Strengths:** fine-grained reactivity and targeted DOM updates; useful signal/reactivity model.  
**Trade-offs:** smaller ecosystem; ownership and reactive primitives require a distinct mental model.  
**Kian lesson:** study signals and explicit dependency tracking; benchmark full applications, not only microbenchmarks.

### Qwik
**Strengths:** resumability and lazy execution aim to reduce startup and hydration work.  
**Trade-offs:** serialization and execution constraints make the model more specialized.  
**Kian lesson:** startup optimization is useful only when execution remains inspectable and debuggable.

### Other UI approaches
- **Preact:** compact React-compatible option; study runtime size and compatibility strategy.
- **Lit:** standards-oriented Web Components; study interoperability and framework-neutral distribution.
- **Alpine.js:** lightweight enhancement for server-rendered pages.
- **HTMX:** server-driven interaction through HTML attributes and HTTP; shows that many pages do not need a large client runtime.
- **Ember:** integrated conventions and long-term application structure; study stability and migration policy.

**Design implication:** separate component authoring, reactivity, rendering, routing, and platform adapters. Do not make one UI paradigm mandatory for every target.

## 5. Full-stack and meta-frameworks

| Project | Strength | Trade-off / risk | Kian lesson |
|---|---|---|---|
| Next.js | React SSR, streaming, server components/actions, integrated conventions | Cache and server/client boundaries; host-sensitive deployment | Explicit execution model and inspectable cache |
| Nuxt | Vue, file routing, Nitro, hybrid rendering | Vue-specific conventions and module/version compatibility | Convenient defaults, transparent generated structure |
| SvelteKit | Svelte integration, SSR, adapters, form actions | Smaller ecosystem, compiler-specific tooling | Portable adapters and explicit server actions |
| React Router / Remix lineage | Nested routing and web-standard request/response | Framework lineage and modes have evolved | Web primitives and clear migration path |
| TanStack Start | Typed full-stack React and data/router integration | Younger ecosystem; maturity varies by release | Type-safe APIs without hiding runtime semantics |
| Astro | Content-first, islands, selective hydration | Not ideal as universal architecture for highly interactive apps | Allow zero/low-client-JS apps |
| Qwik City | Routing integrated with resumability | Specialized model and smaller ecosystem | Optimize loading with transparent constraints |
| Fresh | Deno-oriented islands and server rendering | Runtime-specific assumptions | First-class runtime adapters |
| Analog | Angular-oriented full-stack development | Smaller adoption than leaders | Integrate without discarding framework conventions |
| RedwoodJS | Opinionated full-stack conventions | Strong assumptions and smaller ecosystem | Offer batteries-included presets without locking core |

**Market lesson:** integration reduces setup but can couple routing, rendering, data fetching, deployment, and hosting. Kian should offer a batteries-included profile while keeping layers independently usable.

## 6. Build tools, compilers, runtimes, package managers

### Bundlers and dev servers
- **Vite:** fast feedback and plugin ecosystem; build foundation, not complete application platform.
- **webpack:** mature and configurable with large legacy ecosystem; configuration/loaders can be complex.
- **Rspack:** Rust-based bundler emphasizing webpack compatibility and performance; compatibility is central.
- **Rollup:** strong library bundling and output control.
- **esbuild:** fast Go-based transform/bundle foundation; not a universal replacement for every plugin workflow.
- **Turbopack:** Rust bundler integrated with Next.js; assess within actual supported integration.
- **Rolldown:** Rust bundler aligned with Rollup/Vite ecosystems; pin version and compatibility.
- **Parcel / Rsbuild:** alternative integrated build experiences; study defaults and framework integration.

### Transforms and compilers
- **TypeScript compiler:** canonical TypeScript type checker and compiler services; type checking is not the same as transpilation.
- **SWC / Babel:** transformation ecosystems with plugin and compatibility trade-offs.
- **Oxc:** Rust-based JS/TS tooling suite for parsing, linting, formatting, and transformation.
- **rustc:** Rust compiler and language semantics.
- **LLVM / Cranelift:** code-generation backends, not application frameworks.
- **Wasm tools:** wasm-bindgen, wasm-tools, Wasmtime, and component-model tooling address different compilation, binding, and execution layers.

**Kian lesson:** define a stable CLI/build graph. Select implementations based on compatibility, diagnostics, source maps, plugin contracts, and reproducibility—not language hype. A Rust implementation is not automatically better or faster for every workload.

### Runtimes
- **Node.js:** broadest default compatibility target for JS ecosystem and production operations.
- **Bun:** integrated runtime, package manager, test runner, bundler; convenience and speed must be weighed against exact workload compatibility.
- **Deno:** web APIs, permissions, integrated tooling, security-conscious defaults; Node/npm compatibility matters.
- **Browser engines:** constrained by browser security, versions, and user agents.
- **Wasmtime / Wasmer / Spin:** Wasm execution and component-oriented deployment; host APIs and component maturity differ.

**Kian lesson:** do not require a proprietary runtime for Kian TypeScript. Define supported Node versions first, then optional Bun/Deno adapters. For Rust, use Cargo/rustc by default unless Kian proves a measurable reason to wrap or replace them.

### Package management
npm, pnpm, Yarn, Bun, and Cargo differ in lockfiles, workspaces, caching, registries, lifecycle scripts, and supply-chain behavior. Kian must define deterministic lockfile semantics, monorepos, dependency provenance, integrity, optional dependencies, lifecycle script policy, registry mirrors, offline cache, vulnerability/license metadata, and reproducible builds.

Do not create a new package manager merely for branding. Prove a concrete unmet requirement first.

## 7. Backend, networking, APIs

### TypeScript / JavaScript
- **Express:** familiar, minimal, huge middleware ecosystem; architecture is assembled by the team.
- **Fastify:** schema-aware validation/serialization and plugins; more concepts.
- **NestJS:** modules, DI, guards, pipes, decorators, tests, enterprise conventions; more abstraction and boilerplate.
- **Hono:** small, web-standard Request/Response APIs and multi-runtime orientation; intentionally leaves application choices open.
- **Elysia:** type inference and ergonomic APIs, strongly associated with Bun; test runtime assumptions.
- **AdonisJS:** batteries-included and convention-driven; opinionated.
- **tRPC:** end-to-end TS types; strongest TS-to-TS, not a language-neutral contract.
- **GraphQL (Apollo, Yoga, Mercurius):** flexible schema APIs; query complexity, caching, auth, and observability need governance.
- **gRPC / Connect:** typed service contracts and streaming; transport/browser constraints matter.

### Rust
- **Axum:** composable routing, extractors, Tower, Tokio; server foundation, not complete platform.
- **Actix Web:** mature async framework and middleware; benchmarks depend on workload/configuration.
- **Rocket:** ergonomic routing; evaluate version-specific async and ecosystem constraints.
- **Poem / Salvo / Warp:** alternative server/middleware models; compare maintenance, integrations, ergonomics.
- **Tokio:** async runtime foundation; influences library compatibility and scheduling.
- **async-std / smol:** alternative async approaches; ecosystem compatibility matters.

**Kian lesson:** keep HTTP semantics, cancellation, timeouts, streaming, WebSockets, background jobs, and error mapping explicit. Offer ergonomic handlers without hiding protocol behavior.

## 8. Database, ORM, data access

| Technology | Ecosystem | Strength | Trade-off |
|---|---|---|---|
| Prisma | TypeScript | Schema-first ORM and generated client | Generated abstractions, migrations, adapter/runtime details |
| Drizzle | TypeScript | SQL-like typed query builder and schema | Requires SQL knowledge; dialect differences |
| TypeORM | TypeScript | Entity/decorator ORM and familiarity | Metadata/decorator complexity |
| MikroORM | TypeScript | Data mapper/unit-of-work | More concepts and configuration |
| Kysely | TypeScript | Typed SQL query builder | Not batteries-included ORM |
| Sequelize | JS/TS | Mature ecosystem | Older design trade-offs and type ergonomics |
| SQLx | Rust | SQL-first async; optional compile-time checked queries | Query metadata/setup and dynamic query trade-offs |
| Diesel | Rust | Strong typed query builder/ORM | Type-heavy learning curve and compile-time cost |
| SeaORM | Rust | Async ORM and entity workflow | Abstraction and generated-entity workflow |
| tokio-postgres | Rust | Direct PostgreSQL client | More application responsibilities |
| Database-specific SDKs | Multi-language | Native database capabilities | Vendor-specific semantics and portability limits |

**Kian lesson:** offer raw SQL, typed query builder, and optional ORM. Keep transactions, isolation, migrations, pools, retries, and schema evolution visible. Do not claim portability without dialect-specific tests.

## 9. Desktop, mobile, native platforms

### Desktop
- **Electron:** bundled Chromium/Node, consistent rendering and mature ecosystem; larger footprint and security responsibilities.
- **Tauri:** system WebView and native Rust core with capability permissions; smaller distribution possible, but WebViews differ by OS.
- **Wails:** web UI with Go backend; useful for Go teams, not native to Rust/TS editions.
- **Neutralinojs:** lightweight web shell; smaller native capability ecosystem.
- **Flutter desktop:** consistent rendering and shared code; desktop maturity and plugins vary.
- **Dioxus Desktop:** Rust component model and multiple rendering directions; test each renderer/target separately.
- **Slint:** declarative UI, native rendering, desktop/mobile/embedded; review DSL/tooling and licensing distinctions.
- **Iced:** Elm-inspired message/update model; inspect widget coverage and accessibility.
- **egui:** immediate-mode UI for tools/inspectors; different from retained consumer UI.
- **GPUI:** GPU-oriented Rust UI; general-purpose stability and ecosystem breadth need scrutiny.
- **GTK / Qt:** mature native widgets; distribution, platform conventions, and language bindings have costs.

### Mobile
- **SwiftUI / UIKit:** first-class iOS APIs and native experience, Apple-specific.
- **Jetpack Compose / Android Views:** first-class Android APIs, Android-specific.
- **React Native / Expo:** TypeScript reuse and native mobile UI; native module/build integration remains.
- **Flutter:** consistent widget/rendering system and mature mobile workflow; Dart and platform channels are trade-offs.
- **Kotlin Multiplatform:** shared business logic with native UI option; not automatically one universal UI toolkit.
- **Capacitor / Ionic:** web skill reuse in WebView with plugins; performance/UX constraints remain.
- **NativeScript:** JS/TS-to-native approach; assess ecosystem and maintenance.

Mobile is more than rendering: lifecycle, permissions, background work, push, secure storage, biometrics, deep links, accessibility, keyboard/IME, signing, app-store packaging, and OS compatibility.

### Platform reality
A single codebase does not guarantee identical behavior. Publish per-target:
- OS and minimum version;
- renderer/graphics backend;
- widget and input support;
- accessibility semantics and assistive-technology tests;
- native API coverage;
- lifecycle/background execution;
- packaging, signing, update path;
- limitations/fallback behavior;
- maturity: stable, beta, experimental, unsupported.

## 10. Graphics, games, real-time systems

- **wgpu / WebGPU:** portable GPU abstraction; feature availability varies by adapter.
- **Vulkan / DirectX / Metal / OpenGL:** native graphics APIs with distinct platform coverage and complexity.
- **Three.js / Babylon.js:** browser 3D ecosystems, not general app frameworks.
- **PixiJS:** 2D rendering and interactive graphics.
- **Bevy:** Rust ECS game engine and real-time foundation, not business UI framework.
- **Fyrox / macroquad / ggez:** Rust game/graphics alternatives with different editor/scene depth.
- **Godot:** mature open-source engine with editor, scenes, physics, animation, export.
- **Unity / Unreal:** large commercial game-production ecosystems.
- **Makepad / Slint / GPUI / egui:** overlap between custom-rendered UI and graphics tooling.

**Kian lesson:** integrate specialist engines first. Begin any first-party graphics layer with rendering abstraction, assets, input, resource lifecycle, profiling, and fallback—not a promise to recreate a full game engine.

## 11. CLI, edge, embedded, deployment

### CLI/TUI
Rust: clap, argh, ratatui, dialoguer, inquire, crossterm.  
TypeScript: Commander, yargs, oclif, Ink, prompts, zx.

Kian can add value through consistent scaffolding, configuration, diagnostics, plugins, and task orchestration. A new terminal renderer is not automatically needed.

### Edge/serverless
Cloudflare Workers, Deno Deploy, Vercel Functions, AWS Lambda, Fastly Compute, and Spin/Wasm differ in APIs, CPU/time limits, filesystem/network constraints, startup, and lifecycle.

A portable server API needs capability discovery, explicit unsupported-operation errors, adapter tests, streaming/cancellation semantics, build-time limits where possible, deployment manifests, and local emulation.

### Embedded/IoT
Rust has meaningful foundations such as embedded-hal, Embassy, esp-hal, probe-rs, and embedded graphics/UI projects. TypeScript generally targets managed runtimes, gateways, and device-management tools rather than universal bare-metal firmware.

**Parity rule:** editions should match where both runtimes can reasonably support a capability. Do not fake parity by silently degrading or pretending TypeScript has universal bare-metal support.

## 12. Cross-market trade-offs

1. **Integration vs modularity:** batteries-included stacks save setup but may increase lock-in.
2. **Abstraction vs escape hatches:** consistency must not block protocols or native APIs.
3. **Runtime consistency vs footprint:** bundled runtimes are predictable but larger; system runtimes are smaller but vary.
4. **Compile-time safety vs iteration speed:** static checks catch errors but can add compile latency and diagnostic complexity.
5. **Fine-grained reactivity vs mental-model complexity:** precise updates need explicit ownership/debugging.
6. **Cross-platform code vs native fidelity:** shared code cannot erase OS differences.
7. **Fast releases vs stability:** new capability can increase migration costs.
8. **Plugins vs supply-chain risk:** extensibility expands attack surface.
9. **AI speed vs verification burden:** generated code raises the value of tests, docs, review.
10. **Permissive open source vs sustainability:** license freedom does not fund maintainers or guarantee governance.

## 13. Developer survey evidence

These figures describe survey respondents, not universal market shares.

### Stack Overflow Developer Survey 2026
Technology data reports Node.js used by 46.4% of respondents and React by 41.5%; Next.js 20.6%, Vue 17.2%, Angular 16.0%, Express 15.6%, and Svelte 7.8%. Its admired/desired measure reports Rust admired by 67.4% of users and TypeScript by 53.0%; admiration is not adoption.

The 2026 AI data reports 83% use at least one AI tool at work; 65.9% use coding assistants/agents; 26.2% use AI agents/workflows. Before using generated code, 76.5% run it locally, 63.9% compare it with codebase context, 53.0% inspect tests/security, and only 9.6% use it as-is.

**Implication:** AI-ready structure and verification are product requirements; unreviewed autonomous generation is not a defensible quality strategy.

Sources: [technology data](https://survey.stackoverflow.co/2026/technology/data), [AI data](https://survey.stackoverflow.co/2026/ai/data).

### State of JavaScript 2025
Published results identify cognitive overload, ecosystem issues, breaking changes, education, performance, state management, tooling, and fragmentation as recurring front-end pain points. Build-tool respondents frequently mention configuration, excessive complexity, and performance. This is opt-in survey feedback, not a census.

Sources: [front-end frameworks](https://2025.stateofjs.com/en-US/libraries/front-end-frameworks/), [build tools](https://2025.stateofjs.com/en-US/libraries/build-tools/), [usage and pain points](https://2025.stateofjs.com/en-US/usage/).

### State of Rust 2025 (published March 2026)
The Rust survey reports 7,156 completed responses. Slow compilation/resource use remains a prominent productivity issue; debugging is also raised, and official documentation remains a preferred learning reference. The survey team warns against overgeneralizing from the sample.

Source: [2025 State of Rust survey results](https://blog.rust-lang.org/2026/03/02/2025-State-Of-Rust-Survey-results/).

## 14. Kian differentiation hypotheses

| Hypothesis | Required behavior | Proof before marketing |
|---|---|---|
| Independent editions | Separate toolchains, dependency graphs, builds, tests, deploys | Clean-room CI with opposite toolchain absent |
| Behavioral parity | Shared language-neutral contracts | Cross-edition conformance tests and parity report |
| Coherent workflow | Consistent CLI, config, diagnostics, docs | Task-based user tests and time-to-first-app |
| Modularity | Packages independently usable | Minimal-install and dependency graph tests |
| Platform breadth | Explicit capability per target | Per-OS integration/accessibility matrix |
| Reliable DX | Fast iteration and actionable diagnostics | Measured edit/build/test latency and error-recovery studies |
| AI readiness | Machine-readable specs and deterministic checks | Agent pass rate and review correction rate |
| Stability | Semver, deprecation, migration tools, support windows | Published compatibility policy and release audit |
| Open governance | Transparent decisions, security process, contributor path | Maintainer roles, RFC process, response-time reporting |

## 15. Strategic risks

- Scope explosion across compiler, renderer, ORM, mobile bridge, game engine, and package manager.
- Parity tax: two independent implementations increase maintenance; shared specs/tests reduce but do not eliminate drift.
- Premature platform promises for iOS, Android, TV, wearables, BSD, or embedded.
- Ecosystem cold start: packages, examples, tutorials, integrations, and community are network effects.
- Maintenance concentration: broad frameworks need release engineering, security response, and governance.
- Premature reinvention of mature database drivers, compilers, graphics APIs, or native toolkits.
- Abstraction leakage around HTTP, SQL, async, memory, or native APIs.
- Inadequate accessibility for keyboard, screen reader, IME, focus, contrast, and semantics.
- AI-generated architecture drift without canonical specs and automated review.

## 16. Architecture and sequencing implications

1. Write language-neutral specs for component behavior, routing, errors, config, serialization, capabilities, lifecycle.
2. Define independent edition boundaries and verify them in CI before broad implementation.
3. Build a minimal vertical slice: CLI → template → UI component → state → route → server endpoint → validation → test → production build.
4. Implement the same slice independently in both editions.
5. Add conformance tests before adding targets.
6. Start with web/server, then desktop shell; treat mobile as a separate lifecycle/native program.
7. Integrate mature database, graphics, and deployment foundations before replacing them.
8. Add accessibility and security gates from first UI/server releases.
9. Publish performance/compatibility results only after reproducible benchmarks.
10. Expand into edge, game/graphics, and embedded only when maintainers and test infrastructure can support them.

## 17. Next audit: what is still missing

This is broad, not exhaustive. A rigorous next pass should record for each shortlisted product: exact version/date; license/trademark policy; supported OS/architecture/renderer/minimum version; release and maintainer activity; issue/PR sample with sampling rules; documentation/tutorial freshness; package/plugin health; security advisories/supply-chain posture; reproducible benchmarks; migration guarantees; production case studies.

No numeric competitor ranking is published because normalized evidence has not yet been collected.

## 18. Primary sources

- [Stack Overflow Developer Survey 2026](https://survey.stackoverflow.co/2026/)
- [Stack Overflow 2026 technology data](https://survey.stackoverflow.co/2026/technology/data)
- [Stack Overflow 2026 AI data](https://survey.stackoverflow.co/2026/ai/data)
- [State of JavaScript 2025](https://2025.stateofjs.com/en-US/)
- [State of JavaScript survey schedule](https://stateofjs.com/en-US)
- [State of Rust 2025 survey results](https://blog.rust-lang.org/2026/03/02/2025-State-Of-Rust-Survey-results/)
- [MDN Web Docs](https://developer.mozilla.org/)
- [Web Platform Tests](https://web-platform-tests.org/)
- [WHATWG HTML Living Standard](https://html.spec.whatwg.org/)
- [W3C WAI-ARIA Authoring Practices](https://www.w3.org/WAI/ARIA/apg/)
- [WebAssembly specifications](https://webassembly.org/)
- [OWASP Cheat Sheet Series](https://cheatsheetseries.owasp.org/)

### Selected issue-tracker evidence (8 December 2026)
Issue trackers illustrate real maintenance burdens, not general unreliability:
- [Tauri issues](https://github.com/tauri-apps/tauri/issues) include OS-specific accessibility, activity lifecycle, WebView, IPC, windowing, and packaging reports.
- [Tauri WebView API](https://github.com/tauri-apps/tauri/blob/dev/packages/api/src/webview.ts) documents platform-specific behavior.
- [Tauri WebView version documentation](https://github.com/tauri-apps/tauri-docs/blob/v2/src/content/docs/reference/webview-versions.md) explains that platforms use different system WebView implementations and release lifecycles.
- [Next.js cache report](https://github.com/vercel/next.js/issues/96803) and [hydration report](https://github.com/vercel/next.js/issues/98595) illustrate why individual reports require reproduction and maintainer triage; issue titles alone do not prove a confirmed defect.

**Kian lesson:** test lifecycle transitions, WebView versions, accessibility trees, IME, IPC, and packaging separately. Expose capability differences and classify reports by reproduction quality and upstream status.

## 19. Limitations
This report does not claim to have read every issue, PR, forum thread, package, benchmark, or user review. Public comments are self-selected and version/workload-specific. Vendor documentation is authoritative for intended features, not independent proof of performance. The next iteration should add version-pinned feature audits, transparent issue sampling, repeatable benchmarks, and interviews with production developers.
