# Competitor Dossiers

**Research snapshot:** 8 December 2026  
**Purpose:** Comparable product profiles to inform Kian's architecture, product scope, DX, platform strategy, and sequencing.  
**Interpretation:** This is a strategic dossier, not a live certification of every release or feature. Check exact version, platform, license, and maturity before making implementation decisions.

## How to read each profile

- **Model:** what the project is and where it sits in the stack.
- **Strengths:** durable advantages, not marketing claims.
- **Trade-offs:** costs, limitations, or areas that require verification.
- **Kian lesson:** what to reuse as a design principle, integrate, or avoid.
- A limitation is not necessarily a defect; it may be a deliberate scope choice.

## 1. Web UI frameworks

### React
**Model:** JavaScript UI library built around components, declarative rendering, hooks, and a broad renderer/ecosystem model.  
**Strengths:** unmatched ecosystem breadth, large hiring pool, composability, mature devtools, huge collection of integrations and examples, incremental adoption.  
**Trade-offs:** React does not prescribe a complete application architecture. Teams select routing, data fetching, forms, state, styling, and build conventions. Effects, state ownership, server/client boundaries, and ecosystem churn add cognitive load.  
**Kian lesson:** a framework should make the default choices coherent without blocking modular replacement. State ownership, lifecycle, side effects, async transitions, and rendering boundaries need explicit diagnostics.  
**Do not copy:** the assumption that an ecosystem can outsource every major capability to third-party packages and still feel integrated.  
Official: https://react.dev/

### Vue
**Model:** progressive UI framework with templates, reactivity, single-file components, and a compiler/tooling ecosystem.  
**Strengths:** approachable authoring, readable templates, gradual adoption, clear official learning path, and integration with Nuxt.  
**Trade-offs:** smaller ecosystem and hiring pool than React; advanced applications still require architecture choices; compiler and editor tooling are essential.  
**Kian lesson:** prioritize low-friction onboarding, readable component files, and excellent language-server feedback.  
**Do not copy:** implicit conventions without making generated behavior discoverable.  
Official: https://vuejs.org/guide/

### Angular
**Model:** integrated TypeScript application framework with CLI, dependency injection, router, forms, compiler, and testing conventions.  
**Strengths:** consistent enterprise patterns, first-party tooling, dependency injection, integrated forms/routing, and clear conventions for large teams.  
**Trade-offs:** broad API surface, learning curve, architectural weight for small projects, and framework-specific migration work.  
**Kian lesson:** build a first-party integrated workflow and strong conventions, but keep the minimal project small; make advanced DI and enterprise structure optional.  
Official: https://angular.dev/overview

### Svelte
**Model:** compiler-led UI framework with component files and compile-time reactivity transformations.  
**Strengths:** concise authoring, low ceremony, integrated reactive model, and strong developer experience.  
**Trade-offs:** smaller ecosystem than React; specialized syntax increases the importance of editor, compiler, source-map, and debugging quality.  
**Kian lesson:** a compiler-based UI language is only viable with production-grade language-server support, diagnostics, formatting, refactoring, and source maps.  
Official: https://svelte.dev/docs

### SolidJS
**Model:** fine-grained reactive UI library using signals and JSX.  
**Strengths:** granular updates, explicit reactive primitives, JSX familiarity, and strong conceptual value for state engine design.  
**Trade-offs:** smaller ecosystem; ownership, tracking, and reactive scope require a different mental model; benchmarks can be misleading if not application-level.  
**Kian lesson:** consider signals and dependency tracking, but make ownership and disposal rules explicit. Measure real application performance and memory.  
Official: https://docs.solidjs.com/

### Qwik
**Model:** resumable UI framework and meta-framework designed to defer execution and reduce hydration/startup work.  
**Strengths:** focuses on real startup cost and code loading; forces careful thought about serializable state and execution boundaries.  
**Trade-offs:** specialized execution/serialization model; smaller ecosystem and more concepts than conventional component models.  
**Kian lesson:** optimize startup only with a model that developers can inspect, debug, and understand.  
Official: https://qwik.dev/docs/

