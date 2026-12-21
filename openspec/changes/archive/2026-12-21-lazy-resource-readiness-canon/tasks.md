# Tasks: lazy-resource-readiness-canon

Single-phase, spec-only change. The deliverable (proposal.md, design.md,
specs/lifecycle/spec.md) is written and the spec gate is blessed; this task
verifies the change end-to-end and records the evidence. The
single-artifact gate rationale is documented in design.md §Verification
checklist.

## verification

### Task 1.1: Validate the delta and confirm audit evidence

**Files:**
- `openspec/changes/lazy-resource-readiness-canon/proposal.md` (verified, not modified)
- `openspec/changes/lazy-resource-readiness-canon/design.md` (verified, not modified)
- `openspec/changes/lazy-resource-readiness-canon/specs/lifecycle/spec.md` (verified, not modified)

**Steps:**
1. Run
   `openspec validate lazy-resource-readiness-canon --type change --json`
   from the worktree root; confirm `"valid": true` and `"issues": []`.
2. Confirm the delta structure in
   `openspec/changes/lazy-resource-readiness-canon/specs/lifecycle/spec.md`:
   exactly one `## ADDED Requirements` section containing exactly one
   `### Requirement: Lazily started resources report Degraded until first
   use` with exactly four `#### Scenario:` blocks (unstarted → Degraded /
   HTTP 200 conditional on aggregate runtime readiness; probe-observed
   failure → Unhealthy / 503; started + affirmative result → Healthy; WASM
   per-endpoint independence); no `## MODIFIED`, `## REMOVED`, or
   `## RENAMED` sections; no `TBD` placeholder in the delta spec.
3. Confirm diff scope: `git diff main --name-only` and
   `git ls-files --others --exclude-standard` together list only paths
   under `openspec/changes/lazy-resource-readiness-canon/` (including
   untracked files such as this `tasks.md`) — zero `*.rs`, `Cargo.toml`,
   `docs/**`, or other paths.
4. Confirm the scenario→evidence map against
   `design.md` §Probe: implementation truth. Each delta scenario must be
   pinned by the code and tests below (all verified to exist at HEAD and
   to assert exactly what the scenario claims):

   - **Scenario 1 (unstarted → Degraded; HTTP 200 only when aggregate
     runtime readiness has no worse status):**
     - Unstarted classification: xslt
       `crates/components/camel-xslt/src/health.rs:39-41` (`not_started()`
       = `BridgeState::Starting`) with test
       `xslt_health_check_degraded_when_bridge_not_started` (`health.rs:146`);
       cxf `crates/components/camel-cxf/src/health.rs:43-44` (slot absent)
       with `not_started_bridge_returns_degraded` (`:167`; an existing
       `Starting` slot instead returns a probe error, `:64-67`, while
       `:59-62` is the `Degraded(reason)` branch); jms
       `crates/components/camel-jms/src/health.rs:237-238` with
       `jms_health_check_degraded_when_bridge_not_started` (`:520`); sql
       `crates/components/camel-sql/src/health.rs:45-46` (pool `OnceCell`
       empty) with `sql_health_check_degraded_when_pool_not_created`
       (`:296`); wasm `NotLoaded → Degraded` in
       `crates/components/camel-component-wasm/src/health.rs:153-171`.
     - Cross-route precedence (another route's Unhealthy wins):
       `unhealthy_takes_precedence_over_degraded`,
       `crates/camel-core/src/health_registry.rs:500-508` (degraded sql
       route + unhealthy kafka route → `check_all` = `Unhealthy`).
     - HTTP mapping: `test_readyz_degraded_returns_200` and
       `test_readyz_unhealthy_returns_503`,
       `crates/camel-health/src/lib.rs:350` and `:290`.
   - **Scenario 2 (probe-observed start/load failure or timeout →
     Unhealthy/503):** xslt `xslt_health_check_unhealthy_on_error`
     (`health.rs:188`) and `xslt_health_check_unhealthy_on_timeout`
     (`:211`); sql `sql_health_check_unhealthy_when_probe_fails` (`:219`),
     `sql_health_check_unhealthy_when_probe_times_out` (`:242`),
     `sql_health_check_unhealthy_when_datasource_unknown` (`:312` — real
     misconfiguration, not lazy-not-started); wasm `set_failed →
     Unhealthy` with reason in message (`health.rs:165-170`); HTTP 503
     pinned by `test_readyz_unhealthy_returns_503`
     (`crates/camel-health/src/lib.rs:290`).
   - **Scenario 3 (started + affirmative probe result → Healthy):** wasm
     `set_loaded → Healthy` (`health.rs:160-162`); xslt
     `xslt_health_check_healthy_on_true` (`health.rs:176`); the
     affirmative requirement is pinned by the jms observation mapping in
     `crates/components/camel-jms/src/health.rs`: within the
     `BrokerHealthStatus::Unspecified` legacy fallback (`:148-153`), a
     completed RPC with `healthy=false` and no broker connection maps to
     `Unhealthy` (`_ => BrokerReadiness::Unhealthy`), while an explicit
     `Up` observation returns `Healthy` (`:140-142`) — a completed RPC is
     not sufficient by itself.
   - **Scenario 4 (wasm load state independent per endpoint):** state→
     status mapping per endpoint pinned by
     `wasm_health_check_follows_load_state` (`health.rs:153-171`);
     independence pinned by `wasm_load_state_is_per_endpoint`
     (`health.rs:175-186`), which asserts two endpoints with separate
     `WasmLoadState`s evaluate independently (loaded peer → `Healthy`,
     untouched peer → `Degraded`); the failing-endpoint branch of the
     scenario is pinned by the `set_failed` mapping in `:153-171`.

**Tests:**
- `openspec-validate`: setup — change directory present in worktree; act —
  run `openspec validate lazy-resource-readiness-canon --type change
  --json`; assert — JSON `"valid": true`, zero issues, exit code 0.
- `delta-structure`: setup — `specs/lifecycle/spec.md` as blessed; act —
  run `grep -c "^#### Scenario:" specs/lifecycle/spec.md` (relative to the
  change dir) and `grep -n "TBD" specs/lifecycle/spec.md`; assert — count
  is exactly 4 and the TBD grep finds no match (exit 1). The delta spec
  contains no TBD placeholder; instruction text about TBDs elsewhere in
  the change directory is out of scope for this check.

**Acceptance:**
- `openspec validate lazy-resource-readiness-canon --type change --json`
  exits 0 with `"valid": true`.
- No `*.rs` or `Cargo.toml` file in the branch diff (Rust gates are N/A —
  confirmed in the STAGE 4 gate table).
- Every scenario→evidence mapping in step 4 resolves to a real file/line
  at HEAD whose test asserts the mapped claim: xslt `:39-41`/`:146`,
  `:188`, `:211`, `:176`; jms `:237-238`/`:520`; cxf
  `:43-44`/`:167`/`:59-62`/`:64-67`; sql `:45-46`/`:296`/`:219`/`:242`/`:312`; wasm
  `:153-171`/`:175-186`; jms healthy-mapping `:148-153` and `:140-142`;
  `crates/camel-core/src/health_registry.rs:500-508`;
  `crates/camel-health/src/lib.rs:290`/`:350`;
  `crates/camel-config/src/context_ext.rs:66-92`
  (`evaluate_readiness`: lifecycle services + `check_all()` across all
  routes); `docs/src/operations/health.md:95`; `CONTEXT-MAP.md:146`.

- [x] 1.1
