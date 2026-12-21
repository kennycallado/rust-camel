# Tasks: jms-pool-health-schema-gen

Single-phase change (design.md has no `## Phases` section). Work inside the
mission worktree (`/home/shared/rust-camel-worktrees/jms-pool-health-schema-gen`);
set `CARGO_TARGET_DIR=/home/shared/tmp/jms-pool-health-schema-gen/target` and
`TMPDIR=/home/shared/tmp` for every cargo command; wrap in `nix develop -c ...`
only if `$IN_NIX_SHELL` is unset (the mission session runs with it set).

## camel-component-jms

### Task 1.1: Add `schema` feature, schema view struct, and derives

**Files:**
- `crates/components/camel-jms/Cargo.toml` (modified)
- `crates/components/camel-jms/src/config.rs` (modified)
- `crates/components/camel-jms/src/lib.rs` (modified)
- `Cargo.lock` (modified — refreshed by the cargo commands in step 6; each
  task owns its own lockfile changes)

**Steps:**
1. In `crates/components/camel-jms/Cargo.toml` `[dependencies]`, add
   `schemars = { workspace = true, optional = true }` (below the existing
   `camel-otel` optional line). In `[features]`, add `schema = ["dep:schemars"]`
   next to the existing `otel` feature. Do NOT add schemars to
   `[dev-dependencies]` and do NOT change any other dependency.
2. In `crates/components/camel-jms/src/config.rs`, change the
   `HealthBrokerProbeMode` derive list (currently
   `#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]` at ~line
   1274) to also derive `serde::Serialize`, and add the cfg-gated schemars
   attributes directly below the existing `#[serde(rename_all = "lowercase")]`
   line:
   ```rust
   #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
   #[cfg_attr(feature = "schema", schemars(inline))]
   ```
   The enum's existing variants, `Default` impl, and `as_env_str` stay untouched.
3. In `crates/components/camel-jms/src/config.rs`, insert this view struct
   immediately BEFORE the `JmsPoolConfig` struct definition (after the
   `HealthBrokerProbeMode` impls) — note the struct itself is
   `#[cfg(feature = "schema")]` so default builds never expose
   `config::JmsPoolHealthConfig` (`config` is a public module):
   ```rust
   /// Schema-generation view of the four JMS pool health fields
   /// (`feature = "schema"` only).
   ///
   /// Scoped-fragment source for `schemas/jms-pool-health-config.json`:
   /// `cargo xtask schema` derives the JSON Schema from this type. Field doc
   /// comments are the published property descriptions; the serde defaults
   /// are the same functions `JmsPoolConfig` uses, so schema defaults stay
   /// single-sourced with runtime defaults.
   #[cfg(feature = "schema")]
   #[derive(Debug, Clone, serde::Deserialize)]
   #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
   pub struct JmsPoolHealthConfig {
       /// Liveness deadline for one JMS health RPC, in milliseconds, stored as a u64.
       #[serde(default = "default_health_timeout_ms")]
       #[cfg_attr(feature = "schema", schemars(range(min = 1, max = 18446744073709551615u64)))]
       pub health_timeout_ms: u64,

       /// Consecutive failed liveness probes required before the bridge restarts, stored as a u32.
       #[serde(default = "default_health_failure_threshold")]
       #[cfg_attr(feature = "schema", schemars(range(min = 1, max = 4294967295u32)))]
       pub health_failure_threshold: u32,

       /// Broker diagnostic strategy for health checks: reuse one provider probe path or skip broker I/O.
       #[serde(default)]
       pub health_broker_probe_mode: HealthBrokerProbeMode,

       /// Delay between health liveness probes, in milliseconds, stored as a u64.
       #[serde(default = "default_health_check_interval_ms")]
       #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
       pub health_check_interval_ms: u64,
   }
   ```
   The range bounds MUST keep their typed numeric suffixes (`u64` / `u32`) —
   untyped literals fail to compile ("literal out of range for `i32`").
4. In `crates/components/camel-jms/src/lib.rs`, add below the existing
   `pub use config::{ ... };` block (after line 38):
   ```rust
   #[cfg(feature = "schema")]
   pub use config::JmsPoolHealthConfig;
   ```
