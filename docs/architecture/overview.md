# Kian Architecture Overview

## Architectural goal

Kian is one product vision delivered through two fully independent implementations:

- **Kian Rust:** an end-to-end ecosystem built and operated independently in Rust.
- **Kian TypeScript:** an end-to-end ecosystem built and operated independently in TypeScript.

The only intended commonality is equivalent externally observable results for agreed user workflows. The editions do not share implementation assets or internal infrastructure.

## Independence boundary

Each edition independently owns its source code, architecture, APIs, compiler or transformation pipeline, runtime strategy, UI engine, design system, styling, routing, state, forms, networking, backend, storage, platform adapters, CLI, build system, package manager, dependencies, tests, CI, debugging tools, documentation, examples, and release process.

They may have different repository structures, development methods, API designs, priorities, and maturity levels. No shared source, generated code, internal specifications, design-token implementation, test harness, CI system, developer tool, or dependency may be required by both.

## Host facilities

Kian builds its own framework-owned capabilities. It may rely on unavoidable host facilities such as browser engines, operating-system APIs, JavaScript execution environments, or external database servers. These are host/platform dependencies, not shared Kian implementations, and must be documented separately for each edition.

TypeScript source is transformed to JavaScript for execution in a JavaScript host/runtime. Kian must not claim that TypeScript can execute without such an environment.

## Conceptual layers

The following capability layers are independently implemented by each edition:

1. Language and project model.
2. Compiler/transformation and build pipeline.
3. Execution and lifecycle.
4. UI, rendering, styling, forms, routing, accessibility, and animation.
5. Application services: networking, validation, identity integration, storage, databases, and background work.
6. Platform adapters: browser, desktop, mobile, graphics, and device APIs.
7. Developer experience: CLI, templates, development server, tests, debugging, profiling, and documentation.
8. Distribution: package management, artifacts, signing, release, and deployment.

## Platform strategy

Do not define support as one global yes/no property. Each edition must document target-specific maturity: supported and tested, supported with limitations, experimental, planned, unsupported, or not applicable.

A platform may support rendering but not background execution, notifications, filesystem access, or a particular native API. Track capabilities separately.

## Quality attributes

Each edition must independently establish requirements and evidence for correctness, performance, security, accessibility, observability, portability, maintainability, and learnability.

## Architecture gates

A subsystem should not be called stable until its own edition has a reviewed design, working implementation, tests, platform validation for claimed targets, public API documentation, runnable examples, and appropriate security/accessibility review. Cross-edition evaluation may compare outcomes but must not introduce shared internal infrastructure.
