# Proposal: routing-slip-hop-cap

## Why

`RoutingSlipService::call` splits the evaluated slip and resolves/calls every
segment with no hop cap (`crates/camel-processor/src/routing_slip.rs:56-71`).
A slip frequently comes from an exchange header, so a sender can supply an
unbounded delimiter-separated list of endpoints (ADR-0032: unbounded resource
decision from exchange data; CWE-770, GitHub AI Scan alert #25). The recipient
list already caps its list with `max_recipients` (`DEFAULT_MAX_RECIPIENTS =
1_000`) and the dynamic router caps iterations with `max_iterations`.

## What Changes

- Add `DEFAULT_MAX_HOPS` (1_000) and `RoutingSlipConfig::max_hops` with the
  same naming/default style as the recipient list, plus a `max_hops` builder
  method on the config.
- Expose `max_hops` on the DSL `routing_slip` step (default 1_000), thread it
  through `DeclarativeRoutingSlip` in camel-core (amended scope), and
  regenerate the route JSON schema, TypeScript types, and camel-lint copy.
- The processor counts non-empty trimmed segments before resolving any URI and
  fails with `CamelError::ProcessorError` above the cap. Empty and whitespace
  segments do not count; the configured delimiter is used.
- Builder exposure uses the existing `routing_slip_with_config` with a config
  carrying `max_hops` (same shape as `dynamic_router_with_config`).

Explicitly excluded: no truncation (routing slip fails closed, unlike the
recipient list truncation), no new validation error for a zero cap, no other
camel-core behavior changes, no canonical spec edits (archive at merge).

Affected crates: camel-api, camel-processor, camel-dsl, camel-builder,
camel-core (amended plumbing only), camel-lint (generated schema copy).
Bd: rc-x5rwa. Target rc.4 / 0.77.0.

## Acceptance criteria

- `RoutingSlipConfig::new(...).max_hops` equals `DEFAULT_MAX_HOPS` (1_000);
  `max_hops(4)` sets 4.
- Cap 4 with 5 non-empty URIs fails with `ProcessorError` mentioning routing
  slip, the cap (4), and the count (5), and the endpoint resolver is called
  zero times.
- Cap 4 with 4 non-empty URIs succeeds; each URI is resolved and called once.
- Empty/whitespace segments do not count toward the cap; a custom delimiter
  counts segments split by that delimiter.
- DSL `routing_slip: { simple: ..., max_hops: 4 }` parses and compiles to
  `DeclarativeRoutingSlip { max_hops: 4, ... }`; builder config carries
  `max_hops`; `cargo xtask schema --check` exits 0 with `max_hops` in
  `RoutingSlipData` (JSON schema, TS, camel-lint copy).

## Risk budget

Acceptable: a routing slip longer than 1_000 segments now fails instead of
running. Out of bounds: changing recipient-list semantics, truncating a routing
slip, or editing camel-core outside the amended plumbing sites.
