# Design: jms-pool-health-schema-gen

## Audit (probe evidence)

- `crates/components/camel-jms/src/config.rs`: `JmsPoolConfig` deserializes 12 fields;
  the four health fields carry `#[serde(default = "...")]` fns
  (`default_health_timeout_ms` = 3000, `default_health_failure_threshold` = 3 (u32),
  `default_health_check_interval_ms` = 5000) and `#[serde(default)]` +
  explicit `Default` impl → `Reuse` on `HealthBrokerProbeMode`
  (`#[serde(rename_all = "lowercase")]`, currently `Deserialize`-only).
  `validate()` rejects 0 for the three numeric fields (hence schema `minimum: 1` on
  timeout/threshold/interval); unsupported probe modes are rejected by serde enum
  deserialization, not by `validate()`.
- `schemas/jms-pool-health-config.json` (hand-authored): 4 properties, no `required`,
  `additionalProperties: true`, `minimum: 1` everywhere, `maximum` `u64::MAX`
  (timeout) and `u32::MAX` (threshold), NO maximum on interval, defaults
  3000/3/`"reuse"`/5000, inline `enum: ["reuse","skip"]`, plus `$schema`, `$id`
  (GitHub raw URL), root title/description prose.
- `tests/jms_pool_health_schema.rs` pins: exact 4-property key set,
  `additionalProperties == true`, defaults/min/max values, enum entries, rejection of
  zero / wrong type / u64+u32 overflow, omitted-keys-validate, unknown-other-key
  permitted. It does NOT assert `$id`/title/description, `format`, or key order.
- `scripts/xtask/src/main.rs`: `run_schema_generation(check)` builds `(path, content)`
  artifacts from pure content fns, byte-compares in check mode, writes in write mode.
  `validate_handwritten_schemas` → `validate_jms_pool_health_schema` (~:1975-2062) is
  the ONLY handwritten check; `llm-generic-provider.schema.json` is NOT covered by it
  (probe). Its test module is `handwritten_schema_tests` (~:2064-2141). xtask's
  `jsonschema` dep exists solely for that validator (probe: single call site).
- Feature patterns: camel-dsl = `schemars { optional = true }` +
  `schema = ["dep:schemars", ...]` (normal builds skip schemars); camel-api keeps
  schemars non-optional with an empty marker feature. camel-dsl is the pattern to copy.
- Canon: `openspec/specs/jms/spec.md` "JMS pool health settings have explicit defaults
  and validation" requires a scoped schema at that path + executable agreement checks +
  permits other properties + states runtime validation covers the rest. It does NOT
  mandate provenance → the generated artifact satisfies it unchanged (see Spec impact).

## schemars 1.2.3 behavioral probe (run in design, scratch crate /home/shared/tmp/schema-probe)

1. `#[serde(default = "fn")]` IS auto-emitted as `"default"` (no `#[schemars(default)]`
   needed); `#[serde(default)]` emits `"default": "reuse"` once the enum derives
   `Serialize`. → defaults stay single-sourced on serde attributes.
2. Bare u64 emits `"minimum": 0` and NO `maximum`. Explicit bounds required:
   `#[schemars(range(min = 1, max = 18446744073709551615u64))]` (timeout),
   `range(min = 1, max = 4294967295u32)` (threshold), `range(min = 1)` (interval).
   UN-TYPED literals in `range(...)` fail to compile ("literal out of range for i32")
   — typed suffixes are mandatory.
3. Referenced enum emits `$ref` + `$defs`; `#[schemars(inline)]` ON THE ENUM TYPE
   inlines `{"type":"string","enum":["reuse","skip"]}` and drops `$defs`. Field-level
   `inline` does not exist in schemars 1.2.3 (compile error probe).
4. No `required` array when every field has a serde default. Root emits
   `$schema` (2020-12) + struct-name `title`. No `$id`, no root `description`, no
   `additionalProperties`. Key order is deterministic (serde_json Map).
5. `"format": "uint64"|"uint32"` annotations appear; JSON-Schema annotation-only for the
   `jsonschema` validator used by the tests → harmless, kept (not stripped).

## Approach

1. **Scoped view struct over derive-on-`JmsPoolConfig`.** Deriving on the full pool
   config would emit 12 properties + `$defs` for nested types and would need
   post-filtering to keep the four-property scope. A dedicated
   `JmsPoolHealthConfig` view (four fields, same serde default fns, doc comments copied
   verbatim from the published descriptions) emits exactly the published fragment — the
   minimal faithful shape.
2. **camel-component-jms `schema` feature** (camel-dsl pattern): `schemars = { workspace
   = true, optional = true }`, `schema = ["dep:schemars"]`. View struct +
   `HealthBrokerProbeMode` derives are `#[cfg(feature = "schema")]` /
   `#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]`;
   `#[cfg_attr(feature = "schema", schemars(inline))]` on the enum. The enum also gains
   unconditional `serde::Serialize` (required by schemars default emission, additive).
   `lib.rs` re-exports `JmsPoolHealthConfig` under the feature.
