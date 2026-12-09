# Repository-Level Tooling

Kian Rust and Kian TypeScript must maintain independent development and release toolchains.

This directory must not host mandatory tools shared by both editions. In particular, do not place a shared compiler, build system, package manager, test harness, CI framework, parity runner, or code generator here.

Edition-specific developer tools belong with their respective edition and must be independently usable.

Any repository-level utility retained here must be optional administrative tooling only. It must not be required to install, build, test, debug, or release either edition.
