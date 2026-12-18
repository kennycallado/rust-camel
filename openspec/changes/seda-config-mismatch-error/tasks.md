# Tasks: seda-config-mismatch-error

Single phase (no phase grouping — one coherent slice per design.md).

## camel-component-seda

### Task 1.1: Safe URI rendering, origin URI state, canonical conflict detail

**Files:**
- `crates/components/camel-component-seda/src/lib.rs` (modified)

**Steps:**
1. Add `const KNOWN_URI_PARAMS: [&str; 8]` at module scope near `SedaUriConfig`, holding exactly: `"size"`, `"concurrentConsumers"`, `"multipleConsumers"`, `"blockWhenFull"`, `"discardIfNoConsumers"`, `"timeout"`, `"waitForTaskToComplete"`, `"exchangePattern"`.
2. Add `use camel_component_api::raw_query_pairs;` to the existing `camel_component_api` import block (line ~46 already imports `parse_uri` from there — extend that `use`, one module per `use` statement per ADR-0091).
3. Add `fn safe_uri_render(uri: &str) -> String` next to `SedaConfig::from_uri`: take the substring before the first `'?'` as base; if there is no `'?'`, return `uri.to_string()` unchanged. Otherwise call `raw_query_pairs(query)` (RAW-boundary-aware, percent-decoded keys — it returns `Result<Vec<(String, &str)>, CamelError>`; on `Err` fall back to the bare base with no pairs), keep pairs whose decoded key is in `KNOWN_URI_PARAMS` preserving pair order, and rebuild `format!("{}?{}", base, kept.join("&"))`; if no pair is kept, return the bare base. Document the doc-comment: recognized values are parser-validated numerics/bools/enums, so nothing unsafe can reach the detail; URI acceptance is unchanged.
4. Add field `origin_uri: String` to `struct SedaEndpointState` (after `config`). Change `fn new(config: &SedaConfig)` to `fn new(config: &SedaConfig, origin_uri: &str)` storing `origin_uri: safe_uri_render(origin_uri)` (plain synchronous call). Update the in-crate test constructors (6 call sites around lines 3457, 3523, 3625, 3673, 3707, 4015) passing the same URI string their `SedaConfig::from_uri` call uses.
5. Change `fn is_compatible_with(&self, other: &SedaConfig) -> Result<(), String>` to `fn is_compatible_with(&self, other: &SedaConfig) -> Vec<String>`: build and return the same four diff fragments (`size: {} vs {}`, `multipleConsumers: {} vs {}`, `exchangePattern: {:?} vs {:?}`, `concurrentConsumers: {} vs {}`) in the existing field order; no formatting of the endpoint name or prefix inside this fn.
6. Change `fn get_or_create_state(&self, config: &SedaConfig)` to `fn get_or_create_state(&self, config: &SedaConfig, uri: &str)`: on the existing-state path call `existing.config.is_compatible_with(config)`; if the returned `Vec<String>` is empty return `Ok(Arc::clone(existing))` unchanged; otherwise assemble `let detail = format!("endpoint '{}' already exists with different config: '{}' (existing) vs '{}' (requested): {}", config.name, existing.origin_uri, safe_uri_render(uri), diffs.join(", "));` and return `Err(endpoint_config_conflict_rejection(detail))`. On the create path store `SedaEndpointState::new(config, uri)`.
7. Update the single caller in `Component::create_endpoint` (line ~883) to `self.get_or_create_state(&config, uri)`. `endpoint_config_conflict_rejection` itself is NOT changed (typed marker `TerminalConfigError::EndpointConfigConflict` unchanged).
8. Run `cargo fmt -p camel-component-seda`, then `cargo clippy -p camel-component-seda --all-targets -- -D warnings`, then `cargo test -p camel-component-seda --lib` — fix compile fallout in the test call sites only (test design updates belong to Task 1.2; `config_conflict_detail_byte_identical` WILL fail here — that is expected, Task 1.2 re-pins it; every other test must pass, including `test_seda_config_mismatch` whose loose `contains("size")` assertion survives the enriched detail — do NOT touch it in this task).

