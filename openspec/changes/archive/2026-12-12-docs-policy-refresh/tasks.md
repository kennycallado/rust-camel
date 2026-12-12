# Tasks: docs-policy-refresh

## ADR-0106 status prose

### Task 1.1: Correct ADR-0106 status, trigger-hold, and migration-state lines

**Files:**
- `docs/adr/0106-tls-provider-policy.md` (modified)

**Steps:**
1. Replace the Status bullet (lines 4–6): keep "Accepted by the owner, 2026-12-09."; replace "Blocks Dependabot PR #88 (`rustls` 0.23.48) and the held-back `ureq` 3.6.0 bump until the missions under `## Migration` land; mission 1 is tracked as bd `rc-2bofp`." with completion prose naming both missions and bds, e.g.: "Migration complete: mission 1 (bd `rc-2bofp`) landed the provider seam and the feature flip; mission 2 (bd `rc-nzz4t`) landed the `rustls` 0.23.48 and `ureq` 3.6.0 bump that Dependabot PR #88 carried. The hold on the pair is released."
2. In `### The trigger`, replace the last two sentences ("so Dependabot PR #88 is red. The conductor held `rustls` at 0.23.47 and `ureq` at 3.5.2 so that a dependency bump does not decide the provider question.") with past-tense prose: the gate made Dependabot PR #88 red at the time; the conductor held `rustls` at 0.23.47 and `ureq` at 3.5.2 until this ADR decided the provider question; the hold ended when Mission 2 landed the pair (bd `rc-nzz4t`).
3. In `## Migration` item 1: change "(bd `rc-2bofp`, re-scoped). Stays on `rustls` 0.23.47." to "(bd `rc-2bofp`, re-scoped — landed 2026-12-10). Stayed on `rustls` 0.23.47." — do not touch the mission-1 requirement bullets ("It must prove:" list stays as the decision record).
4. In `## Migration` item 2: change "**Mission 2: dependency bump**." to "**Mission 2: dependency bump** (bd `rc-nzz4t` — landed 2026-12-10)." — keep the rest of the bullet verbatim.
5. Verify no other line of the ADR changed: `git diff --stat docs/adr/0106-tls-provider-policy.md` must show only these hunks; Decisions 1–6, Context lines 19–22, Consequences, and "What this ADR does not claim" are untouched.

**Tests:** (docs-only — executable verification commands, not Rust tests)
- `adr-status-no-hold-language`: setup: worktree with Task 1.1 applied → action: `grep -nE "held-back|Blocks Dependabot|held at 0.23.47|Stays on" docs/adr/0106-tls-provider-policy.md` → assert: zero hits; `grep -c "rc-nzz4t" docs/adr/0106-tls-provider-policy.md` ≥ 2 (status + trigger/migration) and `grep -c "rc-2bofp" docs/adr/0106-tls-provider-policy.md` ≥ 2.
- `adr-versions-match-lock`: setup: worktree with Task 1.1 applied → action: `grep -A1 'name = "rustls"' Cargo.lock | grep -o '0\.23\.[0-9]*'` and same for ureq → assert: lock shows 0.23.48 / 3.6.0, and `grep -n "0\.23\.47\|3\.5\.2" docs/adr/0106-tls-provider-policy.md` hits only the past-tense hold sentence in `### The trigger` and the Migration item-1 "Stayed on" line.
- `adr-decision-untouched`: setup: worktree with Task 1.1 applied → action: `git diff main -- docs/adr/0106-tls-provider-policy.md` → assert: no hunk touches lines inside `## Decision` or `## What this ADR does not claim`.

**Acceptance:**
- `grep -nE "held-back|Blocks Dependabot" docs/adr/0106-tls-provider-policy.md` exits with no matches.
- `cargo xtask lint-doc-links` exits 0 from the worktree root.
- `git diff` against the pre-task commit contains no `crates/**/src/**`, `tests/`, `Cargo.toml`, or `Cargo.lock` changes.

- [x] 1.1

## camel-processor CONTEXT.md census

### Task 2.1: Reproduce the census and correct the ADR-0012 log-policy site table

**Files:**
- `crates/camel-processor/CONTEXT.md` (modified)