3. **xtask generator + documented overlay.** New pure fn
   `generate_jms_pool_health_schema_content()`: `schema_for!` the view struct →
   `serde_json::Value` → overlay that PINS the published metadata — `$id`, root `title`
   and root `description` exactly as published today, plus `additionalProperties: true`
   (probe 4: the schemars root carries only `$schema` + struct-name title, so the
   overlay restores the published artifact's metadata; it does not change schema
   semantics) → `to_string_pretty`. Registered in `run_schema_generation`'s
   artifact list (write + byte-compare paths) — no other artifact changes.
4. **Published-parity pin (one-time acceptance check, durable).** `cargo xtask schema
   --check` proves reproducibility, not compatibility. The jms drift test file gains a
   seventh test, `generated_schema_matches_published_baseline`: the pre-change
   hand-authored JSON is embedded as a const fixture; both the fixture and the current
   generated file are parsed to `serde_json::Value` (order-insensitive comparison);
   the generated side has exactly its three new `format` annotations removed
   (`properties.health_timeout_ms.format`, `properties.health_failure_threshold.format`,
   `properties.health_check_interval_ms.format` — the enum property has none); assert
   remaining equality. serde_json compares integers exactly (u64::MAX round-trips), so
   a rounded maximum cannot pass. The six existing assertions stay untouched.
5. **Feature wiring (explicit).** `scripts/xtask/Cargo.toml` gains
   `camel-component-jms = { path = "../../crates/components/camel-jms",
   features = ["schema"] }`; `Cargo.lock` is refreshed. Standalone
   `cargo build -p camel-component-jms` does NOT enable `schema` — and note camel-api
   already puts `schemars` transitively on every JMS build, so the win is "no new
   direct non-optional dependency", not "no schemars". Root default-member and
   workspace builds include xtask, so feature unification may enable it there —
   accepted and verified, not a defect. Verification matrix: default JMS build +
   tests (`cargo test -p camel-component-jms`), schema-enabled JMS tests
   (`cargo test -p camel-component-jms --features schema`), schema-enabled JMS clippy
   (the registered workspace Clippy gate runs `--all-features --all-targets`, which
   covers it), schema-enabled compile path via `cargo test -p xtask` +
   `cargo xtask schema --check`, workspace fmt, `cargo xtask lint-publish-cycles`.
   No reverse dependency: camel-component-jms does not depend on xtask.
6. **Retire hand-authored drift checks.** Delete `validate_handwritten_schemas`,
   `validate_jms_pool_health_schema`, `handwritten_schema_tests`, both handwritten
   error paths in the `--check` branch, and xtask's production `jsonschema` dependency
   (probe: no remaining call site). JMS keeps its own test-only `jsonschema` dev-dep.
   Update the jms drift test's module doc: schema is generated by `cargo xtask schema`
   from `JmsPoolHealthConfig`; the six existing assertions unchanged.
7. **Regenerate** `schemas/jms-pool-health-config.json`; `cargo xtask schema --check`
   green. `schemas/README.md` untouched (it never mentions the jms file; the
   `llm-generic-provider` "hand-maintained" note stays true).

## Affected crates

- `camel-component-jms`: view struct, feature, derives, lib re-export, test doc,
  seventh parity-pin test.
- `xtask` (publish = false): generator fn + artifact registration, drift-check
  retirement, `jsonschema` dep removal, new
  `camel-component-jms { features = ["schema"] }` dependency + `Cargo.lock` refresh.
- `schemas/jms-pool-health-config.json`: regenerated (content-equivalent, reordered).

## Architecture boundaries

Config-plane only (component config + build tooling). No runtime, DSL, bridge, or
data-plane change; the health runtime contract is re-pinned, not altered.

## Spec impact

`skip_specs: true`. The jms canon requirement ("scoped JSON Schema at
`schemas/jms-pool-health-config.json` ... executable checks for agreement ... permit
other pool properties") is satisfied unchanged — provenance (hand-authored vs generated)
is not normative in the spec. No delta requirement/scenario added or modified.

## Alternatives considered

- Derive on `JmsPoolConfig` + filter: rejected (12-property artifact, nested `$defs`,
  post-filter transform is larger than the view struct).
- Keep hand-authored file: rejected (bd rc-ljw1a durable fix; drift undetectable until
  edit).
- Test-side `$ref` resolution instead of `#[schemars(inline)]`: rejected (mutates the
  published inline-enum contract; type-level inline is native and probe-verified).
- `#[schemars(extend(("additionalProperties" = true)))]`: rejected (obscure; the overlay
  also must set `$id`/title/description anyway, so one documented transform wins).
