# Proposal: lazy-resource-readiness-canon

## Why

Fix f40d4183 (bd rc-f57aq, rc-m9xta, rc-800of) made lazily started resources
report `Degraded` (HTTP 200, pod Ready) instead of `Unhealthy` (HTTP 503,
pod NotReady) until first use, so a route without traffic no longer holds its
pod out of rotation. That behaviour is normative — deployment gating depends
on it — but it lives only in `CONTEXT-MAP.md` (glossary, line 146) and
`docs/src/operations/health.md` (line 95). AGENTS.md puts normative behaviour
in `openspec/specs`; the health/readiness capability in canon has no
requirement capturing the rule. bd rc-m7ukj asks for the missing delta
clause. This change is the canon record: it adds the rule as an ADDED
requirement to the `lifecycle` capability and changes no code.

## What Changes

- ADDED requirement `Lazily started resources report Degraded until first
  use` in `openspec/changes/lazy-resource-readiness-canon/specs/lifecycle/spec.md`,
  covering: an unstarted lazy resource (bridge sidecar, producer pool)
  reports `Degraded` and readiness serves HTTP 200; only a real start/load
  failure or probe timeout reports `Unhealthy` with HTTP 503; the WASM load
  state is tracked per endpoint.
- No Rust or code changes. No `docs/**`, ADR, or CI edits. No MODIFIED
  requirements: no existing canon requirement states or contradicts the rule
  (the worst-status aggregation `Unhealthy > Degraded > Healthy` is already
  canon in `lifecycle` and is only referenced, not changed).
- Affected crates: none (spec-only change). bd issue: rc-m7ukj.

## Acceptance criteria

- `openspec validate lazy-resource-readiness-canon --type change` passes
  (delta parses; no delta-structure errors; no TBD scenarios).
- The `lifecycle` delta states the unstarted→`Degraded`/200 rule, the
  failure/timeout→`Unhealthy`/503 rule, and per-endpoint WASM load state,
  each with testable scenarios consistent with the pinned implementation
  (see design.md code citations).

## Risk budget

Documentation-only risk: wording could drift from the implemented
behaviour. Mitigated by the implementation probe in design.md, which cites
the code and tests that pin each scenario. Out of bounds: any crate change,
docs edit, or re-litigating the owner ruling recorded in rc-f57aq.
