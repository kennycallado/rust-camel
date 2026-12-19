# Proposal: rabbitmq-canon-envelope

## Why

No canon `openspec/specs/rabbitmq-component/` exists. The rabbitmq requirements
live only in the archived delta `2026-10-17-rabbitmq-component`, and that text
is stale in two places:

- The TLS provider migrated from ring to aws-lc-rs (ADR-0106, bd `rc-2bofp`);
  the delta still pins `rustls--ring` and forbids aws-lc edges.
- The delivery-envelope headers (`rabbitmq.redelivered`, `rabbitmq.exchange`,
  `rabbitmq.routingKey`) were never spec'd. The `rabbitmq-redelivered-outbound`
  change (bd `rc-d4nyu`) added the outbound drop with `skip_specs: true`.
- The `rabbitmq-tls-transport` change (bd `rc-l8ohw`) added broker TLS support
  with `skip_specs: true`, so TLS behavior has no delta text at all.

An e_opus review of the user delivery-envelope patch (rc-o6hf6) asked for a
canon sync plus an envelope requirement (bd rc-gl9dd).

## What Changes

- Add `openspec/changes/rabbitmq-canon-envelope/specs/rabbitmq-component/spec.md`
  with `## ADDED Requirements` holding the complete current canon: the 16
  requirements from the 2026-10-17 delta, with the two supersessions applied
  (TLS provider, envelope drop), plus a new delivery-envelope requirement and
  a TLS transport requirement sourced from docs and code (provenance flagged
  in design.md).
- Spec-only change. No code, docs, CI, or ADR edits.
- Archive (at master merge time) creates `openspec/specs/rabbitmq-component/spec.md`.

## Acceptance criteria

- `openspec validate rabbitmq-canon-envelope --type change --json` returns
  `valid: true` with zero issues after every edit.
- Every requirement and scenario in the delta is backed by archived delta text
  or by current code/docs behavior (knob check in design.md); no invented
  behavior.
- Requirement and scenario names are stable English; archived names are kept
  where the requirement survives.

## Risk budget

Low: no runtime surface changes; the delta is documentation canon. The archive
merge is the only behavior-bearing step and it is a pure spec write. Out of
bounds: code, docs pages, ADRs, dependency changes, canon specs of other
capabilities.

Affected crates: none (openspec only).

Bd: rc-gl9dd
