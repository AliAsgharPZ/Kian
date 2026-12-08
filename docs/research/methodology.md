# Research Methodology and Evidence Policy

## Purpose

This document explains how Kian evaluates competing frameworks and ecosystem technologies. The goal is to make strategic decisions traceable and prevent marketing claims from being mistaken for evidence.

## Evidence hierarchy

1. **Primary technical sources:** official documentation, specifications, release notes, source code, issue trackers, and project roadmaps.
2. **Independent technical evidence:** reproducible benchmarks, independent audits, technical articles, conference talks, and comparative implementations.
3. **First-hand practitioner reports:** public forum posts, Reddit discussions, issue comments, and production retrospectives.
4. **Secondary summaries:** comparison articles and curated lists. These are discovery aids, not final proof.

## Required competitor record

For each important competitor, record:

- Project name, category, official URL, repository URL, license, current stable version, and research date.
- Supported languages, runtimes, operating systems, architectures, and deployment targets.
- Architecture and execution model.
- Core capabilities and missing capabilities.
- Performance evidence, including benchmark methodology and hardware.
- Developer experience: setup, docs, diagnostics, build times, debugging, migrations.
- Accessibility, security, and platform integration.
- Ecosystem health: release cadence, maintainers, governance, funding, issue/PR activity.
- Community sentiment, with links and context.
- Strengths, weaknesses, target users, and workload fit.
- Kian implications: integrate, learn from, compete directly, or explicitly avoid replacing.

## Community feedback rules

- A single comment is an anecdote, not a consensus.
- Record date, version, operating system, workload, and relevant context when available.
- Separate a reproducible defect from a subjective preference.
- Look for counterexamples and positive reports, not only complaints.
- Do not infer the views of an entire community from votes or a small thread.
- Avoid collecting personal data about commenters.

## Benchmark rules

- Publish source code, commands, dependency versions, hardware, OS, and raw results.
- Compare equivalent applications and equivalent production settings.
- Measure cold and warm starts, build and incremental build time, memory, CPU, binary/bundle size, and responsiveness where relevant.
- Repeat runs and report variance.
- Separate framework overhead from application architecture and third-party dependencies.
- Do not publish a single "fastest framework" score across unrelated workloads.

## AI evaluation rules

Evaluate AI coding assistance using fixed tasks and the same model/tool settings where possible. Record:
- Task specification and repository context supplied.
- Model and tool version, date, and configuration.
- Whether the agent used docs, tests, or external tools.
- Build/test pass rate, correctness, security findings, accessibility, and human correction effort.
- Hallucinated APIs, outdated patterns, dependency mistakes, and unrequested scope changes.

Do not treat AI-generated code volume or speed as a quality metric.

## Update cadence

- Recheck active competitors at least once per quarter.
- Recheck release versions and security advisories before publishing any adoption recommendation.
- Mark stale claims and preserve previous snapshots rather than silently rewriting history.
- Add a changelog entry when a major competitive conclusion changes.

## Known limitations

The current landscape report is a broad first pass. It does not claim exhaustive review of all competitors, every public issue, every comment, or all supported platform combinations. Any numerical rating or ranking must wait until a transparent scoring model and repeatable evidence exist.
