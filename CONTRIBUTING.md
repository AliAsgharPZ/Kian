# Contributing to Kian

Thank you for considering a contribution.

Kian is in its architecture and research phase. Early contributions should improve clarity, feasibility, and evidence before adding speculative implementation.

## Before starting

1. Read [README.md](README.md), [the architecture overview](docs/architecture/overview.md), and [the independent-editions decision](docs/decisions/0001-independent-editions.md).
2. Search existing issues and discussions before opening a duplicate.
3. For significant changes, open an issue or proposal first.
4. Keep pull requests focused and explain the user problem being solved.

## Non-negotiable architecture rule

Kian Rust and Kian TypeScript are independent, first-class editions. A change must not introduce a mandatory dependency from one edition to the other. Shared specifications and test fixtures are welcome; shared runtime/build dependencies are not.

## Contribution areas

- Architecture reviews and RFCs.
- Competitor and platform research with primary sources.
- Small, reproducible proof-of-concept implementations.
- Specification and conformance-test design.
- Documentation, examples, accessibility, and security review.
- Build, CI, and developer-experience tooling.

## Pull request expectations

A pull request should include:
- The problem and intended behavior.
- Relevant design decision or specification.
- Scope and affected edition(s).
- Tests and exact commands run.
- Platform(s) tested and not tested.
- Compatibility, security, and accessibility implications.
- Known limitations and follow-up work.

Do not claim a platform or feature is supported based only on compilation.

## Code and documentation quality

- Prefer small modules with clear ownership.
- Avoid undocumented magic and unnecessary abstractions.
- Keep examples runnable and version-correct.
- Document public APIs and error behavior.
- Add regression tests for fixed bugs.
- Do not commit secrets, credentials, personal data, generated binaries, or unrelated formatting churn.

## Research contributions

Include source URLs, access date, product version, and a short explanation of what the source supports. Distinguish official claims, independent measurements, and personal anecdotes. See [research methodology](docs/research/methodology.md).

## Licensing

A repository license has not yet been selected. Do not submit code copied from third-party projects unless its license and attribution requirements have been checked. Do not assume contributions are accepted under an unstated license; licensing terms will be published before external code contributions are merged.
