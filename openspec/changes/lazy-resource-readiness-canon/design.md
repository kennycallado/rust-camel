# Design: lazy-resource-readiness-canon

Spec-only change. This document records the probe + audit the delta is
based on, the capability decision, and the exact delta text. No code
changes.

## Probe: authoritative non-canon wording

- `CONTEXT-MAP.md:146` (glossary **Degraded / Unhealthy**, authoritative):
  "`Degraded` = HTTP 200 on /readyz, pod Ready … `Unhealthy` = HTTP 503, pod
  NotReady … A lazily started resource (bridge sidecar, producer pool) that
  has not been used yet reports `Degraded`, not `Unhealthy`; readiness
  covers only what the process owns (rc-f57aq, rc-hcica)."
- `docs/src/operations/health.md:95` (reference only, added by f40d4183,
  never edited by this change): "Lazily started resources (the xslt and jms
  bridges, the sql producer pool) report Degraded until first use, so a
  route without traffic still passes readiness."

## Probe: canon structure

- `openspec/specs/lifecycle/spec.md` — Purpose: "Lifecycle and health
  queries over the runtime … endpoint health, and per-route health checks."
  Hosts `health_check_endpoint` and `Per-route health check method`, the
  latter already stating worst-status aggregation "Unhealthy > Degraded >
  Healthy" (lifecycle/spec.md:144).
- `openspec/specs/health-probe-bodies/spec.md` — pins the HTTP mapping
  (200 for `Healthy` and `Degraded`, 503 for `Unhealthy`, line 127) and
  response body shapes. Aligned; no conflict.
- `openspec/specs/stateful-producer-readiness/spec.md` — poll_ready/call
  permit discipline; bridge-slot `Degraded(reason)` is a producer-side
  dispatch error state, not a readiness-status rule. Not the right home.
- `openspec/specs/fleet-health/spec.md` — agent-fleet watchdog, unrelated.
- No existing requirement in any spec states the lazy-resource rule →
  ADDED, not MODIFIED. Aggregation order is already canon → referenced in
  requirement text, not re-specified.

## Probe: implementation truth (code + test citations)

Not-started detection and the Degraded mapping, landed by f40d4183:

| Component | Not-started signal | Probe code | Degraded test | Unhealthy tests |
|---|---|---|---|---|
| xslt | `BridgeState::Starting` | `crates/components/camel-xslt/src/health.rs:39-41` (`not_started()`), readiness reports Degraded per doc comment `health.rs:18-23` | `xslt_health_check_degraded_when_bridge_not_started` (`health.rs:146`, asserts `HealthStatus::Degraded`) | `xslt_health_check_unhealthy_on_error` (`:188`), `xslt_health_check_unhealthy_on_timeout` (`:211`) |
| jms | broker slot absent from `pool.slots` | `crates/components/camel-jms/src/health.rs:237-238`; doc `:177` "Readiness reports this as Degraded (200)" | `jms_health_check_degraded_when_bridge_not_started` (`health.rs:520`) | (probe-failure path → Unhealthy; broker-health caching per ADR-0086, out of scope) |
| cxf | bridge slot absent from `pool.slots` | `crates/components/camel-cxf/src/health.rs:43-44`; doc `:17-19` | `not_started_bridge_returns_degraded` (`health.rs:167`) | degraded `BridgeState` → failure path (`health.rs:59`) |
| sql | producer pool `OnceCell` empty | `crates/components/camel-sql/src/health.rs:45-46`; doc `:17-18` | `sql_health_check_degraded_when_pool_not_created` (`health.rs:296`) | `sql_health_check_unhealthy_when_probe_fails` (`:219`), `sql_health_check_unhealthy_when_probe_times_out` (`:242`), `sql_health_check_unhealthy_when_datasource_unknown` (`:312` — a real misconfiguration is Unhealthy, not Degraded) |
| wasm | `LoadPhase::NotLoaded`, state held per endpoint (`WasmLoadState(Arc<Mutex<LoadPhase>>)` owned by each endpoint) | `crates/components/camel-component-wasm/src/health.rs:11-23,68`; doc `:48` | `wasm_health_check_follows_load_state` (`health.rs:153`, NotLoaded → Degraded), `wasm_load_state_is_per_endpoint` (`health.rs:175`, two endpoints hold independent load states) | `Failed(reason)` phase → Unhealthy (`health.rs:165`), load failure → Unhealthy (`health.rs:215,237`) |

Aggregation: `combine_worst` in `crates/camel-core/src/health_registry.rs:372-378`
returns Unhealthy if any input is Unhealthy, else Degraded if any is
Degraded, else Healthy — matching the canon order at
`lifecycle/spec.md:144`. An unstarted-lazy `Degraded` can never mask a real
`Unhealthy` elsewhere on the route; this is why "readiness covers only what
the process owns" composes with worst-status.

## Capability decision

Single capability: **`lifecycle`**, requirement ADDED after `Per-route
health check method`. Rationale: `lifecycle`'s Purpose covers "endpoint
health, and per-route health checks"; it already carries the worst-status
order this rule composes with; bd names it as the primary candidate. A new
dedicated capability for one requirement would fragment health canon
(`fleet-health`, `health-probe-bodies`, `stateful-producer-readiness`
already exist for adjacent concerns). HTTP codes appear in scenario THEN
clauses only to stay consistent with `health-probe-bodies`'s normative
mapping — that capability remains the authority for body/status-code
shape.

## Delta text

ADDED requirement `Lazily started resources report Degraded until first
use` — exact requirement and scenarios as written in
`specs/lifecycle/spec.md` in this change directory. Four scenarios:
unstarted→Degraded/200; start/load failure or probe timeout→Unhealthy/503;
started-and-passing→Healthy; WASM per-endpoint independence.

## Docs mirror

None needed: `docs/src/operations/health.md:95` and `CONTEXT-MAP.md:146`
already carry the rule (both written by f40d4183). No master item.

## Verification checklist (single-artifact gate)

This change produces exactly one reviewable artifact set (proposal +
design + delta). Per mission order, tasks.md stays minimal with the
explicit verification checklist; the plan-bless covers it:

1. `openspec validate lazy-resource-readiness-canon --type change --json`
   exits 0 (delta parses).
2. Delta contains exactly one ADDED requirement in `lifecycle` with four
   scenarios; no MODIFIED/REMOVED sections; no TBD.
3. Scenario wording matches the probe table above (signals, statuses,
   HTTP codes).
4. Diff touches only `openspec/changes/lazy-resource-readiness-canon/**`.
