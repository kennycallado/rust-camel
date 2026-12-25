# Proposal: adr-formal-verification-strategy

## Why

The `rust-camel` workspace relies on unit tests, integration suites, `cargo-fuzz`, and `cargo-mutants` to validate correctness. None of those tools prove unbounded state-machine invariants, exhaustive bitvector equivalence, or atomic memory-ordering safety. Adopting formal verification without clear boundaries risks breaking `cargo publish` topology (ADR-0055), splitting `sccache` keys, tripping `clippy --all-targets -- -D warnings`, or stalling `conductor-light` autopilot workers on solver churn.

Epic `rc-cp3ds` tracks tiered formal verification adoption. Task `rc-cp3ds.1` establishes the strategy in ADR-0107. Once ADR-0107 is merged and accepted on `main`, it unblocks Stage 0b quick wins (`rc-cp3ds.2`), ADR-0018 pure core extraction (`rc-cp3ds.3`), and Verus Pilot 1 (`rc-cp3ds.4`).

## What Changes

Included:
- Author `docs/adr/0107-tiered-formal-verification-strategy.md` with `- Status: Proposed (2026-12-25)` on the feature branch (flipping to `Accepted` on owner/master merge to `main`). Cover the verified pure core plus unverified async shell split, the six-tier tool and placement matrix (orthogonal to ADR-0064/0069 test tiers), workspace/Nix/clippy/`sccache` isolation, differential `proptest` and lockfile hygiene, non-blocking CI and `conductor-light` governance, Pilot 1 seams/theorems/falsifiable Go/No-Go criteria, and explicit non-claims.
- Add the ADR-0107 entry to `CONTEXT-MAP.md` under `## Architecture Decisions`.

Excluded:
- No Rust source, manifest, workflow, or `flake.nix` edits.
- No `verification/` crate (`rc-cp3ds.4`), no `proptest`/Kani/Loom suites (`rc-cp3ds.2`), and no `camel-core` refactoring (`rc-cp3ds.3`).
- No edits to `AGENTS.md`, `.opencode/`, or `openspec/specs/**` (`skip_specs: true`).

Affected crates: none (documentation only). Tracking: bd `rc-cp3ds.1` (parent epic `rc-cp3ds`).

## Acceptance criteria

- `docs/adr/0107-tiered-formal-verification-strategy.md` records all six strategy decisions, Pilot 1 seams and falsifiable Go/No-Go gates, explicit non-claims, and `Status: Proposed` pre-merge governance.
- `CONTEXT-MAP.md` indexes ADR-0107 with a valid relative link and zero broken symbol citations.
- `openspec validate adr-formal-verification-strategy --type change --json` passes with `skip_specs: true`.
- `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`, and `cd docs && mdbook test` exit 0.

## Risk budget

This change edits documentation only and modifies no runtime behavior or public API. The main risk is prescribing unenforceable boundaries or citing inaccurate code seams. Every cited ADR, workflow, flake binding, crate name, and source file must match the live tree. Normative runtime and toolchain changes belong to `rc-cp3ds.2`, `rc-cp3ds.3`, and `rc-cp3ds.4`.
