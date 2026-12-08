# Platform Capability Matrix

This matrix is a planning framework. No target is considered shipped or supported until CI, device testing, and release processes exist.

## Target groups

| Target group | Representative environments | Core requirements |
|---|---|---|
| Web | Modern Chromium, Firefox, Safari | DOM, accessibility, responsive layout, browser APIs, SSR/hydration, browser compatibility |
| PWA | Installable browser apps | Offline cache, service workers, updates, storage quotas, install UX |
| Browser extensions | Chromium and Firefox extension platforms | Manifest versions, permissions, content scripts, background/service workers, store packaging |
| Desktop | Windows, macOS, Linux; BSD as a later investigation | Windows/macOS/Linux windowing, filesystem, notifications, menus, accessibility, signing, installers, updates |
| Mobile | Android and iOS/iPadOS | Lifecycle, permissions, navigation, background tasks, notifications, deep links, signing, app-store release |
| TV and large-screen | Android TV, tvOS, web-based TV environments | Remote input, focus navigation, overscan/safe areas, media playback, accessibility |
| Wearables | watchOS, Wear OS | Small displays, constrained lifecycle, sensors, power, platform-specific APIs |
| Server | Linux and Windows server environments, containers | HTTP, async/concurrency, observability, process lifecycle, graceful shutdown |
| Edge/serverless | Workers, isolates, WASM runtimes, function platforms | Runtime constraints, cold start, memory/time limits, streaming and networking APIs |
| CLI/TUI | Windows Terminal, macOS Terminal, Linux terminals | Shell compatibility, terminal capabilities, Unicode, keyboard, accessibility, color handling |
| Graphics | WebGPU, Vulkan, Metal, DirectX, OpenGL | Adapter discovery, shader pipeline, resource management, fallback and profiling |
| Embedded/IoT | Linux SBCs, RTOS, microcontrollers | no_std where relevant, memory constraints, hardware abstraction, cross-compilation, device testing |

## Support status vocabulary

- **Stable:** documented, tested in CI and representative real devices, covered by compatibility policy.
- **Supported:** usable and tested, but with known limitations.
- **Experimental:** API or platform integration may change; not recommended for critical production use.
- **Planned:** not implemented.
- **Not supported:** deliberately outside current scope.
- **Not applicable:** target does not expose the capability.

## Per-capability matrix template

Every release should publish a matrix with one row per capability and separate Rust/TypeScript columns.

| Capability | Rust Web | TS Web | Rust Desktop | TS Desktop | Rust Mobile | TS Mobile | Notes |
|---|---|---|---|---|---|---|---|
| UI rendering | Planned | Planned | Planned | Planned | Planned | Planned | Renderer-specific |
| Routing | Planned | Planned | Planned | Planned | Planned | Planned | URL and navigation semantics differ |
| Filesystem | Planned | Planned | Planned | Planned | Planned | Planned | Permission-gated |
| Notifications | Planned | Planned | Planned | Planned | Planned | Planned | Platform API differences |
| Background tasks | Planned | Planned | Planned | Planned | Planned | Planned | OS lifecycle restrictions |
| Database access | Planned | Planned | Planned | Planned | Planned | Planned | Driver and storage model differ |
| Accessibility | Planned | Planned | Planned | Planned | Planned | Planned | Must be a release gate |
| Graphics acceleration | Planned | Planned | Planned | Planned | Planned | Planned | Backend-dependent |

## Important constraints

- "Runs on Android" does not mean every desktop API works on Android.
- "Supports WebAssembly" does not imply unrestricted filesystem, networking, threads, or OS access.
- Browser support depends on browser version and permission model.
- Desktop WebViews differ across operating systems and can expose different engine versions.
- iOS background execution and distribution are constrained by Apple's platform policies.
- Embedded support is not a realistic parity target for a general TypeScript runtime; Kian TypeScript should define the actual supported host environments instead of promising bare-metal support.
- TV and wearable support should be treated as dedicated product surfaces, not just responsive breakpoints.

## Release gate

A platform is not "supported" based only on successful compilation. It must pass install, launch, lifecycle, input, accessibility, networking, storage, packaging, update, and regression tests appropriate to that target.
