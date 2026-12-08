# Kian Architecture Overview

## Architectural goal

Kian is one product with two independently usable implementations:

- Kian Rust: an end-to-end ecosystem implemented and operated from Rust.
- Kian TypeScript: an end-to-end ecosystem implemented and operated from TypeScript.

The product should feel coherent across both editions, but neither edition may be a thin wrapper around the other.

## Architectural layers

The following is a target architecture, not a claim that these layers have been implemented.

1. **Language and project layer:** project model, module conventions, configuration, public API conventions.
2. **Compiler and build layer:** parsing/transformation where required, dependency graph, incremental build, bundling, code generation, diagnostics, source maps.
3. **Execution layer:** browser, server, native, worker, edge, and embedded execution adapters as applicable.
4. **UI layer:** component model, reactivity/state, rendering, styling, forms, routing, accessibility, animation.
5. **Application services:** networking, serialization, validation, authentication, authorization, storage, database access, realtime, background work.
6. **Platform adapters:** browser APIs, desktop shells, mobile APIs, operating-system services, graphics backends, device integrations.
7. **Developer experience:** CLI, project templates, dev server, test runner, inspector, debugger integration, profiler, docs, migration tools.
8. **Distribution:** package management, registries, build artifacts, signing, release, deployment adapters.

## Dependency direction

Higher-level packages may depend on lower-level contracts. Lower-level packages must not depend on application frameworks. Platform-specific behavior belongs behind explicit adapters or capability interfaces.

A suggested dependency direction:

```text
CLI / Templates / Docs
          |
Application Frameworks
          |
UI / Server / Data / Graphics APIs
          |
Runtime and Platform Adapters
          |
OS / Browser / Network / GPU
```

The diagram is conceptual. The Rust and TypeScript editions each own their implementation of this stack.

## Shared versus independent

Allowed to share:
- Language-neutral specifications and behavioral contracts.
- Design tokens and neutral asset formats.
- Documentation concepts, product terminology, and public capability definitions.
- Test fixtures and conformance cases that can be consumed independently.
- Versioned compatibility and security policies.

Not allowed as a mandatory dependency:
- Rust source or compiled Rust runtime required by TypeScript.
- TypeScript source or Node tooling required by Rust.
- One edition's compiler, package manager, or dev server required to build the other.
- A single shared runtime disguised as language bindings.

Optional interoperability may use stable boundaries such as HTTP, JSON, protocol buffers, WebAssembly components, or documented FFI. Interoperability must remain optional.

## Platform strategy

Do not define support as a single yes/no property. Each capability needs a target-specific status:
- Supported and tested
- Supported with limitations
- Experimental
- Planned
- Not supported
- Not applicable

A platform may support rendering but not background execution, notifications, filesystem access, or a particular native API. These capabilities must be tracked separately.

## Quality attributes

Every major subsystem should have explicit requirements for:
- Correctness and determinism
- Performance and resource usage
- Security and permissions
- Accessibility and input methods
- Observability and diagnostics
- Portability and compatibility
- Documentation and learnability
- Maintainability and release sustainability

## Architecture gates

No subsystem should be considered stable until it has:
1. A written specification and rationale.
2. A minimal working implementation in each relevant edition.
3. Cross-edition behavioral conformance tests.
4. Platform-specific tests for every claimed target.
5. Public API documentation and runnable examples.
6. Security and accessibility review appropriate to its surface.
7. Performance baselines with reproducible methodology.
