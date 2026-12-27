# Proposal: fuzz-lock-refresh

## Why

The separate fuzz workspace lock is stale. PR #100 reports lock drift and four security advisories. Track this maintenance fix in `rc-myibk`.

## What Changes

Update only `fuzz/Cargo.lock`, plus this OpenSpec change directory. Use the pinned nightly-2026-09-24 toolchain. Prefer targeted serde_json and url updates over a full dependency refresh.

Affected crate: `camel-fuzz` and its resolved dependency graph. No production crate source changes.

Do not change root manifests or locks, audit configuration, CI, flake files, documentation, or fuzz source. A manifest constraint may justify changing `fuzz/Cargo.toml` only. Any wider requirement stops the mission.

## Acceptance criteria

- Fuzz locked metadata changes from failure to exit 0.
- Fuzz audit changes from four vulnerabilities to zero, with exit 0.
- serde_json resolves to at least 1.0.157 and url to at least 2.5.9.
- Root locked metadata and audit remain successful; root lock remains unchanged.
- Attempt both fuzz compilation checks and report exact limitations, if any.
- Formatting, applicable local gates, and OpenSpec validation pass.
- Inspect lock churn and report all package changes; no unexplained downgrades.

## Risk budget

Accept dependency graph reconciliation required by current path manifests and targeted fixes. Existing allowed audit warnings may remain. Do not add ignores or change production behavior. No public behavior changes require delta specs; `.openspec.yaml` records `skip_specs: true`.