### Preact
**Model:** compact React-compatible UI library.  
**Strengths:** small runtime, familiar API, compatibility strategy, useful for constrained web experiences.  
**Trade-offs:** compatibility is not identical to every React edge case; ecosystem packages may assume React internals.  
**Kian lesson:** compatibility layers need explicit supported subsets and automated compatibility tests.  
Official: https://preactjs.com/guide/v10/getting-started

### Lit
**Model:** Web Components library based on browser standards.  
**Strengths:** standards-oriented components, framework interoperability, custom elements, and encapsulation.  
**Trade-offs:** lower-level than an application framework; routing, data, and application architecture remain separate concerns.  
**Kian lesson:** standards-based component output can reduce lock-in and improve embedding into existing projects.  
Official: https://lit.dev/docs/

### HTMX / Alpine.js
**Model:** progressive enhancement and server-driven interaction approaches.  
**Strengths:** small client-side surface, HTML-centric workflows, useful for content and CRUD pages, lower JavaScript requirements.  
**Trade-offs:** not a universal substitute for complex client-side applications, rich offline behavior, or highly interactive graphics.  
**Kian lesson:** provide server-rendered and low-JavaScript modes; don't force every page into a SPA runtime.  
Official: https://htmx.org/docs/ and https://alpinejs.dev/start-here

## 2. Full-stack and meta-frameworks

### Next.js
**Model:** React-based full-stack framework with SSR, static generation, streaming, server components/actions, routing, and deployment integrations.  
**Strengths:** React ecosystem, broad hosting support, first-party optimizations, integrated conventions, and large production adoption.  
**Trade-offs:** server/client boundaries, cache semantics, rendering modes, and deployment-specific behavior can be difficult to reason about. The framework's breadth increases learning and migration costs. Issue reports must be reproduced before treating them as confirmed defects.  
**Kian lesson:** make execution location and cache lifetime explicit. Cache inspection, invalidation, and server/client diagnostics should be first-class. Keep the framework core host-neutral.  
Official: https://nextjs.org/docs

### Nuxt
**Model:** Vue full-stack framework with file routing, server rendering, modules, and Nitro deployment layer.  
**Strengths:** cohesive Vue workflow, convention-driven setup, hybrid rendering, module ecosystem, and deployment portability goals.  
**Trade-offs:** Vue-specific; auto-imports and generated conventions can obscure symbol origin; module compatibility can lag major releases.  
**Kian lesson:** generated structure should be easy to inspect and navigate. Modules need compatibility metadata and automated version checks.  
Official: https://nuxt.com/docs

### SvelteKit
**Model:** integrated Svelte application framework with routing, load functions, form actions, SSR, and adapters.  
**Strengths:** close framework/compiler integration, web-standard request handling, and coherent component/server model.  
**Trade-offs:** smaller ecosystem and hiring pool than React; adapter and platform behavior need verification.  
**Kian lesson:** keep adapters explicit, test each deployment target, and document server-side execution boundaries.  
Official: https://svelte.dev/docs/kit

### React Router / Remix lineage
**Model:** routing and application framework built around nested routes and web-standard request/response semantics.  
**Strengths:** nested layouts, loaders/actions, progressive enhancement, and web platform primitives.  
**Trade-offs:** product lineage and modes have evolved; users need clear migration documentation and current terminology.  
**Kian lesson:** route modules should have predictable data-loading, mutation, error, and pending-state semantics.  
Official: https://reactrouter.com/

### TanStack Start
**Model:** full-stack React framework built around TanStack Router and typed data workflows.  
**Strengths:** type-oriented routing and data APIs, close integration with TanStack Query, and appeal to TypeScript-heavy teams.  
**Trade-offs:** younger ecosystem; release maturity, adapters, and migration guarantees must be checked at the version being evaluated.  
**Kian lesson:** end-to-end types are valuable, but inference must not obscure runtime behavior or language-neutral contracts.  
Official: https://tanstack.com/start/latest

### Astro
**Model:** content-first web framework using islands and selective client hydration.  
**Strengths:** low client JavaScript by default, content workflows, framework interoperability, and good fit for documentation/marketing sites.  
**Trade-offs:** complex app-wide interactions and shared state across islands may require additional architecture.  
**Kian lesson:** ship a static/server-first mode where no client runtime is needed.  
Official: https://docs.astro.build/