5. In `crates/components/camel-jms/src/config.rs` `#[cfg(test)] mod tests`,
   add this test (anywhere inside the module, e.g. after
   `health_settings_default_to_3000_3_and_reuse`):
   ```rust
   /// The schema view shares the runtime default functions, so a
   /// default-deserialized view must agree with the pool config defaults.
   #[cfg(feature = "schema")]
   #[test]
   fn schema_view_defaults_agree_with_pool_config() {
       let view: JmsPoolHealthConfig = serde_json::from_str("{}").expect("empty view deserializes");
       let pool = JmsPoolConfig::default();
       assert_eq!(view.health_timeout_ms, pool.health_timeout_ms);
       assert_eq!(view.health_failure_threshold, pool.health_failure_threshold);
       assert_eq!(view.health_broker_probe_mode, pool.health_broker_probe_mode);
       assert_eq!(view.health_check_interval_ms, pool.health_check_interval_ms);
   }
   ```
   (`serde_json` is already a main dependency of the crate.)
6. Run with the mission env:
   `CARGO_TARGET_DIR=/home/shared/tmp/jms-pool-health-schema-gen/target cargo test -p camel-component-jms`
   and
   `CARGO_TARGET_DIR=/home/shared/tmp/jms-pool-health-schema-gen/target cargo test -p camel-component-jms --features schema`.
   Both green.
**Tests:**
- `schema_view_defaults_agree_with_pool_config`: setup — view struct with
  serde default fns exists, feature `schema` enabled → action — deserialize
  `JmsPoolHealthConfig` from `"{}"` and construct `JmsPoolConfig::default()`
  → assert — all four field values equal pairwise (3000 / 3 / Reuse / 5000).
  Command: `cargo test -p camel-component-jms --features schema schema_view_defaults_agree_with_pool_config`.
  Expected: passes after step 5; fails to compile before the struct exists.
- Existing suite regression: `cargo test -p camel-component-jms` (no feature)
  and `cargo test -p camel-component-jms --features schema` both pass; the
  default-feature test count is UNCHANGED (no assertion edits), and the
  `--features schema` run gains exactly one new test
  (`schema_view_defaults_agree_with_pool_config`) on top of the unchanged set.

**Acceptance:**
- `cargo build -p camel-component-jms` (default features) exits 0.
- `cargo test -p camel-component-jms` and `cargo test -p camel-component-jms
  --features schema` exit 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-jms --all-targets -- -D warnings` exits 0.
- `grep -n 'schemars = { workspace = true, optional = true }'
  crates/components/camel-jms/Cargo.toml` matches exactly once; `schema =
  ["dep:schemars"]` present in `[features]`.

- [x] 1.1

### Task 1.2: Published-baseline parity pin + provenance doc update

**Files:**
- `crates/components/camel-jms/tests/jms_pool_health_schema.rs` (modified)

**Steps:**
1. Update the module doc comment (lines 1-5): keep the first sentence
   ("Executable contract between `schemas/jms-pool-health-config.json` and the
   four health fields of [`JmsPoolConfig`].") and replace the hand-authored
   paragraph with:
   ```
   //! The schema is GENERATED from Rust: `cargo xtask schema` emits it from
   //! the `schema`-feature view type `JmsPoolHealthConfig`
   //! (`crates/components/camel-jms/src/config.rs`). The tests below pin the
   //! published fragment semantics: four health properties, bounds, defaults,
   //! enum, and rejection behavior — the runtime contract does not change.
   ```
2. Add below the existing `object_with` helper (before the first `#[test]`):
   ```rust
   /// The published pre-generation fragment (worktree base f36193388).
   /// Generated output must equal this, modulo the three schemars `format`
   /// annotations the generator legitimately adds.
   const PUBLISHED_BASELINE: &str = r#"{
   "$schema": "https://json-schema.org/draft/2020-12/schema",
   "$id": "https://raw.githubusercontent.com/kennycallado/rust-camel/main/schemas/jms-pool-health-config.json",
   "title": "JMS pool health configuration (scoped fragment)",
   "description": "Scoped fragment for the four JMS pool health fields. This is not a complete JMS pool validator: it defines only health_timeout_ms, health_failure_threshold, health_broker_probe_mode, and health_check_interval_ms. Every other pool property (brokers, max_bridges, start/reconnect timings, cache directory, retry policy) keeps its runtime validation in JmsPoolConfig::validate(), and additional properties are permitted here by design.",
   "type": "object",
   "properties": {
     "health_timeout_ms": {
       "type": "integer",
       "minimum": 1,
       "maximum": 18446744073709551615,
       "default": 3000,
       "description": "Liveness deadline for one JMS health RPC, in milliseconds, stored as a u64."
     },
     "health_failure_threshold": {
       "type": "integer",
       "minimum": 1,
       "maximum": 4294967295,
       "default": 3,
       "description": "Consecutive failed liveness probes required before the bridge restarts, stored as a u32."
     },
     "health_broker_probe_mode": {
       "type": "string",
       "enum": ["reuse", "skip"],
       "default": "reuse",
       "description": "Broker diagnostic strategy for health checks: reuse one provider probe path or skip broker I/O."
     },
     "health_check_interval_ms": {
       "type": "integer",
       "minimum": 1,
       "default": 5000,
       "description": "Delay between health liveness probes, in milliseconds, stored as a u64."
     }
   },
   "additionalProperties": true
   }"#;
   ```
   Verify byte-fidelity before committing:
   `git show f36193388:schemas/jms-pool-health-config.json > /tmp/baseline.json`
   and diff against the const content (whitespace differences between the
   const and the original file are fine — the comparison parses JSON — but
   every VALUE must match exactly; check with a quick python3
   `json.load` equality against the file at `f36193388`).
