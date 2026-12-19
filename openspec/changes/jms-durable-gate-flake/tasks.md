# Tasks: jms-durable-gate-flake

Single-phase change (design.md has no Phases section). All edits are numeric
budget literals in `#[cfg(test)]` code — no new symbols, no assertion edits,
no production edits. The fix value `30_000` is the production serde default
of `bridge_start_timeout_ms` (config.rs).

## camel-component-jms

### Task 1.1: Raise the 12 readiness budgets to the production default 30_000 ms

**Files:**
- `crates/components/camel-jms/src/consumer.rs` (modified — 5 literals)
- `crates/components/camel-jms/src/component.rs` (modified — 6 literals)
- `crates/components/camel-jms/src/bridge_client_test.rs` (modified — 1 literal)

**Steps:**

Match every edit by the surrounding CONTEXT below (test fn name + argument
block), never by line number alone. Each edit replaces one numeric literal
in place — no lines added or removed, no formatting churn.

1. `consumer.rs` — `#[cfg(unix)] #[tokio::test] async fn
   durable_gate_evidence_not_inherited` (test at ~line 3455). In its
   `BridgeProcessConfig::jms(...)` call, replace the 6th argument
   (`start_timeout_ms`, currently `2_000`, ~line 3465, between the two
   `None,` args and before `30_000,` pool-idle) with `30_000`. In the
   cycle-1 `JmsBridgePool::start_bridge_process_with_config(...)` call
   (~line 3477), replace the 2nd argument `2_000` (~line 3479) with
   `30_000`. In the cycle-2 call of the same helper (~line 3492), replace
   the 2nd argument `2_000` (~line 3494) with `30_000`.
2. `consumer.rs` — `#[cfg(unix)] #[tokio::test] async fn
   startup_parks_when_selector_configured_and_capability_missing` (~line
   2862). Same two edits: `BridgeProcessConfig::jms` 6th arg `2_000`
   (~line 2884) → `30_000`; `start_bridge_process_with_config` 2nd arg
   `2_000` (~line 2893) → `30_000`.
3. `component.rs` — `#[tokio::test] async fn
   replacement_bridge_startup_parks_without_inherited_evidence` (~line
   6230). Three edits: `BridgeProcessConfig::jms` 6th arg `2_000` (~line
   6248) → `30_000`; cycle-1 `start_bridge_process_with_config` 2nd arg
   `2_000` (~line 6262) → `30_000`; cycle-2 2nd arg `2_000` (~line 6289) →
   `30_000`.
4. `component.rs` — `#[cfg(unix)] #[tokio::test] async fn
   bridge_pid_accessor_returns_live_child_pid` (~line 4714). One edit:
   `BridgeProcessConfig::jms` 6th arg `2_000` (~line 4734) → `30_000`.
5. `component.rs` — `#[cfg(unix)] async fn stub_bridge_process_on_port`
   test helper (~line 4960; `stub_bridge_process` delegates to it). One
   edit: `BridgeProcessConfig::jms` 6th arg `2_000` (~line 4980) →
   `30_000`.
6. `component.rs` — `#[tokio::test] async fn
   successful_restart_losing_shutdown_race_disposes_process` (~line 4202).
   One edit: `BridgeProcessConfig::jms` 6th arg `300` (~line 4223, between
   the two `None,` args and before `30_000,` pool-idle) → `30_000`.
7. `bridge_client_test.rs` — `#[cfg(unix)] pub(crate) async fn
   ready_stub_process` (~line 1395). One edit: in its
   `camel_bridge::process::BridgeProcessConfig::jms(...)` call, the 6th
   argument `2_000` (~line 1424) → `30_000`.

DO NOT touch (deliberate budgets, exclusions from design.md §Sibling
inventory):

- `component.rs` line 54: `const CHANNEL_REFRESH_TIMEOUT_MS: u64 = 2_000;`
  — production constant.
