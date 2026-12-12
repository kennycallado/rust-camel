# Design: docs-policy-refresh

## Approach

Two independent doc edits, no code. Single phase.

### Item 1 — ADR-0106 status prose (rc-96ty7)

`docs/adr/0106-tls-provider-policy.md`. Four edits, each fixing prose the landed missions made false. Evidence: bd `rc-2bofp` closed 2026-12-10T15:10:19Z ("Landed as 1f7bf14c9 ... provider seam in camel-component-api; 11 ring TLS surfaces flipped and 55 call sites moved onto the seam"); bd `rc-nzz4t` closed 2026-12-10T20:48:04Z ("Landed as 4d7387be5 ... rustls 0.23.48 + ureq 3.6.0 ... Zero new allow(deprecated)").

1. **Status header (lines 4–6).** "Blocks Dependabot PR #88 (`rustls` 0.23.48) and the held-back `ureq` 3.6.0 bump until the missions under `## Migration` land; mission 1 is tracked as bd `rc-2bofp`." → records both missions landed and the pair released: mission 1 (bd `rc-2bofp`) landed the seam and flip, mission 2 (bd `rc-nzz4t`) landed the `rustls` 0.23.48 + `ureq` 3.6.0 bump. False because: both bd closed, pair is in `Cargo.lock` on main.
2. **Trigger hold sentence (lines 25–27).** "so Dependabot PR #88 is red. The conductor held `rustls` at 0.23.47 and `ureq` at 3.5.2 so that a dependency bump does not decide the provider question." → past tense; the hold ended when mission 2 landed the pair. False because: 0.23.47/3.5.2 no longer run (rc-nzz4t landed 0.23.48/3.6.0).
3. **Migration item 1 header (line 230–231).** "(bd `rc-2bofp`, re-scoped). Stays on `rustls` 0.23.47." → mark landed, past tense on the version pin. False because: mission 1 landed; workspace runs 0.23.48.
4. **Migration item 2 header (line 248).** "**Mission 2: dependency bump**." → mark landed with bd `rc-nzz4t`. False because: mission 2 landed; its ordering constraint ("must not start before Mission 1 lands") is history.

Left untouched, with reasons: lines 19–22 (trigger snapshot "The workspace declares ... ring", "57 call sites ...") — point-in-time problem statement that the Decision section supersedes; rewriting the trigger history would blur what the ADR decided against. Consequences line 209 ("`rustls` 0.23.48 and `ureq` 3.6.0 land without any `#[allow(deprecated)]`") — arguably still true (they did land that way per rc-nzz4t). Decisions 1–6, Context narrative, "What this ADR does not claim": unchanged.

### Item 2 — CONTEXT.md log-policy census (rc-zmj25)

`crates/camel-processor/CONTEXT.md` `## ADR-0012 log-policy sites`.

**Census command** (mechanical, run at worktree root):

```
grep -rn "log-policy:" crates/camel-processor/src/
```

**Census output — 28 markers** (file:line, enclosing symbol, marker):