3. Add this test after `schema_defaults_minimums_enum_and_runtime_agree`:
   ```rust
   /// `cargo xtask schema --check` proves reproducibility, not compatibility.
   /// This pins compatibility with the published pre-generation fragment:
   /// parsed-JSON equality after removing ONLY the three `format` annotations
   /// the schemars generator adds. Catches changes to $schema, $id, title,
   /// descriptions, required, enum order, and bounds.
   #[test]
   fn generated_schema_matches_published_baseline() {
       let expected: Value = serde_json::from_str(PUBLISHED_BASELINE)
           .expect("embedded baseline must parse");
       let mut actual = load_schema();

       // The only permitted additions are these three format annotations.
       let allowed_formats = [
           ("health_timeout_ms", "uint64"),
           ("health_failure_threshold", "uint32"),
           ("health_check_interval_ms", "uint64"),
       ];
       let props = actual["properties"].as_object_mut().expect("properties object");
       for (name, format) in allowed_formats {
           match props.get_mut(name).and_then(|p| p.as_object_mut()) {
               Some(p) => {
                   if let Some(found) = p.remove("format") {
                       assert_eq!(
                           found,
                           serde_json::Value::String(format.to_string()),
                           "`{name}` may only carry the format annotation `{format}`"
                       );
                   }
               }
               None => panic!("property `{name}` missing from generated schema"),
           }
       }
       // No other property may carry a format annotation.
       for (name, prop) in props.iter() {
           assert!(
               prop.get("format").is_none(),
               "unexpected `format` annotation on `{name}`"
           );
       }

       assert_eq!(actual, expected, "generated schema drifted from the published baseline");
   }
   ```
4. Run: `CARGO_TARGET_DIR=/home/shared/tmp/jms-pool-health-schema-gen/target cargo test -p camel-component-jms --test jms_pool_health_schema`
   — 7 tests pass (6 pre-existing + the new pin; the file on disk is still the
   hand-authored one at this point, which contains no `format` keys, so the
   new test passes vacuously-but-truthfully until Task 2.1 regenerates).
5. Negative control (prove the pin is not vacuous): temporarily mutate a
   COPY of the check — e.g. run the test once with the on-disk schema file
   temporarily edited (change `"default": 3000` to `"default": 3001` in
   `schemas/jms-pool-health-config.json`), confirm
   `generated_schema_matches_published_baseline` FAILS, then restore the file
   byte-for-byte (`git checkout -- schemas/jms-pool-health-config.json`) and
   confirm all 7 tests are green again. This is the red-then-green run the
   dispatch contract requires — the file is still the published hand-authored
   one before Task 2.1, so `git checkout` restores it exactly.

**Tests:**
- `generated_schema_matches_published_baseline`: setup — the schema file at
  `schemas/jms-pool-health-config.json` and the embedded
  `PUBLISHED_BASELINE` const → action — parse both to `Value`, remove the
  `format` key from the three allowed properties (asserting its exact value
  when present), assert no other property carries `format` → assert —
  deep equality with the baseline. Command:
  `cargo test -p camel-component-jms --test jms_pool_health_schema`.
  Expected: passes both before (hand-authored file) and after (generated
  file) Task 2.1; would fail on any contract drift ($id, descriptions,
  bounds, defaults, enum, required, unexpected format).