### Fresh
**Model:** Deno-oriented web framework using islands and server rendering.  
**Strengths:** minimal client-side JavaScript, runtime integration, and server-first architecture.  
**Trade-offs:** Deno-specific assumptions can complicate use in Node-centered environments.  
**Kian lesson:** runtime adapters should be isolated from framework contracts.  
Official: https://fresh.deno.dev/

## 3. Build tools, compilers, runtimes

### Vite
**Model:** dev server and build tool with plugin ecosystem.  
**Strengths:** fast feedback, simple configuration, broad framework integration, and mature plugin model.  
**Trade-offs:** not a complete application framework; dev and production pipelines can differ; plugins add compatibility complexity.  
**Kian lesson:** prioritize fast edit-refresh cycles, stable plugin contracts, source maps, and development/production parity.  
Official: https://vite.dev/guide/

### webpack
**Model:** highly configurable JavaScript module bundler.  
**Strengths:** mature ecosystem, loaders/plugins, extensive production use, and support for complex legacy pipelines.  
**Trade-offs:** configuration complexity, plugin/loader interactions, and cognitive overhead in large setups.  
**Kian lesson:** support extensibility but provide good defaults and explain the build graph.  
Official: https://webpack.js.org/concepts/

### Rspack
**Model:** Rust-based bundler designed for webpack compatibility and performance.  
**Strengths:** migration path for webpack users, familiar loader/plugin model, Rust implementation.  
**Trade-offs:** compatibility gaps must be checked plugin-by-plugin; implementation language alone does not prove a faster application build.  
**Kian lesson:** compatibility matrices and migration tests are more persuasive than benchmark slogans.  
Official: https://rspack.dev/

### Rollup / Rolldown / esbuild
**Model:** bundling and transformation foundations with different plugin and compatibility philosophies.  
**Strengths:** Rollup's output control and ecosystem; Rolldown's Rust-based Rollup/Vite alignment; esbuild's speed and simple transform/bundle foundation.  
**Trade-offs:** none is a complete replacement for every application build requirement; plugin semantics, source maps, CSS, assets, and edge cases differ.  
**Kian lesson:** define the public build contract independently from the chosen implementation.  
Official: https://rollupjs.org/ and https://rolldown.rs/ and https://esbuild.github.io/

### TypeScript compiler
**Model:** language service, type checker, and compiler for TypeScript.  
**Strengths:** canonical type semantics, editor integration, broad ecosystem support, declaration generation.  
**Trade-offs:** type checking can be costly in large projects; the compiler's emit path is not a bundler; type erasure means types do not automatically validate runtime data.  
**Kian lesson:** never confuse static types with runtime validation. Provide clear separation between type-check, transform, bundle, and schema validation.  
Official: https://www.typescriptlang.org/docs/

### SWC / Babel / Oxc
**Model:** source parsers and transformers, with different plugin and tooling coverage.  
**Strengths:** SWC and Oxc emphasize Rust implementation and speed; Babel has a deep plugin/transformation ecosystem; all support important parts of modern JS tooling.  
**Trade-offs:** transform compatibility, parser edge cases, plugin API differences, source maps, and type-checking responsibilities.  
**Kian lesson:** measure compatibility and developer diagnostics, not only raw transform speed.  
Official: https://swc.rs/docs and https://babeljs.io/docs/ and https://oxc.rs/

### Node.js
**Model:** JavaScript runtime and server platform.  
**Strengths:** ecosystem compatibility, production maturity, native addon ecosystem, deployment options, and community knowledge.  
**Trade-offs:** package manager, bundler, test runner, and type-checking workflows are often assembled from separate tools; supply-chain and native module issues need care.  
**Kian lesson:** Kian TypeScript should have a strong Node compatibility target. Do not force migration to a proprietary runtime.  
Official: https://nodejs.org/docs/latest/api/

