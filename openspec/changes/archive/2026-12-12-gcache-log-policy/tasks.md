# Tasks: gcache-log-policy

Single-phase change (no `## Phase N` grouping — one coherent slice, two files, per
blessed design.md).

## camel-processor

### Task 1.1: Re-classify the three g:cache markers in cache_eip.rs to handler-owned

**Files:**
- `crates/camel-processor/src/cache_eip.rs` (modified — comment lines only)

**Steps:**
1. At `fn write_back` (~:258): insert a standalone line `// log-policy: handler-owned`
   immediately BEFORE the `tracing::debug!(` that logs "cache at capacity, skipping
   write-back", and delete the trailing ` // log-policy: g:cache:capacity-full-skip`
   from the closing `);` line (~:262). Do not touch the macro, its fields, the log
   message, or any other line of the function.
2. At `fn write_back` (~:269): rename the existing preceding standalone comment
   `// log-policy: g:cache:oversized-skip` to `// log-policy: handler-owned`. No other
   change on or around that line.
3. At `CacheService::run_miss` stream write-back (~:459): insert a standalone line
   `// log-policy: handler-owned` immediately BEFORE the `tracing::debug!(` that logs
   "cache at capacity, skipping write-back for stream", and delete the trailing
   ` // log-policy: g:cache:capacity-full-skip` from the closing `);` line (~:463).
4. Do NOT change: any `debug!`/`error!` level, the skip conditions, the
   `PipelineOutcome` values, `match` arms, or any line outside the three marker
   comments (mission order: no behaviour, eviction-policy or skip-condition change).

**Tests:** (executable spec — the change is comments-only, so verification is exact
marker-shape assertions plus the crate's regression suite)
- `cache_eip_markers_are_handler_owned`: setup = worktree checkout after steps 1–3 →
  action = `grep -n "log-policy:" crates/camel-processor/src/cache_eip.rs` →
  assert = exactly 3 hits, each `// log-policy: handler-owned`, and
  `test "$(grep -c 'g:cache' crates/camel-processor/src/cache_eip.rs)" = 0`
  (zero hits of `g:cache`; command substitution discards grep's exit-1 on count 0),
  and each hit sits on its own line directly above a `tracing::debug!(`
  line (no trailing `); // log-policy:` remains).
- `cache_skip_behaviour_unchanged`: setup = same → action =
  `cargo test -p camel-processor` → assert = exit 0, no new failures vs main
  (comment-only diff must not alter any test outcome; the skip sites' behaviour is
  guarded by the existing cache EIP tests, which must pass unchanged).

**Acceptance:**
- `grep -c "log-policy: handler-owned" crates/camel-processor/src/cache_eip.rs`
  prints exactly `3`.
- `test "$(grep -c 'g:cache' crates/camel-processor/src/cache_eip.rs)" = 0`.
- `cargo test -p camel-processor` exit 0.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exit 0.
- `cargo fmt --check --all` exit 0.
- `git diff --stat` for this task shows only `crates/camel-processor/src/cache_eip.rs`
  with `5 insertions(+), 3 deletions(-)` (8 total changes: 2 hoisted markers + 1 in-place rename).

- [x] 1.1

### Task 1.2: Update the CONTEXT.md ADR-0012 census rows and prose to the verdict

**Files:**
- `crates/camel-processor/CONTEXT.md` (modified — 3 table rows + census prose
  paragraph)

**Steps:**
1. In `## ADR-0012 log-policy sites`, rewrite the census prose paragraph (lines ~265–273)
   so that: the totals sentence reads fourteen **(a) handler-owned** sites (eleven
   `warn!` + three `debug!` skips classified by bd rc-f62hz) + thirteen
   **system-broken** + one post-ack best-effort = 28; the two sentences that describe
   the three `g:cache` markers as "unclassified marker family (follow-up bd)" /
   "taxonomy meaning is unresolved" are replaced by the classification statement: the
   three `cache_eip.rs` skip sites are category (a) handler-owned (`debug!` — a skip is
   not a failure, the handler owns the Completed outcome; ADR-0012 Taxonomy row (a),
   bd rc-f62hz), markers renamed from the retired unclassified cache-skip family (do not
   keep the literal `g:cache` token in the rewritten prose).
2. Rewrite the three `cache_eip.rs` table rows (Category column and Annotation column,
   same `<marker> — <description>` format as every other row):
   - `fn write_back`, capacity-full skip → Category `(a) handler-owned`, Annotation
     `// log-policy: handler-owned` — cache at capacity, skipping write-back
   - `fn write_back`, oversized skip → Category `(a) handler-owned`, Annotation
     `// log-policy: handler-owned` — body exceeds `max_entry_bytes`, write-back skipped
   - `CacheService::run_miss`, capacity-full skip (stream write-back) → Category
     `(a) handler-owned`, Annotation `// log-policy: handler-owned` — cache at
     capacity, skipping write-back for stream
3. Keep row order, table format, file/symbol columns, and every other row untouched
   (same format, no re-census).

**Tests:** (executable spec — docs-only verification)
- `context_rows_match_source_markers`: setup = tasks 1.1 + step 1–2 applied → action =
  `grep -c '| (a) handler-owned |' crates/camel-processor/CONTEXT.md` → assert = prints
  exactly `14` (Category-column table rows only), and `test "$(grep -c 'g:cache'
  crates/camel-processor/CONTEXT.md)" = 0` → assert = true. (File-wide
  `grep -c "(a) handler-owned"` prints 16 — 14 rows + the two step-1 prose sentences —
  so it must not be used as the 14-check.)
- `context_census_totals_consistent`: setup = same → action = read the rewritten
  paragraph → assert = stated counts sum to the crate's actual marker count:
  `grep -rc "log-policy:" crates/camel-processor/src/ | awk -F: '{s+=$2} END {print s}'`
  prints `28`.

**Acceptance:**
- `cargo xtask lint-context-citations` exit 0.
- `cargo xtask lint-log-levels` exit 0.
- `git diff --stat -- crates/camel-processor/CONTEXT.md` shows ≤ 22 total changes
  (insertions + deletions: 3 table rows plus the census prose paragraph) and
  `crates/camel-processor/src/cache_eip.rs` is unchanged from task 1.1's acceptance
  state (each task is committed before the next task's acceptance runs).

- [x] 1.2