**Acceptance:**
- `cargo test -p camel-component-jms --test jms_pool_health_schema` exits 0
  with 7 passing tests.
- `grep -c "hand-authored" crates/components/camel-jms/tests/jms_pool_health_schema.rs`
  prints `0` (grep exits 1 on no match — that exit status is the expected
  pass, not a failure).
- `cargo fmt --check --all` exits 0.

- [x] 1.2

## xtask

### Task 2.1: Generate the jms pool-health schema in run_schema_generation

**Files:**
- `scripts/xtask/Cargo.toml` (modified)
- `scripts/xtask/src/main.rs` (modified)
- `schemas/jms-pool-health-config.json` (modified — regenerated)
- `Cargo.lock` (modified — refreshed)

**Steps:**
1. In `scripts/xtask/Cargo.toml` `[dependencies]`, next to the existing
   `camel-api` / `camel-dsl` path dependencies, add:
   `camel-component-jms = { path = "../../crates/components/camel-jms", features = ["schema"] }`.
2. In `scripts/xtask/src/main.rs`, add this pure content function next to
   `generate_component_metadata_schema` (~line 2289):
   ```rust
   fn generate_jms_pool_health_schema_content() -> Result<String, String> {
       let schema = schemars::schema_for!(camel_component_jms::JmsPoolHealthConfig);
       let mut value =
           serde_json::to_value(&schema).map_err(|e| format!("serialize jms pool health: {e}"))?;
       let object = value
           .as_object_mut()
           .ok_or_else(|| "jms pool health schema is not a JSON object".to_string())?;
       // Overlay replaces whatever root title/description schemars emits
       // (struct-name title, doc-comment description) with the PUBLISHED
       // metadata. Values must stay byte-identical to the published
       // baseline.
       object.insert(
           "$id".to_string(),
           serde_json::json!(
               "https://raw.githubusercontent.com/kennycallado/rust-camel/main/schemas/jms-pool-health-config.json"
           ),
       );
       object.insert(
           "title".to_string(),
           serde_json::json!("JMS pool health configuration (scoped fragment)"),
       );
       object.insert(
           "description".to_string(),
           serde_json::json!(
               "Scoped fragment for the four JMS pool health fields. This is not a complete JMS pool validator: it defines only health_timeout_ms, health_failure_threshold, health_broker_probe_mode, and health_check_interval_ms. Every other pool property (brokers, max_bridges, start/reconnect timings, cache directory, retry policy) keeps its runtime validation in JmsPoolConfig::validate(), and additional properties are permitted here by design."
           ),
       );
       object.insert("additionalProperties".to_string(), serde_json::Value::Bool(true));
       serde_json::to_string_pretty(&value)
           .map_err(|e| format!("serialize jms pool health pretty: {e}"))
   }
   ```
3. In `run_schema_generation` (~line 2152), add to the pure-content block:
   `let jms_pool_health_schema = generate_jms_pool_health_schema_content()?;`
   and add to the `schema_artifacts` vec:
   `(schemas_dir.join("jms-pool-health-config.json"), jms_pool_health_schema),`
   (after the component-metadata entry). Leave every other artifact, the TS
   export, the lint-schema sync, and the check/write branches untouched —
   the handwritten validation block is retired in Task 2.2, not here.