### Bun
**Model:** integrated JavaScript runtime, package manager, test runner, and bundler.  
**Strengths:** unified workflow, TypeScript ergonomics, performance focus, fewer tools to install.  
**Trade-offs:** compatibility must be verified for native modules, edge APIs, and production workloads; speed depends on workload and version.  
**Kian lesson:** unified tooling is valuable, but compatibility reports and escape hatches are mandatory.  
Official: https://bun.sh/docs/

### Deno
**Model:** JavaScript/TypeScript runtime with web APIs, permissions, and integrated tools.  
**Strengths:** secure-by-default permission model, web-standard APIs, integrated formatter/linter/test tooling.  
**Trade-offs:** Node compatibility and npm ecosystem assumptions remain important; permission errors and runtime-specific behavior must be understandable.  
**Kian lesson:** secure defaults should be ergonomic, with clear permission prompts and actionable errors.  
Official: https://docs.deno.com/

### Cargo / rustc
**Model:** Rust compiler and integrated package/build/test/documentation workflow.  
**Strengths:** reproducible lockfiles, workspaces, feature flags, testing, docs, and stable toolchain conventions.  
**Trade-offs:** compile time, feature unification complexity, target-specific toolchains, and native dependency setup.  
**Kian lesson:** Cargo is a high bar. Kian Rust should integrate with it first, and replace only a proven pain point.  
Official: https://doc.rust-lang.org/cargo/

## 4. Backend and data

### Express
**Model:** minimal Node HTTP framework.  
**Strengths:** familiarity, huge middleware ecosystem, flexible architecture.  
**Trade-offs:** validation, serialization, auth, typing, and project structure are assembled separately.  
**Kian lesson:** offer a minimal mode and a first-party structured mode without forcing one style.  
Official: https://expressjs.com/

### Fastify
**Model:** Node server framework with schema-driven validation/serialization and plugin encapsulation.  
**Strengths:** schemas, plugin lifecycle, request/response performance focus, structured extension model.  
**Trade-offs:** more concepts than Express; users still choose auth, data, and app architecture.  
**Kian lesson:** schemas should power validation, serialization, docs, and client generation from one source.  
Official: https://fastify.dev/docs/latest/

### NestJS
**Model:** TypeScript application framework with modules, DI, decorators, guards, pipes, interceptors, and testing conventions.  
**Strengths:** integrated architecture, large-team conventions, testing patterns, transport integrations.  
**Trade-offs:** abstraction/boilerplate overhead; decorators and metadata add concepts; can be excessive for small services.  
**Kian lesson:** offer batteries-included architecture as an optional profile, not a mandatory tax.  
Official: https://docs.nestjs.com/

### Hono
**Model:** lightweight web-standard-oriented server framework.  
**Strengths:** Request/Response APIs, multi-runtime support, small surface, middleware.  
**Trade-offs:** intentionally minimal; data, auth, validation, and app structure remain choices; runtimes expose different capabilities.  
**Kian lesson:** define a small portable core with explicit capability checks and optional batteries.  
Official: https://hono.dev/docs/

### Axum
**Model:** Rust HTTP framework built around Tokio and Tower.  
**Strengths:** composable routers, typed extractors, middleware integration, strong Rust ecosystem fit.  
**Trade-offs:** server framework rather than full platform; database, auth, validation, templates, and operations require additional choices.  
**Kian lesson:** keep handlers composable and async/error conversion explicit.  
Official: https://docs.rs/axum/latest/axum/

### Actix Web
**Model:** mature async Rust web framework.  
**Strengths:** performance-oriented design, middleware, mature ecosystem, production use.  
**Trade-offs:** ecosystem-specific abstractions; full application stack still requires integration; benchmarks vary by workload/configuration.  
**Kian lesson:** benchmark realistic request paths and preserve low-level HTTP access.  
Official: https://actix.rs/docs/

### SQLx
**Model:** async SQL toolkit for Rust with optional compile-time query checking.  
**Strengths:** SQL-first approach, direct control over queries, async access, compile-time checks when configured.  
**Trade-offs:** offline metadata and build setup; dynamic queries and schema workflows require care; not a full ORM.  
**Kian lesson:** support raw SQL and typed query APIs; do not force one ORM abstraction.  
Official: https://docs.rs/sqlx/latest/sqlx/