**Steps:**
1. Run the census: `grep -rn "log-policy:" crates/camel-processor/src/` — expect exactly 28 hits (11 `handler-owned`, 13 `system-broken`, 1 `post-ack failure (ADR-0012 best-effort, ADR-0029 I7)`, 3 `g:cache:*`). If the count differs from the blessed design.md census table (28 rows), STOP and report `census-drift: <diff>` instead of editing.
2. Append 12 rows to the table at `## ADR-0012 log-policy sites`, in the existing 4-column format `| File | Symbol / site | Category | Annotation |`, keeping existing rows untouched. The 12 rows, in file order:
   - `cache_eip.rs` | `fn write_back`, capacity-full skip | `g:cache (debug skip — unclassified, follow-up bd)` | `` `// log-policy: g:cache:capacity-full-skip` — cache at capacity, skipping write-back``
   - `cache_eip.rs` | `fn write_back`, oversized skip | `g:cache (debug skip — unclassified, follow-up bd)` | `` `// log-policy: g:cache:oversized-skip` — body exceeds `max_entry_bytes`, write-back skipped``
   - `cache_eip.rs` | `CacheService::run_miss`, capacity-full skip (stream write-back) | `g:cache (debug skip — unclassified, follow-up bd)` | `` `// log-policy: g:cache:capacity-full-skip` — cache at capacity, skipping write-back for stream``
   - `idempotent_consumer.rs` | `IdempotentConsumerSegment::commit_claim`, commit reports `LostLease` | system-broken | `` `// log-policy: system-broken` — repository commit lost the lease; the child outcome is kept``
   - `idempotent_consumer.rs` | `IdempotentConsumerSegment::commit_claim`, unsupported commit outcome | system-broken | `` `// log-policy: system-broken` — repository commit returned an unsupported outcome``
   - `idempotent_consumer.rs` | `IdempotentConsumerSegment::commit_claim`, commit call failed | system-broken | `` `// log-policy: system-broken` — repository commit failed; the claim heals at expiry``
   - `idempotent_consumer.rs` | `IdempotentConsumerSegment::run`, add failed post-success | system-broken | `` `// log-policy: system-broken` — repository add failed post-success; next delivery may re-process``
   - `idempotent_consumer.rs` | `IdempotentConsumerSegment::run`, release failed on failure rollback | system-broken | `` `// log-policy: system-broken` — repository release failed on failure rollback; the claim is marked abandoned``
   - `resequencer/batch.rs` | `BatchPolicy::accept`, bucket cap reached | (a) handler-owned | `` `// log-policy: handler-owned` — bucket cap reached, dropping exchange``
   - `resequencer/batch.rs` | `BatchPolicy::accept`, per-bucket cap reached | (a) handler-owned | `` `// log-policy: handler-owned` — per-bucket cap reached, dropping exchange``
   - `resequencer/batch.rs` | `BatchPolicy::accept`, timeout-task cap reached | (a) handler-owned | `` `// log-policy: handler-owned` — timeout-task cap reached; bucket relies on size/flush completion``
   - `wire_tap.rs` | `fn run_tap`, endpoint poll_ready failed | (a) handler-owned | `` `// log-policy: handler-owned` — WireTap endpoint poll_ready failed``
3. Update the intro paragraph: replace "The table below tracks 16 annotated log-policy sites. Seven **(a) handler-owned** sites use `warn!` because the route ErrorHandler owns ERROR responsibility. Eight **system-broken** sites use `error!`. One post-ack best-effort site uses `warn!` and reports a metric under ADR-0029." with counts matching the 28-row table: twenty-eight sites — eleven **(a) handler-owned** (warn!, route ErrorHandler owns ERROR responsibility), thirteen **system-broken** (error!), one post-ack best-effort (warn! + ADR-0029 metric), three `g:cache` debug-level skip sites (unclassified marker family, follow-up bd).
4. Replace the under-listing caveat sentence ("The crate carries additional annotated sites beyond this table (pre-existing under-listing in `idempotent_consumer.rs`, `error_handler.rs`, and elsewhere); the full census is tracked in bd (follow-up of rc-fl5kn).") with: "The table is the full census of `// log-policy:` markers in `crates/camel-processor/src/` (`grep -rn "log-policy:" crates/camel-processor/src/`, 28 hits, bd `rc-zmj25`). The three `g:cache:*` markers sit on `tracing::debug!` skip sites and reuse the ADR-0012 metric-site naming without matching a category; their taxonomy meaning is unresolved (follow-up bd)."
5. Leave the trailing "The `log` step (`LogProcessor`, `DynamicLog` in `log.rs`) is **not** an annotated site." paragraph and everything outside `## ADR-0012 log-policy sites` untouched.

**Tests:** (docs-only — executable verification commands)
- `census-count-matches-table`: setup: worktree with Task 2.1 applied → action: count census hits `grep -rn "log-policy:" crates/camel-processor/src/ | wc -l` and table rows `awk '/## ADR-0012 log-policy sites/,/## Metrics/' crates/camel-processor/CONTEXT.md | grep -c '^| `'` → assert: census = 28 and table rows = 28.
- `every-row-has-a-census-hit`: setup: table edited → action: for each of the 12 new rows added in Step 2, run `grep -n <row's exact annotation text> crates/camel-processor/src/<row's file>` using the verbatim marker quoted in the row itself → assert: 12/12 rows have their annotation verbatim in the named file.
- `no-invented-rows`: setup: table edited → action: `git diff main -- crates/camel-processor/CONTEXT.md | grep '^+|' | wc -l` → assert: exactly 12 added table rows, 0 removed (`grep '^-|'` = 0).
- `citation-lint`: setup: table edited → action: `cargo xtask lint-context-citations` → assert: exit 0 (free functions backticked `fn write_back` / `fn run_tap`; no `file:line` references).

**Acceptance:**
- Census count (28) equals table row count (28).
- `cargo xtask lint-context-citations` exits 0.
- `git diff` shows no changes outside the `## ADR-0012 log-policy sites` section (intro + table only) and no `crates/**/src/**`, tests, manifests, or `Cargo.lock` changes.

- [x] 2.1

### Task 2.2: Gate sweep and change validation

**Files:** none (verification only)

**Steps:**
1. From the worktree root run, recording exit codes: `cargo xtask lint-doc-links`; `cargo xtask lint-context-citations`; `cargo fmt --check --all`; `openspec validate docs-policy-refresh --type change --json`.
2. Run `cd docs && mdbook test` (required: `docs/**` changed in Task 1.1). If `mdbook` is not installed, STOP and report `mdbook-missing` — do not skip silently.
3. Confirm zero source deltas: `git diff main --name-only` must list only `docs/adr/0106-tls-provider-policy.md`, `crates/camel-processor/CONTEXT.md`, and `openspec/changes/docs-policy-refresh/**`.

**Tests:**
- `gate-table`: setup: tasks 1.1 and 2.1 complete → action: run the five commands above → assert: all exit 0; `openspec validate` reports `valid: true` with the skip_specs INFO.

**Acceptance:**
- All five gates exit 0; diff scope confirmed docs-only.

- [x] 2.2