4. Add a test module in `scripts/xtask/src/main.rs` (next to the existing
   `#[cfg(test)] mod handwritten_schema_tests`, which still exists at this
   point):
   ```rust
   #[cfg(test)]
   mod jms_pool_health_schema_tests {
       use super::*;

       #[test]
       fn generated_content_pins_published_fragment() {
           let raw = generate_jms_pool_health_schema_content().expect("content generates");
           let schema: serde_json::Value =
               serde_json::from_str(&raw).expect("generated content parses");
           let mut names: Vec<&str> = schema["properties"]
               .as_object()
               .expect("properties object")
               .keys()
               .map(String::as_str)
               .collect();
           names.sort_unstable();
           assert_eq!(
               names,
               vec![
                   "health_broker_probe_mode",
                   "health_check_interval_ms",
                   "health_failure_threshold",
                   "health_timeout_ms",
               ]
           );
           assert_eq!(schema["additionalProperties"], serde_json::Value::Bool(true));
           assert_eq!(schema["$schema"], "https://json-schema.org/draft/2020-12/schema");
           assert_eq!(
               schema["$id"],
               "https://raw.githubusercontent.com/kennycallado/rust-camel/main/schemas/jms-pool-health-config.json"
           );
           assert_eq!(schema["properties"]["health_timeout_ms"]["minimum"], 1);
           assert_eq!(schema["properties"]["health_timeout_ms"]["maximum"], 18446744073709551615u64);
           assert_eq!(schema["properties"]["health_timeout_ms"]["default"], 3000);
           assert_eq!(schema["properties"]["health_failure_threshold"]["minimum"], 1);
           assert_eq!(schema["properties"]["health_failure_threshold"]["maximum"], 4294967295u64);
           assert_eq!(schema["properties"]["health_failure_threshold"]["default"], 3);
           assert_eq!(schema["properties"]["health_check_interval_ms"]["minimum"], 1);
           assert!(schema["properties"]["health_check_interval_ms"].get("maximum").is_none());
           assert_eq!(schema["properties"]["health_check_interval_ms"]["default"], 5000);
           assert_eq!(
               schema["properties"]["health_broker_probe_mode"]["enum"],
               serde_json::json!(["reuse", "skip"])
           );
           assert_eq!(schema["properties"]["health_broker_probe_mode"]["default"], "reuse");
           assert!(schema.get("required").is_none(), "scoped fragment has no required array");
       }
   }
   ```
5. Regenerate (write mode) with the mission env:
   `CARGO_TARGET_DIR=/home/shared/tmp/jms-pool-health-schema-gen/target TMPDIR=/home/shared/tmp cargo run -p xtask schema`
   (run from the worktree root) — this refreshes `Cargo.lock` and rewrites all
   artifacts. Then run `git status --porcelain schemas/ Cargo.lock crates/camel-lint/`
   from the worktree root. Expected: `Cargo.lock` IS expected to change (new
   camel-component-jms dependency from step 1). Among `schemas/` artifacts,
   ONLY `schemas/jms-pool-health-config.json` may differ — canonical-route-spec,
   component-metadata, dsl/route-schema, and the ts/ files must be
   byte-identical — and `crates/camel-lint/schema/route-schema.json` must be
   byte-identical too (xtask rewrites it outside `schemas/`). If any OTHER
   artifact differs, STOP and report: the generator base is not reproducible
   in this worktree.
6. Run the check mode:
   `CARGO_TARGET_DIR=/home/shared/tmp/jms-pool-health-schema-gen/target TMPDIR=/home/shared/tmp cargo run -p xtask schema --check`
   — exit 0. The handwritten jms validation still runs at this point (Task
   2.2 retires it) and must pass against the regenerated file.

**Tests:**
- `generated_content_pins_published_fragment`: setup — view struct +
  generator fn exist → action — call
  `generate_jms_pool_health_schema_content()`, parse → assert — exactly four
  health property names, additionalProperties true, $schema/$id values,
  minimum/maximum/default per field, interval has no maximum, inline enum
  ["reuse","skip"], no required array. Command:
  `cargo test -p xtask generated_content_pins_published_fragment`.
  Expected: passes after step 4; compile error before.
- Parity pin from Task 1.2 re-run after regeneration:
  `cargo test -p camel-component-jms --test jms_pool_health_schema` —
  `generated_schema_matches_published_baseline` must still pass against the
  REGENERATED file (this is the compatibility proof, not just
  reproducibility).

**Acceptance:**
- `cargo test -p xtask` exits 0.
- `cargo test -p camel-component-jms --test jms_pool_health_schema` exits 0
  against the regenerated file.
- `cargo xtask schema --check` exits 0.
- `git status --porcelain schemas/` shows only
  `schemas/jms-pool-health-config.json` modified.
- `cargo fmt --check --all` exits 0;
  `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.

- [x] 2.1

### Task 2.2: Retire the hand-authored drift checks and xtask jsonschema dep

**Files:**
- `scripts/xtask/src/main.rs` (modified)
- `scripts/xtask/Cargo.toml` (modified)
- `Cargo.lock` (modified — refreshed)

**Steps:**
1. In `scripts/xtask/src/main.rs`, delete:
   - `fn validate_handwritten_schemas` (~lines 1971-1977) including its doc
     comment;
   - `fn validate_jms_pool_health_schema` (~lines 1979-2062);
   - `#[cfg(test)] mod handwritten_schema_tests` (~lines 2064-2141).
