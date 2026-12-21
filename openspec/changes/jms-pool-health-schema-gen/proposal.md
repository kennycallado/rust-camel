# Proposal: jms-pool-health-schema-gen

## Why

`schemas/jms-pool-health-config.json` is a hand-authored scoped fragment (mission 371).
bd rc-ljw1a (e_opus ruling 2026-10-20) accepted the hand-authored file for landing, but
ruled the durable fix is to derive the schema from Rust: every edit to the four health
fields of `JmsPoolConfig` (`health_timeout_ms`, `health_failure_threshold`,
`health_broker_probe_mode`, `health_check_interval_ms`) currently requires a parallel,
undetectable-until-drift edit of the JSON fragment. The canonical pattern already exists:
`canonical-route-spec.json` and `component-metadata.json` are emitted by
`cargo xtask schema` from `schemars::JsonSchema` derives, byte-compared in `--check` mode.
The hand-authored file additionally forces `cargo xtask schema --check` to carry an
executable handwritten-schema validator (`validate_jms_pool_health_schema` and its tests)
that exists only because no generator could diff the file.

## What Changes

- `camel-component-jms` gains a `schema` feature (camel-dsl pattern:
  `schemars = { optional = true }`, `schema = ["dep:schemars", ...]`). Normal builds are
  unchanged.
- A scoped view struct `JmsPoolHealthConfig` (four health fields, doc-comment
  descriptions, serde defaults shared with `JmsPoolConfig`) derives `JsonSchema`
  behind the feature. `HealthBrokerProbeMode` gains `Serialize` (unconditional) and a
  cfg-gated `JsonSchema` + `#[schemars(inline)]` derive so the emitted fragment keeps the
  inline `enum: ["reuse", "skip"]` contract.
- `xtask run_schema_generation` emits `schemas/jms-pool-health-config.json` (write mode)
  and byte-compares it (`--check` mode), with a documented post-generation overlay that
  re-attaches `$id`, root `title`, root `description`, and `additionalProperties: true`.
- The hand-authored drift checks are retired: `validate_handwritten_schemas`,
  `validate_jms_pool_health_schema`, the `handwritten_schema_tests` module, and xtask's
  now-unused production `jsonschema` dependency.
- `crates/components/camel-jms/tests/jms_pool_health_schema.rs` keeps pinning the runtime
  contract (four-property scope, bounds, defaults, enum, rejection behavior) but stops
  claiming hand-authored provenance.

Explicitly excluded: schema content changes (bounds, defaults, enum values, `$id`,
title/description text stay exactly as published); runtime validation semantics; `docs/**`;
the handwritten `llm-generic-provider.schema.json` (stays handwritten, keeps its README note).

## Acceptance criteria

- `cargo xtask schema` regenerates `schemas/jms-pool-health-config.json` byte-stably;
  `cargo xtask schema --check` exits 0 with no handwritten validator involved.
- The emitted file keeps the published contract: exactly four health properties, no
  `required`, `additionalProperties: true`, minimum 1 on all three numeric fields,
  maximum `u64::MAX`/`u32::MAX` on timeout/threshold, no maximum on interval, defaults
  3000/3/`"reuse"`/5000, inline enum `["reuse","skip"]`, same `$id`/title/description.
- A durable parity pin proves compatibility, not just reproducibility: the generated
  file, parsed as JSON with only its three new `format` annotations removed, equals the
  pre-change hand-authored file parsed as JSON (order-insensitive, exact integers).
- `cargo test -p camel-component-jms --test jms_pool_health_schema` green (six existing
  assertions unchanged + new parity pin); `cargo test -p camel-component-jms`,
  `cargo test -p xtask` green.
- Feature wiring verified: standalone default JMS build + tests, schema-enabled JMS
  tests (`cargo test -p camel-component-jms --features schema`), schema-enabled JMS
  covered by the workspace `--all-features` Clippy gate, schema-enabled compile path
  via `cargo test -p xtask` + `cargo xtask schema --check`, `cargo xtask
  lint-publish-cycles` green; no new direct non-optional dependency for
  `camel-component-jms` (schemars already arrives transitively via camel-api).
- `openspec validate jms-pool-health-schema-gen --type change --json` passes
  (`skip_specs: true`, reason recorded).

## Risk budget

Low. The schema artifact is regenerated from a probe-verified generator shape; the
contract tests are already executable and stay authoritative. Acceptable: `format`
annotation keys (`uint64`/`uint32`) and alphabetical key order appear in the generated
file where the hand-authored file did not have them (JSON-Schema-annotation-only; the
executable contract tests do not assert their absence). Out of bounds: any change to
runtime validation, bridge behavior, or the published JSON contract semantics.
