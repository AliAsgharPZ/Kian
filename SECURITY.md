# Security Policy

Kian is in an early, pre-implementation stage. Security reporting and response procedures will be expanded before a production release.

## Reporting a vulnerability

Please do not publish exploitable vulnerability details in a public issue.

Use GitHub's private vulnerability reporting feature for this repository if it is enabled. If it is unavailable, contact the repository owner through a private channel listed on the GitHub profile and include:
- A concise description of the affected component.
- Steps to reproduce, preferably with a minimal proof of concept.
- Impact and affected versions/commits.
- Any suggested mitigation.

Do not include real user data, credentials, or secrets.

## Scope

Once implementation begins, the security policy will identify supported release branches and response expectations. Until then, no component should be considered production-ready or security-audited.

## Security engineering priorities

- Least privilege and explicit capability permissions.
- Safe defaults for filesystem, process, network, and native API access.
- Dependency and supply-chain scanning.
- Reproducible and verifiable release artifacts.
- Memory safety and unsafe-code review in Rust components.
- Injection, XSS, CSRF, SSRF, authentication, and authorization testing.
- Secure handling of secrets, logs, and user data.