2. In `run_schema_generation`'s `check` branch, remove the handwritten
   validation entirely: the `let handwritten = validate_handwritten_schemas(&workspace_root);`
   binding (~line 2215), the `if let Err(err) = &handwritten` append inside
   the drift message (~lines 2224-2226), and the trailing
   `if let Err(err) = handwritten { return Err(...); }` block (~lines
   2229-2231). Because the `message.push_str` call was the only mutation,
   ALSO demote `let mut message` to `let message` and delete the stale
   comment above the binding (`// Hand-authored schemas have no generator to
   diff against, so compile and execute them instead of trusting a
   parse-only check.`) — otherwise the branch fails
   `clippy -p xtask --all-targets -- -D warnings` with `unused_mut`. The
   `--check` branch then reduces to: collect drift (JSON artifacts + TS +
   lint-schema compare) and either return the drift error or print
   `OK: all schemas and TS types match.`. Update the drift error
   message if it references handwritten schemas (it must no longer).
3. Grep first to confirm no other users:
   `grep -n "jsonschema\|validate_handwritten\|validate_jms_pool" scripts/xtask/src/main.rs`
   — after steps 1-2 this must print NOTHING (grep exit status 1 = expected
   pass).
4. In `scripts/xtask/Cargo.toml` `[dependencies]`, delete the `jsonschema = { workspace = true }`
   line AND its two comment lines (`# Production `xtask schema --check` path
   compiles and executes the` / `# hand-authored health schema; not test-only.`).
5. Refresh `Cargo.lock`: run
   `CARGO_TARGET_DIR=/home/shared/tmp/jms-pool-health-schema-gen/target cargo check -p xtask`
   — a manifest dependency change makes cargo rewrite `Cargo.lock` during the
   check. Do NOT use `cargo update -p xtask --precise ...` (meaningless for a
   workspace member). Verify `grep -c "jsonschema" scripts/xtask/Cargo.toml`
   prints `0` (exit status 1 = expected pass). Note: xtask is
   `publish = false`; removing the dep does not affect the workspace graph
   beyond xtask itself.
6. Byte-stability proof (NOT a git-status check — Task 2.1 already modified
   the schema file, so the working tree is dirty by design): snapshot the
   current bytes, regenerate, and compare:
   ```bash
   cp schemas/jms-pool-health-config.json /tmp/jms-schema-before.json
   cp crates/camel-lint/schema/route-schema.json /tmp/lint-schema-before.json
   CARGO_TARGET_DIR=/home/shared/tmp/jms-pool-health-schema-gen/target TMPDIR=/home/shared/tmp cargo run -p xtask schema
   cmp /tmp/jms-schema-before.json schemas/jms-pool-health-config.json   # identical
   cmp /tmp/lint-schema-before.json crates/camel-lint/schema/route-schema.json  # identical
   ```
   Both `cmp` calls must report no difference (regeneration is byte-stable
   after the retirement; no drift introduced by removing the handwritten
   validation). Then run the check mode:
   `CARGO_TARGET_DIR=/home/shared/tmp/jms-pool-health-schema-gen/target TMPDIR=/home/shared/tmp cargo run -p xtask schema --check`
   — exit 0, message `OK: all schemas and TS types match.`

**Tests:**
- `cargo test -p xtask`: the whole suite passes with
  `handwritten_schema_tests` deleted — no dangling references; the new
  `jms_pool_health_schema_tests::generated_content_pins_published_fragment`
  still passes. Command: `cargo test -p xtask`. Expected: 0 failed.
- Negative-space check (executable): `grep -n "jsonschema" scripts/xtask/Cargo.toml`
  prints nothing (exit 1 = expected pass); `grep -n "validate_handwritten\|validate_jms_pool" scripts/xtask/src/main.rs`
  prints nothing (exit 1 = expected pass).

**Acceptance:**
- `cargo test -p xtask` exits 0.
- `cargo xtask schema --check` exits 0.
- `cargo fmt --check --all` exits 0;
  `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-publish-cycles` exits 0 (xtask gained a
  camel-component-jms dep in Task 2.1; xtask is publish = false, so no cycle
  is possible — run to prove it).
- `openspec validate jms-pool-health-schema-gen --type change --json` exits 0
  (final artifact-integrity check for the proposal AC).

- [x] 2.2