### Diesel
**Model:** Rust ORM and typed query builder.  
**Strengths:** compile-time query typing, schema-aware workflows, mature ecosystem.  
**Trade-offs:** type-heavy diagnostics and learning curve; compile time and IDE responsiveness can suffer in large query-heavy projects.  
**Kian lesson:** type safety must come with readable diagnostics and compile-time budgets.  
Official: https://diesel.rs/guides/

### Prisma
**Model:** schema-first TypeScript ORM with generated client and migrations.  
**Strengths:** approachable schema model, generated types, tooling, migration workflow.  
**Trade-offs:** generated abstraction can constrain advanced SQL; adapter/driver/runtime support and migration behavior need validation.  
**Kian lesson:** generated clients need escape hatches, schema diff safety, and transparent SQL.  
Official: https://www.prisma.io/docs

### Drizzle / Kysely
**Model:** typed SQL query builders for TypeScript.  
**Strengths:** SQL-oriented APIs, strong typing, explicit query structure, less hidden ORM behavior.  
**Trade-offs:** require SQL knowledge; schema/migration and dialect features differ.  
**Kian lesson:** keep SQL visible and expose type-safe query composition without pretending SQL knowledge is unnecessary.  
Official: https://orm.drizzle.team/docs and https://kysely.dev/

## 5. Desktop and native UI

### Electron
**Model:** desktop shell bundling Chromium and Node.js.  
**Strengths:** consistent browser engine, mature native integration, broad ecosystem, web-team accessibility.  
**Trade-offs:** larger install and memory footprint; process isolation and preload security are critical.  
**Kian lesson:** runtime consistency may justify footprint. Measure startup, active memory, and security boundaries—not installer size alone.  
Official: https://www.electronjs.org/docs/latest/

### Tauri
**Model:** native Rust shell using system WebViews and a capability/permission model.  
**Strengths:** potentially smaller distribution, Rust core, explicit permissions, desktop and mobile targets.  
**Trade-offs:** system WebViews differ across OS; lifecycle, native APIs, accessibility, packaging, and plugin support vary. Issue trackers show ongoing platform-specific maintenance.  
**Kian lesson:** system WebView is a trade-off, not a universal win. Test each OS and keep IPC/native bridges observable.  
Official: https://tauri.app/learn/

### Dioxus
**Model:** Rust component framework targeting web, desktop, and mobile through different renderers/bridges.  
**Strengths:** Rust-first components, shared concepts, full-stack integrations, CLI, multi-target ambition.  
**Trade-offs:** renderer and target maturity differ; API stability, native rendering, and ecosystem coverage must be checked separately.  
**Kian lesson:** publish per-renderer capability matrices and conformance tests; never imply universal widget parity.  
Official: https://dioxuslabs.com/learn/0.7/

### Leptos
**Model:** fine-grained reactive Rust web/full-stack framework.  
**Strengths:** SSR/streaming, reactive primitives, Rust server integration.  
**Trade-offs:** primarily web-oriented; native desktop/mobile requires a separate shell or integration; Rust/Wasm learning curve.  
**Kian lesson:** fine-grained reactivity is valuable, but strong web support does not equal broad native coverage.  
Official: https://book.leptos.dev/

### Slint
**Model:** declarative UI language and native renderer targeting desktop, mobile, and embedded.  
**Strengths:** native rendering, embedded orientation, declarative UI, constrained-device awareness.  
**Trade-offs:** separate UI language/build tooling; licensing and feature distinctions require careful review; ecosystem breadth differs from web.  
**Kian lesson:** native rendering and embedded need their own architecture. If Kian uses a DSL, language tooling must be first-class.  
Official: https://docs.slint.dev/

### Iced
**Model:** Rust retained-mode UI inspired by Elm's model/update/view architecture.  
**Strengths:** explicit messages and state transitions, Rust-native approach, clear reasoning model.  
**Trade-offs:** widget ecosystem, accessibility, platform/mobile coverage, and API maturity require version-specific checks.  
**Kian lesson:** explicit state transitions help reasoning; widget completeness, input methods, accessibility, and docs are release blockers.  
Official: https://iced.rs/