| # | Site | Symbol | Marker |
|---|------|--------|--------|
| 1 | aggregator.rs:486 | `force_complete_all` | handler-owned |
| 2 | aggregator.rs:574 | `shutdown_inner` (keyed join backstop) | system-broken |
| 3 | aggregator.rs:1246 | `spawn_timeout_task` | handler-owned |
| 4 | aggregator.rs:1260 | `spawn_timeout_task` (in-task panic) | system-broken |
| 5 | cache_eip.rs:262 | `write_back` (capacity-full skip) | g:cache:capacity-full-skip |
| 6 | cache_eip.rs:269 | `write_back` (oversized skip) | g:cache:oversized-skip |
| 7 | cache_eip.rs:463 | `run_miss` (capacity-full skip, stream) | g:cache:capacity-full-skip |
| 8 | error_handler.rs:158 | `execute_on_steps` | handler-owned |
| 9 | error_handler.rs:1025 | `send_to_handler` (no producer) | system-broken |
| 10 | error_handler.rs:1048 | `send_to_handler` (producer not ready) | system-broken |
| 11 | error_handler.rs:1063 | `send_to_handler` (producer call failed) | system-broken |
| 12 | idempotent_consumer.rs:466 | `commit_claim` (LostLease) | system-broken |
| 13 | idempotent_consumer.rs:480 | `commit_claim` (unsupported outcome) | system-broken |
| 14 | idempotent_consumer.rs:489 | `commit_claim` (commit failed) | system-broken |
| 15 | idempotent_consumer.rs:573 | `IdempotentConsumerSegment::run` (add post-success) | system-broken |
| 16 | idempotent_consumer.rs:713 | `IdempotentConsumerSegment::run` (release rollback) | system-broken |
| 17 | multicast_segment.rs:110 | `sequential_multicast` | handler-owned |
| 18 | multicast_segment.rs:341 | `parallel_multicast` | handler-owned |
| 19 | resequencer/batch.rs:365 | `BatchPolicy::accept` (correlation failed) | handler-owned |
| 20 | resequencer/batch.rs:380 | `BatchPolicy::accept` (bucket cap) | handler-owned |
| 21 | resequencer/batch.rs:391 | `BatchPolicy::accept` (per-bucket cap) | handler-owned |
| 22 | resequencer/batch.rs:419 | `BatchPolicy::accept` (timeout-task cap) | handler-owned |
| 23 | resequencer/mod.rs:260 | `with_config` post-driver task (call failed) | post-ack failure (ADR-0012 best-effort, ADR-0029 I7) |
| 24 | resequencer/mod.rs:274 | `with_config` post-driver task (panic) | system-broken |
| 25 | resequencer/mod.rs:455 | `shutdown` (actor join) | system-broken |
| 26 | resequencer/mod.rs:504 | `shutdown` (driver join) | system-broken |
| 27 | wire_tap.rs:363 | `run_tap` (poll_ready failed) | handler-owned |
| 28 | wire_tap.rs:378 | `run_tap` (processing error) | handler-owned |

Marker totals: 11 `handler-owned`, 13 `system-broken`, 1 post-ack, 3 `g:cache:*` = 28. Table today: 16 rows (rows 1–4, 8–11, 17–19, 23–26, 28 of the census). **12 new rows**: census #5–7, 12–16, 20–22, 27 (existing-row mapping verified: :574 ∈ `shutdown_inner` (fn at 538, next fn 606); wire_tap markers ∈ `run_tap`, spawned by `WireTapService::call`).

Edits: append the 12 rows in the existing 4-column format (File | Symbol / site | Category | Annotation, verbatim annotations); the three `g:cache:*` rows carry the neutral Category cell `g:cache (debug skip — unclassified, follow-up bd)` — never `(g)`, which ADR-0012 defines as unrecoverable Producer/Endpoint creation failure with error! + health replacement and does not describe these debug skip sites; free functions are backticked `fn write_back` / `fn run_tap` per lint-context-citations Rule B. Update intro counts to 28 (eleven handler-owned / thirteen system-broken / one post-ack / three `g:cache` debug skips); replace the under-listing caveat sentence (its bd pointer) with a one-line census statement. No row removed, no wording of existing rows changed except the intro prose that states the counts.

**Ambiguity finding (park, not papered over):** the `g:cache:*` markers sit on `tracing::debug!` skip sites in `cache_eip.rs`. ADR-0012 defines category **(g)** as "unrecoverable Producer/Endpoint creation failure" with `error!` + `HealthCheckRegistry::force_unhealthy_for_route` replacement; the `g:cache:*` markers reuse the `<category>:<component>:<site>` metric naming for debug-level skips that log no error and touch no health registry. Neither ADR-0012 nor the CONTEXT defines this marker family. The census includes them because each chooses a level and names a policy for a log line; their taxonomy meaning is undefined and needs an owner ruling (follow-up bd, not this change).

## Affected crates

- None. `docs/adr/0106-tls-provider-policy.md` and `crates/camel-processor/CONTEXT.md` only.

## Architecture boundaries

No runtime/DSL/component boundary is crossed: no source, manifest, test, or spec-canon file changes. `skip_specs: true`; checked `openspec/specs/**` for anything pinning the ADR's status prose — only `openspec/specs/mail-component/spec.md` references ADR-0106's landed seam posture (not the status header); it stays true after this change.

## Alternatives considered

- **Rewrite the whole ADR Context section to present tense** — rejected: falsifies the point-in-time trigger record and rewrites decisions; order forbids.
- **Census other crates** — rejected: mission order says stop at `camel-processor`, file a follow-up bd instead.
- **Reclassify the `g:cache` markers inside this change** — rejected: that is a decision (ADR-0012 amendment), not a census correction; filed as follow-up.