- `component.rs` ~4343/~4353: the `300`/`300` pair in
  `start_bridge_error_maps_permanent` (classifier probe; comment "A short
  budget: a delayed cleanup would blow it and erase the signal").
- `component.rs` ~4500: `200` budget in
  `start_bridge_process_exports_health_probe_mode`.
- `component.rs` ~4577: `bridge_start_timeout_ms: 300` in
  `pool_knobs_reach_initial_and_replacement_spawn_env`.
- All six `bridge_start_timeout_ms: 100` sites (component.rs ~2682, ~2728,
  ~2997, ~3421, ~3635; consumer.rs ~1779).
- Anything outside `#[cfg(test)]` code / `#[cfg(test)]` modules.

**Tests:** (existing tests — behaviour-preserving change; all must pass
before AND after)

- `durable_gate_evidence_not_inherited` (the rc-tlcah flaky test): setup =
  scripted durable-gate bridge + ready-line stub + 2s→30s budgets; action =
  cycle 1 launch, capability flip, cycle 2 launch; assert = cycle 1 ok,
  cycle 2 `StartBridgeError::Permanent` matching
  `assert_durable_park_text`. command: `cargo test -p camel-component-jms
  --lib -- --exact consumer::tests::durable_gate_evidence_not_inherited`.
  expected: pass.
- `startup_parks_when_selector_configured_and_capability_missing`: same
  shape for the selector gate; assert Permanent + selector park text + pid
  reaped. command: `cargo test -p camel-component-jms --lib -- --exact
  consumer::tests::startup_parks_when_selector_configured_and_capability_missing`.
  expected: pass.
- `replacement_bridge_startup_parks_without_inherited_evidence`:
  component sibling of the durable test, arming the SELECTOR requirement
  (`selector_required = true`, `durable_required = false`) — asserts
  Permanent with the selector park text, not the durable one. command:
  `cargo test -p camel-component-jms --lib -- --exact
  component::tests::replacement_bridge_startup_parks_without_inherited_evidence`.
  expected: pass.
- `successful_restart_losing_shutdown_race_disposes_process` (the 300 ms
  site): restart/shutdown race with a disposed process. command:
  `cargo test -p camel-component-jms --lib -- --exact
  component::tests::successful_restart_losing_shutdown_race_disposes_process`.
  expected: pass.
- `bridge_pid_accessor_returns_live_child_pid`: pid accessor over a live
  stub. command: `cargo test -p camel-component-jms --lib -- --exact
  component::tests::bridge_pid_accessor_returns_live_child_pid`. expected:
  pass.
- Excluded-site guards (prove untouched behaviour):
  `start_bridge_error_maps_permanent` and
  `pool_knobs_reach_initial_and_replacement_spawn_env` and
  `start_bridge_process_exports_health_probe_mode` must stay green with
  their budgets unchanged. command: `cargo test -p camel-component-jms
  --lib -- --exact component::tests::start_bridge_error_maps_permanent
  component::tests::pool_knobs_reach_initial_and_replacement_spawn_env
  component::tests::start_bridge_process_exports_health_probe_mode`.
  expected: pass.

**Acceptance:**

- `grep -n "2_000" crates/components/camel-jms/src/consumer.rs` prints
  nothing; `grep -n "2_000" crates/components/camel-jms/src/component.rs`
  prints ONLY line 54 (the production const);
  `grep -n "2_000" crates/components/camel-jms/src/bridge_client_test.rs`
  prints nothing.
- The component.rs `300` readiness site (~4223) now reads `30_000`; the
  excluded `300`/`200`/`100` sites still read their old values.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-jms --all-targets -- -D warnings` exits
  0.
- All six test commands above exit 0.
- `git diff --stat` shows exactly the 3 listed files.

- [x] 1.1

### Task 1.2: Reproducible stress evidence + full JMS lane

**Files:**
- none modified — verification/evidence task (results are reported back
  for the park report)

**Steps:**

Run the reproducible stress check from `design.md` §Evidence plan,
verbatim (cwd `/home/shared/rust-camel-worktrees/jms-durable-gate-flake`,
`CARGO_TARGET_DIR=/home/shared/tmp/jms-durable-gate-flake/target`,
`TMPDIR=/home/shared/tmp`):

1. Selection preflight BEFORE spinners: `taskset -c 0-5 cargo test -p
   camel-component-jms --lib -- --list --exact` with the five fully
   qualified test names from design.md; abort unless exactly 5 tests are
   listed.
2. Start 8 CPU spinners pinned to the same set (`taskset -c 0-5 bash -c
   'while :; do :; done'` × 8).
3. 12 fail-fast iterations of the single `--exact` invocation covering all
   five tests (design.md block); stop at the first failure and report the
   iteration number and output.
4. Kill the spinners; then run the full lane once:
   `cargo test -p camel-component-jms` (record the summary; if any test is
   `ignored` or requires a native JMS bridge binary, report its name — do
   not skip silently).
5. `cargo xtask lint-unwrap` exits 0.
6. Report per-iteration pass/fail and the lane summary verbatim.

**Tests:** (this task RUNS tests; it writes none)

- The five `--exact` tests × 12 loaded iterations: expected 12/12 green.
- Full `cargo test -p camel-component-jms` lane: expected green.

**Acceptance:**

- Selection preflight printed exactly 5.
- 12/12 loaded iterations green. A failed iteration produces a precise
  first-failure report (iteration number + output, spinners killed) AND
  BLOCKS completion: the checkbox stays unchecked and the failure is
  escalated — it never substitutes for a green run.
- Full lane green, with any native-bridge-dependent/ignored tests named in
  the report.
- `cargo xtask lint-unwrap` exits 0.

- [x] 1.2