### egui
**Model:** immediate-mode Rust GUI.  
**Strengths:** fast iteration for developer tools, inspectors, debug UIs; native and web targets.  
**Trade-offs:** different mental model from retained UI; complex polished consumer interactions may need extra work.  
**Kian lesson:** immediate-mode is useful for tooling, but not automatically the right default for every product UI.  
Official: https://docs.rs/egui/latest/egui/

### GPUI
**Model:** GPU-rendered Rust UI foundation associated with the Zed editor.  
**Strengths:** performance-oriented rendering and editor/tooling use cases.  
**Trade-offs:** API evolution, external ecosystem, general-purpose accessibility, and platform coverage require scrutiny.  
**Kian lesson:** renderer speed is not enough; external adopters need stable APIs, docs, accessibility, and platform guarantees.  
Official: https://github.com/zed-industries/zed

## 6. Mobile and graphics

### Flutter
**Model:** Dart UI framework with its own widget/rendering system and mobile-first workflow.  
**Strengths:** consistent visuals, hot reload, mature mobile tooling, broad packages.  
**Trade-offs:** Dart is an additional language; platform channels/plugins mediate native APIs; desktop/web/mobile are not identical experiences.  
**Kian lesson:** consistent UI and feedback loops are valuable, but native escape hatches and plugin governance are essential.  
Official: https://docs.flutter.dev/

### React Native / Expo
**Model:** React/TypeScript component model backed by native mobile UI; Expo adds integrated development/build services.  
**Strengths:** reuse JS/TS skills, large ecosystem, native controls, strong developer workflow.  
**Trade-offs:** native module/build complexity, dependency compatibility, platform divergence, custom development builds for advanced native integrations.  
**Kian lesson:** TypeScript mobile needs reliable native-module contracts, device CI, and clear fallback behavior.  
Official: https://reactnative.dev/docs/getting-started and https://docs.expo.dev/

### Kotlin Multiplatform
**Model:** shares business logic across targets while allowing native UI or shared UI approaches.  
**Strengths:** native platform access and flexible sharing boundary.  
**Trade-offs:** not a single universal UI toolkit; platform-specific code/build configuration remain.  
**Kian lesson:** sharing business logic and sharing UI are separate choices. Do not force one UI layer when native UX is preferable.  
Official: https://www.jetbrains.com/help/kotlin-multiplatform-dev/get-started.html

### Bevy
**Model:** Rust ECS-based game engine and real-time application framework.  
**Strengths:** modular ECS, Rust-native design, active graphics/game ecosystem.  
**Trade-offs:** game-engine scope differs from business-app UI; editor, asset, physics, and production workflows differ from mature engines.  
**Kian lesson:** integrate specialist engines rather than trying to replace them in the first roadmap.  
Official: https://bevy.org/learn/book/introduction/

### Godot
**Model:** open-source general-purpose game engine with editor, scenes, animation, physics, and export pipeline.  
**Strengths:** integrated editor and production workflow, open-source access, multi-platform exports.  
**Trade-offs:** engine-specific workflow and scripting; not a general web/backend ecosystem.  
**Kian lesson:** specialized products win through depth. Kian graphics should focus on application integration and composability.  
Official: https://docs.godotengine.org/

### Three.js
**Model:** browser 3D library built around WebGL/WebGPU capabilities.  
**Strengths:** large ecosystem, examples, browser integration, flexible scene/rendering tools.  
**Trade-offs:** not a full game engine or app framework; scene management, asset optimization, and rendering knowledge remain developer responsibilities.  
**Kian lesson:** integrate mature graphics libraries and provide higher-level adapters before inventing a renderer.  
Official: https://threejs.org/docs/

### WebAssembly / Wasmtime
**Model:** portable binary instruction format and runtimes for sandboxed execution.  
**Strengths:** language-neutral compilation target, sandboxing model, server/edge/component opportunities.  
**Trade-offs:** host APIs, component model support, WASI versioning, debugging, and performance vary by runtime. Wasm is not automatically a browser UI or native API framework.  
**Kian lesson:** use Wasm as a targeted interoperability/runtime option, not as a magical universal target.  
Official: https://webassembly.org/ and https://wasmtime.dev/