**Tests:**
- (no new tests in this task — existing suite must compile; `config_conflict_detail_byte_identical` is allowed to fail until Task 1.2 re-pins it)

**Acceptance:**
- `cargo clippy -p camel-component-seda --all-targets -- -D warnings` exits 0
- `cargo test -p camel-component-seda --lib` — every test passes EXCEPT `config_conflict_detail_byte_identical` which Task 1.2 re-pins (`test_seda_config_mismatch` may pass either way; it must not be modified in this task)
- `cargo fmt --check -p camel-component-seda` exits 0
- no new `unwrap()` outside `#[cfg(test)]` (`cargo xtask lint-unwrap` stays green)

- [x] 1.1

### Task 1.2: Re-pin and extend component-level conflict tests

**Files:**
- `crates/components/camel-component-seda/src/lib.rs` (modified — `#[cfg(test)]` module only)

**Steps:**
1. In `config_conflict_detail_byte_identical` (line ~3344) replace the exact-equality string with the new canonical detail: `endpoint 'q' already exists with different config: 'seda:q?size=10' (existing) vs 'seda:q?size=5' (requested): size: 10 vs 5` (component-level order: `size=10` registered first is existing). Keep exact equality on the detail field, not a Display substring. Update the doc-comment above it: the pin is now the canonical conflict wording naming both endpoint URIs.
2. In `foreign_config_conflict_imitation_stays_retryable` (line ~3362) update the synthetic fixture text to the same new canonical wording (the test's premise is a plain variant byte-matching the canonical wording; assertions unchanged).
3. In `test_seda_config_mismatch` (line ~2212) keep the setup (`seda:mm?size=100` then `seda:mm?size=200`), destructure `CamelError::EndpointCreationFailedWithSource(detail, _)`, and assert `detail` contains `"seda:mm?size=100"` and `"(existing)"` and `"seda:mm?size=200"` and `"(requested)"` and `"size: 100 vs 200"`.
4. Add test `config_conflict_names_every_differing_field`: register `seda:mm2?size=100`, then request `seda:mm2?size=200&multipleConsumers=true`; destructure the detail and assert it contains both `"size: 100 vs 200"` and `"multipleConsumers: false vs true"`; also assert `is_seda_terminal_config_error(&err)` is true and `is_direct_startup_race(&err)` is false.
5. Add test `config_conflict_suppresses_unrecognized_uri_material`: register `seda:q2?size=10&password=sentinel` (accepted, unknown pair ignored), request `seda:q2?size=5`; assert the detail contains `"seda:q2?size=10"` and does NOT contain `"password"` nor `"sentinel"`. Second pair in the same test: register `seda:r2?size=10&password=RAW(a&size=sentinel&z=b)`, request `seda:r2?size=5`; assert the detail contains `"seda:r2?size=10"` and does NOT contain `"sentinel"`, `"password"`, `"RAW("`, nor a phantom `"size=sentinel"` pair.
6. Add test `matching_same_name_config_shares_state`: call `create_endpoint("seda:ok1?size=10")` then `create_endpoint("seda:ok1?size=10&timeout=5000")` (a DISTINCT compatible URI — `timeout` is a producer-only option, not compared by `is_compatible_with`, so this is the compatible second registration); assert both return `Ok`; assert `comp.endpoints.lock().unwrap_or_else(|e| e.into_inner()).len() == 1` (one shared state); then request `seda:ok1?size=5` and assert the conflict detail names the FIRST registration's URI as existing — contains `seda:ok1?size=10' (existing)` — proving a compatible registration never replaces the recorded origin (distinct-URI second registration is what makes that assertion meaningful; registering the identical URI twice could not detect replacement).
7. Add unit tests for `safe_uri_render`: `safe_uri_render_plain_is_byte_identical` (`"seda:q?size=10"` maps to itself), `safe_uri_render_drops_unknown_pairs` (`"seda:q?size=10&password=sentinel"` maps to `"seda:q?size=10"`; `"seda:q?foo=1&size=3"` maps to `"seda:q?size=3"`), `safe_uri_render_keeps_raw_span_whole` (`"seda:q?password=RAW(a&size=sentinel&z=b)&size=10"` maps to `"seda:q?size=10"`), `safe_uri_render_no_query_is_identity` (`"seda:q"` maps to itself). Add `known_uri_params_match_uri_options`: collect the names from `SedaUriConfig::uri_options()` (the `#[uri_param]`-derived source of truth), sort both lists, and assert equality with sorted `KNOWN_URI_PARAMS` — a lockstep guard so a future ninth param cannot silently drift the diagnostic filter.
8. Run `cargo fmt -p camel-component-seda`, `cargo clippy -p camel-component-seda --all-targets -- -D warnings`, `cargo test -p camel-component-seda` (lib + doc tests), and `cargo xtask lint-test-sleep` (new tests must not use sleeps).

**Tests:**
- `config_conflict_detail_byte_identical`: existing test re-pinned → exact equality with the canonical string in step 1 → must pass
- `config_conflict_names_every_differing_field`: new → both diffs named + terminal classification → must pass
- `config_conflict_suppresses_unrecognized_uri_material`: new → sentinel + RAW cases suppressed → must pass
- `matching_same_name_config_shares_state`: new → equal config boots/shares state, mismatch still rejects → must pass
- `safe_uri_render_*`: new → 4 rendering contracts → must pass
- `known_uri_params_match_uri_options`: new → allow-list equals the `#[uri_param]`-derived option names → must pass

**Acceptance:**
- `cargo test -p camel-component-seda` exits 0 (all tests green)
- `cargo clippy -p camel-component-seda --all-targets -- -D warnings` exits 0
- `cargo fmt --check -p camel-component-seda` exits 0
- `cargo xtask lint-test-sleep` exits 0

- [x] 1.2

## camel-cli

### Task 2.1: Update send-seam text pins and add route-boot fixtures

**Files:**
- `crates/camel-cli/src/commands/job/startup_retry_classification_tests.rs` (modified)
- `crates/camel-cli/tests/job_one_shot_test.rs` (modified)

**Steps:**
1. In `startup_retry_classification_tests.rs` (~line 566, send-seam test): the conflicting existing state comes from the EXPLICIT component pre-creation `component.create_endpoint("seda:q?size=10")` (~lines 535-538, "Lazily pre-create the conflicting endpoint state") — `booted_seda_context()` itself registers the component on an otherwise empty context; the send then registers `seda:q?size=5&waitForTaskToComplete=Always` (existing=`seda:q?size=10`, requested=the send URI). Replace the single `rendered.contains("already exists with different config: size: 10 vs 5")` assertion with PAIRED URI+label assertions (a bare `contains(uri)` beside a separate `contains("(existing)")` would pass even with swapped labels): `rendered.contains("already exists with different config")`, `rendered.contains("seda:q?size=10' (existing)")`, `rendered.contains("seda:q?size=5&waitForTaskToComplete=Always' (requested)")`, `rendered.contains("size: 10 vs 5")`. Keep the surrounding assertions (stage prefix, elapsed bound) unchanged.
2. In `job_one_shot_test.rs` (~line 723, one-shot conflict job): route yaml `from: seda:q?size=10`, job send `to: seda:q?size=5` (send-time registration, same direction as the existing pin — note the job harness forces `waitForTaskToComplete=Always` onto the send URI, `document.rs:1099-1115`, so the requested URI in the detail carries that suffix). Replace `stderr.contains("endpoint 'q' already exists with different config: size: 10 vs 5")` with PAIRED URI+label assertions: `stderr.contains("already exists with different config")`, `stderr.contains("seda:q?size=10' (existing)")`, `stderr.contains("seda:q?size=5&waitForTaskToComplete=Always' (requested)")`, `stderr.contains("size: 10 vs 5")`. Keep exit-2, non-JSON-stdout, and elapsed assertions unchanged.
3. Add test `seda_route_boot_config_conflict_names_both_uris` in `job_one_shot_test.rs` mirroring the file's existing job-doc harness (`write_config` + `run_job` helpers in that file): the route yaml itself carries BOTH endpoints — copy the route yaml shape used by the file's existing fixtures and the two-endpoint yaml example in `docs/src/components/seda.md` (lines 44-54: a route entry with `from:` plus a `to:` step), producing a static route `from: seda:bootq?size=10` with `to: seda:bootq?size=5` inside the route definition. The job doc STILL declares `execute.send` (required by `crates/camel-cli/src/commands/job/document.rs` — a send-less doc fails at parse with `execute.send is required`): set `send.to: "seda:bootq?size=10"` so the send target base-matches the `from:` route (otherwise setup rejects it with `has no matching consumer route` before route registration). Failure stage: `add_route` compiles the `to:` endpoint first (registering `seda:bootq?size=5` as the existing state, `step_compilers`/`resolve_send`), then `ctx.start()` creates the `from:` endpoint whose registration rejects the mismatch — a startup failure, before the send phase ever runs. Run the job; assert exit code 2, stdout does NOT parse as JSON (startup failure class), stderr contains PAIRED URI+label fragments: `"seda:bootq?size=5' (existing)"`, `"seda:bootq?size=10' (requested)"`, `"already exists with different config"`, and `"size: 5 vs 10"`.
4. Add test `seda_route_matching_config_boots` in the same file, pinned to the existing BATCH self-loop timeout fixture's contract (~lines 375-436; do NOT mirror the one-shot timeout fixture — the static `to:` defaults to `InOnly` and returns after enqueue, so a one-shot run can report `Completed` instead of `Timeout`): job doc with route `from: seda:okq?size=10` and `to: seda:okq?size=10` (identical compared config — a self-feeding loop), `execute.send.to: "seda:okq?size=10"`, batch mode and timeout exactly as the mirrored batch fixture declares them. Assert the mirrored batch fixture's own contract (its timeout outcome, exit code, JSON report, elapsed bound) AND neither the stdout report nor stderr contains `"already exists with different config"` — endpoint creation passed; the residual failure is the loop timeout, exactly the spec's "residual send failure is of a different class".
5. Run the file's own lane commands: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --lib startup_retry` and `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test job_one_shot_test`, then `cargo fmt --check -p camel-cli` and `cargo clippy -p camel-cli -- -D warnings`.

**Tests:**
- send-seam classification test (updated): → renders `seda:q?size=10' (existing)` and `seda:q?size=5&waitForTaskToComplete=Always' (requested)` + `size: 10 vs 5` → must pass
- one-shot conflict job (updated): exit 2, stderr names both URIs with labels + `size: 10 vs 5` → must pass
- `seda_route_boot_config_conflict_names_both_uris` (new): startup fails, stderr names both URIs with labels + `size: 5 vs 10` → must pass
- `seda_route_matching_config_boots` (new): matching pair rides the batch self-loop timeout contract, no conflict text anywhere → must pass

**Acceptance:**
- both updated tests and both new tests pass under the lane command
- `cargo clippy -p camel-cli -- -D warnings` exits 0
- `cargo fmt --check -p camel-cli` exits 0

- [x] 2.1

## Verification

### Task 3.1: Docs disposition, spec validation, crate gates

**Files:**
- none (verification-only task)

**Steps:**
1. `grep -rn "already exists with different config" docs/` — expect zero hits, confirming no doc describes the mismatch error text today (deliverable 5: docs mention only if docs describe the error today — they do not, so no doc change; if a hit appears, STOP and report `docs-gap: <file>` instead of editing docs ad hoc).
2. `cd $WT && openspec validate seda-config-mismatch-error --type change --json` — expect `valid: true`.
3. Run the mission gate set and record exit codes: `cargo test -p camel-component-seda`, `cargo clippy -p camel-component-seda --all-targets -- -D warnings`, `cargo fmt --check --all`, `cargo xtask lint-unwrap`, `cargo xtask lint-test-sleep`, and the declared camel-cli lane `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast` (AGENTS.md `## COMPONENT LANES`).

**Tests:**
- (verification-only; the commands above are the checks)

**Acceptance:**
- grep returns no hits
- `openspec validate` JSON reports `valid: true`
- all six gate commands exit 0

- [x] 3.1
