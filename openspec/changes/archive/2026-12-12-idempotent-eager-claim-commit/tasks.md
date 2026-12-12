# Tasks: idempotent-eager-claim-commit

Single-phase change (design.md `## Phases`): one coherent slice — red probes
first, processor core, knob plumbing, docs/ADR alignment. No `## Phase N`
grouping.

## camel-processor (red probes, lifecycle, knob consumption) · camel-dsl + camel-core (knob surface) · docs/ADR

### Task 1.1: Red probes on main — MockRepo test-support extensions + five failing probes

**Files:**
- `crates/camel-processor/src/idempotent_consumer_tests.rs` (modified — test-support only; no processor source change)

**Steps:**
1. Extend `MockRepo` (test double, same file) with: `arm_reservation_gate()` (an `OpGate` that parks the NEXT `add` OR `claim` call — mechanism-agnostic reservation gate) and `arm_take_over_gate()` (gates `take_over`). CRITICAL: the existing `pass_gate` helper parks BEFORE the state mutation inside the operation's future and its receiver may be gone once the caller is aborted (L93-96, L132-138) — so an abort-then-release would land NO write and the probes would be falsely green. The reservation and take_over gates must instead drive their state mutation from a DETACHED spawned task (modeling redb `spawn_blocking` / Redis `SET NX` per design.md's window analysis): once entered, the write lands even though the aborted caller never observes the response. Do NOT reuse `pass_gate` for these gates. Additionally: `fail_claim_lost_response()` (the next `claim` returns `Err(CamelError::Io)` AND still lands the record as `Claimed(token)`), `failing_release_once()` (the next `release` returns `Err` and leaves the claim in place), `force_claim_committed(key)` (the next `claim` for that key returns `Committed`), and `expire_claim(key)` (requires the mock's `Claimed` state to carry an expiry instant — the doc comment says the mock never expires today, so extend the state shape — and sets it into the past; the forced-expiry pattern of the M1 redis conformance). Record the `ttl` argument of every `claim`/`take_over` in the op log.
2. Extend the child double (`ScriptedChild`, L390) with an `OpGate` (`arm_child_gate()`/`child_entered()`/`release_child()`) so a probe can park a delivery inside the child sub-pipeline (the child gate parks the DELIVERY future, which is the thing being aborted — plain `pass_gate` semantics are correct here).
3. Add the five red probes exactly as designed (design.md "Red-on-main probes"): no sleeps, only gate handshakes + `tokio::spawn`/`abort`; each probe is written against the step's BEHAVIOUR, never calling claim/commit itself.

**Tests:** (executable spec — name, arrange, act, assert)
- `eager_delivery_dropped_during_child_recovers_on_next_delivery`: eager segment, fresh key → spawn delivery, await child gate entry, `abort()` the task, release the child gate, deliver the same key through a clone → assert the second delivery runs the child exactly once more (recording shows the re-run), returns `Completed`, and carries NO `camel.idempotent.duplicate` property. EXPECTED RED on main: second delivery skips as a duplicate (child re-run count 0, property set).
- `eager_true_reservation_window_never_reads_as_processed`: same arrange/act as above → after the abort and gate release, assert `repo.contains(key)` is `false` (a claim abandoned mid-flight is never read as processed), then assert the next delivery re-runs the child. EXPECTED RED on main: `contains` is `true` (the eager `add` wrote a processed marker).
- `drop_during_reservation_call_does_not_wedge`: eager segment, reservation gate armed → spawn delivery, await gate entry, `abort()`, release the gate (the detached reservation write lands), deliver the same key through a clone → assert the next delivery runs the child exactly once, with no reservation-held/recovery error and no duplicate property. EXPECTED RED on main: next delivery silently skips (contains true).
- `claim_lost_response_fails_loudly_and_never_skips`: `fail_claim_lost_response()` armed → first delivery must return `Failed`; second delivery (before expiry) must return `Failed` naming the reservation-held reason with the duplicate property ABSENT and the child never run; `expire_claim(key)`; third delivery runs the child exactly once. EXPECTED RED on main: first delivery returns `Completed` (the armed claim mode never fires on main's `add` path).
- `failed_release_then_restart_does_not_skip`: `failing_remove_once()` + `failing_release_once()` armed, eager with `remove_on_failure: true` → first delivery: child fails with an `Io` error, outcome `Failed` with a `CamelError::Io` matching the child variant; construct a NEW segment sharing only the repository (fresh registry = restart); second delivery before expiry: outcome `Failed` naming the reservation-held reason, duplicate property ABSENT, child not run; `expire_claim(key)`; third delivery runs the child exactly once. EXPECTED RED on main: second delivery returns `Completed` as a duplicate (silent skip).

**Acceptance:**
- `cargo test -p camel-processor` — the five probes FAIL with the recorded texts (record verbatim for the park); every pre-existing test in the file still passes (test-support additions are inert).
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0; `cargo fmt --check` clean.
- `rg -n "sleep|Instant::now" crates/camel-processor/src/idempotent_consumer_tests.rs` shows no new sleep-based timing.

- [x] 1.1

### Task 1.2: Registry, drop guard, and TTL parse — new building blocks

**Files:**
- `crates/camel-processor/src/idempotent_consumer.rs` (modified — new types added; `run()` unchanged in this task)
- `crates/camel-processor/src/lib.rs` (modified — export `parse_reservation_ttl`)
- `crates/camel-processor/Cargo.toml` (modified — `humantime = { workspace = true }`)

**Steps:**
1. Add `AbandonedTokenRegistry { entries: HashMap<ReservationToken, Instant> }` (deadline = mark time + ttl) with an injectable now-source (constructor takes a `now: impl Fn() -> Instant` closure; production default `Instant::now`) and: `mark_abandoned(token, ttl)` (purge expired first, then insert; if still at capacity 1024, evict earliest-deadline entries until under capacity), `is_abandoned(&token) -> bool` (purge expired first, then lookup), poison recovery via `unwrap_or_else(|e| e.into_inner())`. Never hold the lock across an `.await`.
2. Add `AbandonGuard { registry: Arc<std::sync::Mutex<AbandonedTokenRegistry>>, token: ReservationToken, ttl: Duration }`: `Drop` marks the CURRENT token abandoned (local flag write only — no repository operation); `disarm()` consumes the guard without marking; `retarget(new_token, ttl)` replaces the token (called BEFORE awaiting `take_over` / the post-`Absent` claim, per the blessed design).
3. Add `pub fn parse_reservation_ttl(raw: Option<&str>) -> Result<std::time::Duration, CamelError>` — the single source (the `OnMissingKey::parse` pattern): `None` → `Duration::from_secs(300)`; otherwise humantime-parse, reject `< 1s` or `> 24h` with `CamelError::Config` naming the field: `idempotent_consumer: invalid reservation_ttl '<raw>'; must be a duration like "30s" or "5m" within 1s..=24h`.

**Tests:** (executable spec — name, arrange, act, assert)
- `abandoned_registry_purges_expired_and_bounds_capacity`: unit test on `AbandonedTokenRegistry` → insert 1100 tokens with short ttls, advance past deadlines via explicitly injected mark times (constructor takes a now-source closure; no real sleeping) → assert `len() <= 1024` after overflow, expired entries purged on next access, and a purged token reports `is_abandoned == false` (safe direction: loud failure until expiry, never a skip).
- `abandon_guard_marks_current_token_on_drop`: unit test → arm guard with token1, `retarget(token2)` (retarget REPLACES the token and marks nothing itself), drop without disarm → registry marks token2 abandoned and token1 remains unmarked by the retarget (token1's own abandonment, when a test needs it, is pre-marked explicitly in the arrange); arm a second guard and `disarm()` → nothing marked.
- `parse_reservation_ttl_default_bounds_and_errors`: unit test → `None` yields 300s; `"30s"` yields 30s; `"abc"`, `"0s"`, `"25h"` each yield `Err` whose message names `reservation_ttl`.
- `mock_repo_ttl_recorded`: extend `mock_repo_fenced_ops_roundtrip` (or add a sibling) → a `claim(key, token, ttl)` with ttl 30s records the ttl in the op log.

**Acceptance:**
- `cargo test -p camel-processor` — the five probes still FAIL (red, unchanged), every other test in the file passes.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0; `cargo fmt --check` clean; `cargo xtask lint-unwrap` exits 0 (no unwrap outside tests).

- [x] 1.2

### Task 1.3: Eager run() rewrite — claim/commit/release lifecycle, PendingRollbacks deleted, probes green

**Files:**
- `crates/camel-processor/src/idempotent_consumer.rs` (modified — `run()` rewrite, segment fields, deletion)
- `crates/camel-processor/src/idempotent_consumer_tests.rs` (modified — probe turnaround + surviving-test rewrites + new-behaviour pins)
- `crates/camel-processor/src/lib.rs` (modified — export `DEFAULT_RESERVATION_TTL` constant)
- `crates/camel-core/src/lifecycle/application/route_definition.rs` (modified — one field + its Debug-shape unit test at L1909-1919)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/core.rs` (modified — compiler match arm L119, parse + `new` call, unit-test literal L1057)
- `crates/camel-core/src/startup_validation.rs` (modified — mechanical: exhaustive variant construction gains `reservation_ttl: None`)
- `crates/camel-core/src/idempotent/redb_repository.rs` (modified — cfg(test) `build_redb_segment` L982-1000: mechanical `DEFAULT_RESERVATION_TTL` arg for the 9-arg `Segment::new`)
- `crates/camel-dsl/src/compile.rs` (modified — mechanical only: the exhaustive variant construction at L2095 gains `reservation_ttl: None`; the field surface itself arrives in Task 1.4)
- `crates/camel-core/tests/expression_failure_propagation_test.rs` (modified — mechanical: the exhaustive literal at L387-395 gains `reservation_ttl: None`)

**Steps:**
1. Segment: replace `rollback_state: Arc<Mutex<PendingRollbacks>>` with `abandoned_tokens: Arc<std::sync::Mutex<AbandonedTokenRegistry>>`; add `reservation_ttl: Duration`; `Segment::new` gains the `reservation_ttl` parameter, re-validating it with `camel_api::validate_reservation_ttl` as constructor backstop; delete `PendingRollbacks`, `clear_in_flight`, `lock_rollback_state`, the recovery-owner critical section, and the recovery-removal path. Add `pub const DEFAULT_RESERVATION_TTL: Duration = Duration::from_secs(300);` and use it as `parse_reservation_ttl`'s default.
2. Rewrite the eager branch of `run()` per the blessed design: mint token → arm guard → `claim` (no `contains` on the eager path) → `Claimed` runs child; terminal `Completed`/`Stopped` → `commit` (`LostLease` → error log + counter `camel.idempotent.commit_lost_leases` label `repository`, outcome unchanged); `Failed` + `remove_on_failure` → `release` (`Err(release_err)` → mark abandoned, keep `Failed(child_err)` primary, error-level log with both errors); `Failed` + `!remove_on_failure` → `commit`; `Committed` → duplicate skip (property + counter, guard disarmed); `HeldBy(t)` → takeover matrix (`is_abandoned(t)` → guard retargeted to token2 BEFORE `take_over`; `TakenOver` runs child under token2, `Committed` skips, `Absent` → guard retargeted to fresh token3 BEFORE one fresh claim, `HeldBy` → loud); otherwise loud failure `"idempotent_consumer: key is held by a live reservation claim (repository '<name>')"`. `claim` `Err` → guard disarmed, `Failed(e)`, NO abandoned marking. Lazy branch and the doc comment updated to the new lifecycle (wedge paragraph removed).
3. Update the camel-core call sites and every exhaustive construction of the variant so the workspace compiles at this boundary: `BuilderStep::IdempotentConsumer` gains `reservation_ttl: Option<String>` (with doc comment referencing ADR-0105); the step compiler's match arm parses it via `parse_reservation_ttl(reservation_ttl.as_deref())?` into `IdempotentConsumerSegment::new` — compile-time rejection is the load-time validation; `startup_validation.rs` and the camel-dsl `compile.rs` construction get mechanical `reservation_ttl: None`; the redb test helper passes `DEFAULT_RESERVATION_TTL`; the route_definition Debug-shape test and core.rs unit-test literals are updated to the new shape. (The DSL body field itself arrives in Task 1.4; camel-dsl carries `None` until then.)
4. Turn the five probes green WITHOUT touching their assertions; delete the ten machine-only tests (inventory in design.md) and rewrite the surviving-mechanism tests: `eager_race_duplicate_sets_property_and_counter` (arm `force_claim_committed`), `eager_mode_removes_key_on_failure_when_configured` + `eager_rollback_then_retry_runs_child_again` (op-log asserts `release` instead of `remove`), `eager_without_rollback_keeps_at_most_once_with_observable_skip` (op-log asserts `commit` after the failed child).
5. Add the new-behaviour pins: `eager_claim_commit_ordering_pins_op_log` (completed child → op log is exactly `claim` then `commit`, with NO `contains` and NO `add` entry on the eager path, outcome `Completed`); `failed_release_preserves_child_error_and_marks_claim` (release fails → outcome `Failed` with the child's error variant, error-level log carries both errors, next clone delivery takes over and runs the child once); `raced_delivery_against_live_claim_fails_loudly` (clone A parked in child via child gate, clone B same key → B `Failed` naming reservation-held, no duplicate property, no child; A proceeds and commits); `claim_and_takeover_use_the_composed_key` (namespace `"a"`, failed child + failed release, next clone delivery → op log shows `take_over` receiving the composed key `a:k` AND the configured ttl); `ttl_reaches_claim_default` + `ttl_reaches_claim_configured` (segment built with `DEFAULT_RESERVATION_TTL` / 30s → op-log ttl assertions on `claim`); `lost_lease_at_commit_keeps_outcome_and_counter` (commit forced `LostLease` → `Completed` kept, error-level log emitted, counter incremented); `drop_during_take_over_heals_via_retargeted_token` (detached-landing take_over gate armed, abort inside gated `take_over`, release gate → detached takeover lands → next delivery recognizes token2 as abandoned and heals); `registry_bound_respected_under_load` (registry unit already in 1.2; here assert a purged mark degrades to the loud reservation-held failure, never a skip).

**Tests:** (executable spec — name, arrange, act, assert)
- The five Task 1.1 probes: identical assertions, now expected GREEN.
- All new-behaviour pins listed in step 5, each with arrange/act/assert as stated.
- Every rewritten surviving test keeps its original outcome assertions (property, counter, error variant, exactly-once child run) — only the mechanism-level op-log expectations move to claim/commit/release.

**Acceptance:**
- `cargo test -p camel-processor` fully green; `rg -n "PendingRollbacks|pending_rollback|in_flight" crates/camel-processor/src/` returns no hits.
- `cargo test -p camel-core --lib --features test-support` passes (call site compiles; M1 conformance untouched; behaviour unchanged); `cargo test -p camel-core --test expression_failure_propagation_test --no-run` exits 0 (integration file compiles); `cargo test -p camel-dsl` passes (camel-dsl still compiles with `None`).
- `cargo clippy -p camel-processor -p camel-dsl --all-targets -- -D warnings` exits 0; `cargo fmt --check` clean.

- [x] 1.3

### Task 1.4: reservation_ttl DSL surface — field, compile validation, schema regeneration

**Files:**
- `crates/camel-dsl/src/route_ast.rs` (modified — `IdempotentConsumerBody.reservation_ttl: Option<String>`)
- `crates/camel-dsl/src/model.rs` (modified — `IdempotentConsumerStepDef`)
- `crates/camel-dsl/src/compile.rs` (modified — pass-through in `compile_idempotent_consumer_step`)
- `schemas/dsl/route-schema.json` (modified — regenerate)
- `crates/camel-lint/schema/route-schema.json` (modified — regenerate)
- `schemas/ts/IdempotentConsumerBody.ts` (modified — regenerate)
- `scripts/xtask/tests/idempotent_namespace_schema.rs` (modified — add the `reservation_ttl` sibling assertion, following the existing namespace check)
- `crates/camel-dsl` compile tests file for idempotent (modified — same file as the `on_missing_key`/`namespace` compile tests)

**Steps:**
1. Add `#[serde(default)] pub reservation_ttl: Option<String>` to `IdempotentConsumerBody` (schema-feature derives follow the sibling fields; doc comment: duration string, default 300s, bounds 1s..=24h, ADR-0105) and mirror it on `IdempotentConsumerStepDef`.
2. `compile_idempotent_consumer_step` passes the field through to `BuilderStep::IdempotentConsumer` (validation happens in the camel-core compiler via `parse_reservation_ttl`, per Task 1.3 — one single source).
3. Regenerate the JSON Schema and TypeScript definitions: run `cargo xtask schema` (regeneration), commit `schemas/dsl/route-schema.json`, `crates/camel-lint/schema/route-schema.json`, and `schemas/ts/IdempotentConsumerBody.ts`, then verify with `cargo xtask schema --check`. Extend the xtask schema assertion test following `scripts/xtask/tests/idempotent_namespace_schema.rs:31-70` with a `reservation_ttl` sibling check.

**Tests:** (executable spec — name, arrange, act, assert)
- `reservation_ttl_field_parses_into_compiled_step`: a route YAML whose `idempotent_consumer` sets `reservation_ttl: "30s"` → parse + compile succeeds → the compiled `BuilderStep::IdempotentConsumer` carries `Some("30s")`.
- `reservation_ttl_absent_defaults_in_compiler`: a route omitting the field compiles and the compiler resolves `None` to `DEFAULT_RESERVATION_TTL` at the step-compiler boundary (assert the segment-building path receives 300s via the existing processor-level `ttl_reaches_claim_default` wiring, or assert the resolved value at the compiler boundary).
- `reservation_ttl_invalid_rejected_at_compile_naming_field`: routes setting `"abc"`, `"0s"`, `"25h"` → each compile fails with an error naming `reservation_ttl`.
- `schema_and_ts_types_declare_reservation_ttl`: `cargo xtask schema --check` exits 0 and the generated `IdempotentConsumerBody` TypeScript type + JSON Schema `$defs` declare `reservation_ttl`.

**Acceptance:**
- `cargo test -p camel-dsl` passes; `cargo xtask schema --check` exits 0; `cargo test -p xtask --test idempotent_namespace_schema` passes.
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0; `cargo fmt --check` clean.
- `cargo test --workspace --lib` passes.

- [x] 1.4

### Task 1.5: Docs, CONTEXT rows, CONTEXT-MAP glossary, ADR-0099 amendment

**Files:**
- `docs/src/eip/idempotent-consumer.md` (modified)
- `crates/camel-processor/CONTEXT.md` (modified)
- `CONTEXT-MAP.md` (modified — the ADR-0099 summary line and the namespace glossary line)
- `docs/adr/0099-idempotent-reservation-semantics.md` (modified — the Decision 7 amendment ONLY)

**Steps:**
1. Consumer docs: replace the eager/rollback paragraph's reservation-window wording, DELETE the "Cancellation and the in-flight marker" section, and fix the namespace paragraph (L19) which still says "and for its pending-rollback state" — that phrase dies with the machine; add ONE paragraph describing the lifecycle — claim with a fresh token before the child, commit after `Completed`/`Stopped`/explicit at-most-once failure, release after a failed child by default — plus the caveat sentence: a child running longer than `reservation_ttl` can be processed twice; lease renewal is not implemented. Mention the knob with its default (300 s) and bounds.
2. `crates/camel-processor/CONTEXT.md`: update the `IdempotentConsumerSegment` row (L74), the stable-surface row (L105 — add `parse_reservation_ttl`/`DEFAULT_RESERVATION_TTL`), and the ADR-0099 contract section (L251-258) to the claim/commit vocabulary with ADR-0105 as the authority; keep citations lint-clean.
3. `CONTEXT-MAP.md`: update BOTH stale references — the ADR-0099 summary at L125 and the namespace glossary line at L163 that references the "pending-rollback state" — to the claim/commit vocabulary with ADR-0105 as the authority.
4. ADR-0099 amendment, exactly Decision 7's three items, no restating: header `Amends:` line gains ADR-0105; Decision 3's sentence "The key enters the pending-rollback state of decision 4." becomes "The claim stays and is marked abandoned in this process (ADR-0105)."; Decision 4's body is replaced by a stub naming ADR-0105 Decisions 3–5 as the single recovery owner (holder of the repository claim) and keeping the raced-delivery-fails-loudly rule; Decision 5 is extended with "A Claimed record is never read as a duplicate."

**Tests:** (executable spec)
- No code. Verification: `bash scripts/gates-local.sh` in STAGE 4 covers `lint-context-citations`, `lint-doc-links`, `lint-single-source`; `git diff docs/adr/0099-idempotent-reservation-semantics.md` shows only the four edits above.

**Acceptance:**
- `git diff --stat docs/adr/0099-idempotent-reservation-semantics.md` limited to the header + Decisions 3/4/5 hunks; no other ADR touched (`git diff --name-only | rg "docs/adr" ` shows only 0099).
- No `.opencode/*`, `.github/*`, `flake.nix` files in the diff.
- `openspec validate idempotent-eager-claim-commit --type change` exits 0.
- `bash scripts/gates-local.sh` (run in STAGE 4 per the mission order's gate procedure) covers `lint-context-citations`, `lint-doc-links`, `lint-single-source`, `lint-no-deprecated` with zero regressions attributable to this change.

- [x] 1.5