## 7. Cross-project comparison

| Dimension | Strong examples | What Kian should learn | What to verify |
|---|---|---|---|
| Ecosystem breadth | React, Node, Electron | Packages, docs, examples, hiring and integrations matter | Package health and compatibility |
| Integrated workflow | Angular, Nuxt, NestJS, Flutter | First-party defaults reduce setup | Can layers still be used separately? |
| Concise UI authoring | Svelte, Vue | Readable syntax lowers learning cost | IDE, refactor, source-map quality |
| Fine-grained reactivity | Solid, Leptos | Granular updates can improve efficiency | Ownership, memory, debugability |
| Server-first delivery | Astro, HTMX, Fresh | Not every page needs a client runtime | Interactive/offline edge cases |
| Build feedback | Vite, esbuild | Fast iteration is a core product feature | Full cold/incremental build, not only transform |
| Runtime compatibility | Node | Existing packages are strategic assets | Native modules and standard APIs |
| Native shell | Tauri, Electron | Different WebView/bundled runtime trade-offs | OS behavior, lifecycle, accessibility |
| Native rendering | Slint, Flutter, GPUI | Rendering backend changes product constraints | Widgets, semantics, GPU fallback |
| Async backend | Axum, Actix, Fastify | Composable middleware and explicit execution | Cancellation, streaming, observability |
| Data access | SQLx, Drizzle, Kysely | SQL transparency and typed queries matter | Transactions, migrations, dialect support |
| AI readiness | Well-documented repos and toolchains | Agents need canonical context and executable checks | Agent pass rate and review burden |

## 8. Lessons for Kian's two editions

### Rust edition
- Build on Cargo/rustc initially; do not create a replacement package/compiler ecosystem without evidence.
- Treat compile-time, incremental builds, memory use, error messages, and IDE latency as product metrics.
- Choose one async runtime foundation for the first supported stack, while documenting integration boundaries.
- Keep ownership, cancellation, error conversion, and thread-safety explicit.
- Make native and embedded capabilities Rust-specific where the TypeScript runtime cannot provide equivalent semantics.
- Provide adapters to established Rust UI, database, and graphics projects where that is safer than rewriting.

### TypeScript edition
- Make Node compatibility a first-class target; optional Bun/Deno support should be explicit and tested.
- Separate type checking, runtime validation, transformation, bundling, and execution.
- Preserve npm package interoperability and document unsupported packages.
- Avoid relying on TS-only inference for cross-language contracts; use language-neutral schemas/protocols.
- Treat native modules and mobile build chains as platform-specific integrations.
- Provide a web-standard core where possible, with adapters for non-standard host APIs.

### Shared architecture
- Shared specs, test fixtures, capability identifiers, error semantics, serialization formats, docs structure, and conformance vectors.
- No mandatory shared Rust/TS runtime or cross-edition build step.
- Edition-specific idiomatic APIs and toolchains.
- A compatibility report that compares observable behavior, not source-code similarity.

## 9. Evaluation rubric for future audits

Do not publish scores until every shortlisted project is checked against the same rubric. Use a 0–4 scale only after collecting evidence:
- 0 = unsupported / no evidence;
- 1 = experimental or severely limited;
- 2 = usable with significant constraints;
- 3 = mature for the declared scope;
- 4 = strong, documented, and tested support.

Score separately:
1. API completeness;
2. documentation/tutorial quality;
3. release and compatibility policy;
4. plugin/package ecosystem;
5. accessibility;
6. platform coverage by OS;
7. build and iteration performance;
8. diagnostics/debugging;
9. security/supply-chain posture;
10. production deployment and observability;
11. maintainer activity and governance;
12. migration and interoperability.

Each score must cite evidence and include a confidence level. A low score must not be inferred merely from low popularity.

## 10. What this dossier does not claim

- It does not rank these products from best to worst.
- It does not claim every limitation affects every user or release.
- It does not infer performance from language choice or marketing claims.
- It does not replace version-pinned audits and controlled benchmarks.
- It does not cover every library, niche framework, plugin, commercial platform, or internal company stack.
- It does not certify platform support without device/OS testing.

The next audit should pin versions and capture license, release cadence, maintainer activity, issue/PR samples, platform capability, accessibility, build times, memory, binary/bundle size, and benchmark methodology.

## 11. Primary documentation index

- React: https://react.dev/
- Vue: https://vuejs.org/guide/
- Angular: https://angular.dev/overview
- Svelte: https://svelte.dev/docs
- Solid: https://docs.solidjs.com/
- Qwik: https://qwik.dev/docs/
- Preact: https://preactjs.com/guide/v10/getting-started
- Lit: https://lit.dev/docs/
- Next.js: https://nextjs.org/docs
- Nuxt: https://nuxt.com/docs
- SvelteKit: https://svelte.dev/docs/kit
- React Router: https://reactrouter.com/
- TanStack Start: https://tanstack.com/start/latest
- Astro: https://docs.astro.build/
- Vite: https://vite.dev/guide/
- webpack: https://webpack.js.org/concepts/
- Rspack: https://rspack.dev/
- Rollup: https://rollupjs.org/
- Rolldown: https://rolldown.rs/
- esbuild: https://esbuild.github.io/
- TypeScript: https://www.typescriptlang.org/docs/
- SWC: https://swc.rs/docs
- Babel: https://babeljs.io/docs/
- Oxc: https://oxc.rs/
- Node.js: https://nodejs.org/docs/latest/api/
- Bun: https://bun.sh/docs/
- Deno: https://docs.deno.com/
- Cargo: https://doc.rust-lang.org/cargo/
- Express: https://expressjs.com/
- Fastify: https://fastify.dev/docs/latest/
- NestJS: https://docs.nestjs.com/
- Hono: https://hono.dev/docs/
- Axum: https://docs.rs/axum/latest/axum/
- Actix Web: https://actix.rs/docs/
- SQLx: https://docs.rs/sqlx/latest/sqlx/
- Diesel: https://diesel.rs/guides/
- Prisma: https://www.prisma.io/docs
- Drizzle: https://orm.drizzle.team/docs
- Kysely: https://kysely.dev/
- Electron: https://www.electronjs.org/docs/latest/
- Tauri: https://tauri.app/learn/
- Dioxus: https://dioxuslabs.com/learn/0.7/
- Leptos: https://book.leptos.dev/
- Slint: https://docs.slint.dev/
- Iced: https://iced.rs/
- egui: https://docs.rs/egui/latest/egui/
- Flutter: https://docs.flutter.dev/
- React Native: https://reactnative.dev/docs/getting-started
- Expo: https://docs.expo.dev/
- Kotlin Multiplatform: https://www.jetbrains.com/help/kotlin-multiplatform-dev/get-started.html
- Bevy: https://bevy.org/learn/book/introduction/
- Godot: https://docs.godotengine.org/
- Three.js: https://threejs.org/docs/
- WebAssembly: https://webassembly.org/
- Wasmtime: https://wasmtime.dev/

## 12. Evidence and freshness notes

The report uses official documentation for product intent and API surface; surveys for aggregate sentiment; and public issue/community discussions only as qualitative signals. The State of JavaScript 2026 results were scheduled for 10 December 2026, after this snapshot date, so the published 2025 edition is the appropriate current survey source. Relevant evidence:
- Stack Overflow 2026 technology data: https://survey.stackoverflow.co/2026/technology/data
- Stack Overflow 2026 AI data: https://survey.stackoverflow.co/2026/ai/data
- State of JavaScript 2025 front-end framework pain points: https://2025.stateofjs.com/en-US/libraries/front-end-frameworks/
- State of JavaScript 2025 build-tool pain points: https://2025.stateofjs.com/en-US/libraries/build-tools/
- State of Rust 2025 results (published March 2026): https://blog.rust-lang.org/2026/03/02/2025-State-Of-Rust-Survey-results/
- Rust UI landscape study: https://andygauge.github.io/rust-gui-frameworks/topics

