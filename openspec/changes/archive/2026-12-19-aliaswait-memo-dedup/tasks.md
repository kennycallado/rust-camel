# Tasks: aliaswait-memo-dedup

Single phase, one crate (`xtask`). All code in
`scripts/xtask/src/lint_unbounded_wait.rs`; tests join the existing
`mod tests` at the bottom of that file. Spec home: delta
`specs/test-determinism/spec.md` (ADD-only requirement "Unbounded-wait
lint candidate machinery stays finite, deduplicated, and leak-free").

## xtask lint-unbounded-wait resolver

### Task 1.1: Visited-state memo for `expand_inner` (+ instrumented counter)

**Files:**
- `scripts/xtask/src/lint_unbounded_wait.rs` (modified)

**Steps:**
0. Extend the existing explicit test-module import list
   (`use super::{Imports, expand_readings, ...};` inside `mod tests`,
   currently `use super::{RATCHET_FILE, Report, ScanError, run,
   scan_source};`) with what the new tests need — no glob imports
   (`lint-glob-imports` gate).
1. Add a test-gated invocation-local counter next to `expand_inner`:
   `#[cfg(test)] thread_local! { static EXPAND_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }`.
   In `expand_readings`, reset it at entry
   (`#[cfg(test)] EXPAND_CALLS.with(|c| c.set(0));` — the invocation
   boundary, per-thread, so concurrent tests never cross-count). In
   `expand_inner`, increment at the top
   (`#[cfg(test)] EXPAND_CALLS.with(|c| c.set(c.get() + 1));`).
2. Change the memo type in `expand_readings` (L633) and `expand_inner`
   (L652) to
   `HashMap<(String, Vec<String>), Vec<(String, Option<usize>)>>` — key
   is `(path, visited_sorted)`, where `visited_sorted` is the visited
   set as a sorted `Vec<String>` (membership, not order, drives cycle
   truncation).
3. In `expand_inner`: look up by the full key at entry (build
   `visited_sorted` once from `visited`); keep the cycle-truncation
   early return (L667–671) BEFORE any insert — it stays O(1), uncached;
   after computing `result`, insert unconditionally under the current
   `(path, visited_sorted)` key. Delete the `visited.is_empty()` guard
   and its comment (L773–778).
4. Update the `expand_readings` / `expand_inner` doc comments: memo is
   keyed by path + branch-local visited set, served at every depth,
   local to a single expansion call (never shared across test fns).

**Tests:** (in `mod tests`, same file)
- `expand_memo_serves_repeated_states_linear`: build one `Imports` with
  `named`: `a1 → [a2, a2]`, `a2 → [a3, a3]`, …, `a11 → [a12, a12]`,
  `a12 → [tokio::time::timeout, tokio::time::timeout]` (two LITERALLY
  identical edges per entry — synthetic multimap, no source parse) →
  call `expand_readings("a1", &[], &top, &[])` — NO `::t` suffix:
  `expand_inner` appends the input suffix to every alias target, so
  `"a1::t"` would yield `tokio::time::timeout::t` (the fixture asserts
  the bare-target reading) → IMMEDIATELY after that call (before any
  other `expand_readings` runs — the counter resets at each entry)
  read the counter via `EXPAND_CALLS.with(Cell::get)` and assert it is
  `<= 4 * 12 + 32` (pre-fix it is ~2^13−1 = 8191, so this FAILS before
  the fix); then build a one-edge control (`a1 → [tokio::time::timeout,
  tokio::time::timeout]`), call `expand_readings("a1", ...)` on it,
  and assert the 12-edge result equals the control result exactly:
  `[("tokio::time::timeout", None)]` (memoization adds no spurious
  readings).
- `expand_memo_reconvergence_yields_both_readings`: build one
  `Imports` with `named`: `r → [a, x]`, `a → [x]`, `x → [a]` → call
  `expand_readings("r::t", &[], &top, &[])` → assert the sorted
  readings equal `[("a::t", None), ("x::t", None)]` — `x::t` is
  computed under visited `{r,a}` (truncating to `a::t`) and under
  `{r}` (truncating to `x::t`); a path-only cache serves the first
  result for both visits and yields `[("a::t", None)]` only, so this
  pins visited-state keying (guards the fix design; passes pre-fix
  trivially since no cache exists).

**Acceptance:**
- `cargo test -p xtask expand_memo` passes both tests.
- The two new tests fail only as specified: the linear-bound test
  fails on the pre-fix code (verify with `git stash` of the impl or by
  writing tests first — worker must run the tests against unmodified
  `expand_inner` BEFORE step 2 to confirm the linear-bound assertion
  fails, then implement).
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- No `unwrap()` introduced (`cargo xtask lint-unwrap` exits 0).

- [x] 1.1

### Task 1.2: Dedup `candidates()` at every exit by (path, kind, origin), greatest depth kept

**Files:**
- `scripts/xtask/src/lint_unbounded_wait.rs` (modified)

**Steps:**
0. Extend the explicit `mod tests` import list as needed for the new
   tests (e.g. `TIMEOUT_TARGETS` if asserted against) — no glob
   imports.
1. Add a module-level helper near `Candidate` (L368):
   `fn dedup_candidates(candidates: Vec<Candidate>) -> Vec<Candidate>`
   — single order-preserving pass with
   `HashMap<(String, u8, bool), usize>` mapping identity key → index in
   the output vec. Identity: `(path, discriminant, from_body_top_or_chain)`
   where discriminant distinguishes Named/Glob/Literal/Local/
   BareArtifact (small match-based `u8`, no `derive(PartialEq)` needed).
   On a repeat identity: if both are depth-bearing (`Named` or `Glob`),
   overwrite the stored candidate's depth with `max(stored, new)`; if
   the stored one is not depth-bearing, keep it. Never collapse
   different paths or different kinds/origin flags.
2. Apply it at ALL THREE exits of `candidates()` (L930): the body_top
   terminal return (L967–968: `return dedup_candidates(result);`), the
   chain terminal return (L985–986: same), and the final return
   (L1006: `dedup_candidates(result)`).
3. Update the `candidates()` doc comment: identical readings dedup to
   one candidate with the innermost depth retained; conflicting
   readings are untouched.

**Tests:** (in `mod tests`, same file)
- `shadow_duplicate_alias_bounds_without_overreport`: source with the
  cross-scope shadow-duplicate —
  `mod tests { use tokio::time::timeout as tt; mod deep { use
  tokio::time::timeout as tt; #[tokio::test] async fn t() { let v =
  tt(d, async { rx.recv().await }).await; } } }` → `findings(src)` →
  assert empty (rule 1 binds after dedup). FAILS before the fix
  (pre-fix: two Named candidates, `named.len() == 2`, finding reported
  at the `recv().await` line).
- `conflicting_duplicate_alias_still_reports`: same nesting but the
  inner scope aliases a NON-target
  (`use std::fake::timeout as tt;` in `deep`, tokio alias in `tests`) →
  `findings(src)` → assert it equals the `recv().await` line vec
  (conflicting different-path Named readings never bound). Passes
  before and after (guards dedup from over-collapsing).
- `dedup_keeps_greatest_depth_for_identical_readings`: direct unit
  test on `dedup_candidates` — construct two `Candidate`s with the
  SAME path, same kind (`Named`), same origin flag
  (`from_body_top_or_chain: true`), depths 1 then 2, in that order →
  assert the output is ONE candidate whose depth is 2 (first-wins
  would keep 1, so this pins greatest-depth retention directly, not
  only through the end-to-end fixture).

**Acceptance:**
- `cargo test -p xtask -- shadow_duplicate conflicting_duplicate
  dedup_keeps_greatest_depth` passes (single `--` separator; libtest
  OR-filters all — cargo rejects bare multi-positional filters; the
  first passes only after the fix, the other two before and after).
- Worker verifies the first test FAILS against unmodified
  `candidates()` before implementing (tests first).
- Existing aliaswait tests stay green: `cargo test -p xtask` exits 0.
- `cargo fmt --check --all` exits 0; `cargo clippy -p xtask
  --all-targets -- -D warnings` exits 0.

- [x] 1.2

### Task 1.3: No-leak regression for mod-in-fn imports (limitation pinned)

**Files:**
- `scripts/xtask/src/lint_unbounded_wait.rs` (modified — test + module doc only; NO collector change)

**Steps:**
0. Extend the explicit `mod tests` import list as needed for the new
   test — no glob imports.
1. Add the adversarial regression test (below) to `mod tests`. The
   collector (`BodyNestedCollector`) is deliberately NOT changed:
   direct `use` items of inline mods declared in a test fn body stay
   out of `body_nested` (the exclusion the blessed delta mandates).
2. Update the module doc `# Resolution` section: append two sentences —
   (a) alias expansion memoizes per visited state (path + branch-local
   visited set) within a single expansion; (b) `use` items directly
   inside an inline `mod` declared in a test fn body are intentionally
   not collected into the fn-wide candidate set: they bind only inside
   the mod, and admitting them would let a mod-local alias masquerade
   as an enclosing binding and suppress real findings (documented
   limitation, bd rc-jto7c).

**Tests:**
- `mod_local_alias_does_not_leak_into_enclosing_resolution`: source
  with a root test fn holding BOTH `use helpers::timeout as tt;`
  (fn-body top — `helpers` resolves to nothing in the file, so the
  reading stays the literal non-target `helpers::timeout`) AND
  `mod inner { use tokio::time as helpers; }` inside the same fn body,
  with the wait `let v = tt(d, async { rx.recv().await }).await;` →
  `findings(src)` → assert it equals the `recv().await` line vec: the
  mod-local alias MUST NOT rewrite `helpers::timeout` into
  `tokio::time::timeout` (which would let rule 1 suppress this real
  unbounded wait). Passes now; fails only if a future change leaks
  mod scopes into `body_nested`.

**Acceptance:**
- `cargo test -p xtask mod_local_alias` passes.
- No change to `BodyNestedCollector` (diff confirms: only the new test
  and the module-doc paragraph).
- `cargo fmt --check --all` exits 0.

- [x] 1.3

### Task 1.4: Docs scan + full xtask suite + ratchet evidence

**Files:**
- `scripts/xtask/src/lint_unbounded_wait.rs` (modified — doc comments only, if needed)
- specific doc files under `docs/` (modified — ONLY if the scan below finds a doc claiming memo/dedup/collector behavior; NEVER `docs/adr/**`)

**Steps:**
1. Tracked-doc scan, exact scope: `git grep -n "unbounded" -- docs
   CONTEXT-MAP.md` (tracked files only, worktree root). Exclusions:
   `docs/adr/**` (ADRs are out of bounds for this mission) and
   `docs/audits/**` (untracked by policy). For each hit CLAIMING
   memo/dedup/collector behavior of this lint, align that sentence
   with the blessed delta (memo keyed by visited state; identical
   readings dedup with innermost depth kept; mod-interior uses not
   collected) and record the file path in the task result. If no doc
   claims it, change nothing and record "no doc drift".
2. Run the worker-scope gates and record exit codes:
   `cargo fmt --check --all`, `cargo clippy -p xtask --all-targets --
   -D warnings`, `cargo test -p xtask`, `cargo xtask lint-unwrap`,
   `cargo xtask lint-unbounded-wait` (must stay at 0 unadjudicated
   findings — ratchet evidence; the ceiling file is NOT edited).

**Out of scope for workers (conductor-owned at the merge gate, mission order):**
the full local sweep `bash scripts/gates-local.sh` (transient unit,
polled in-turn, after `df -h /home/shared` shows >= 55 G free),
`openspec validate aliaswait-memo-dedup --type change --json`, the bd
deferral note on rc-jto7c, and the final report. Workers never touch
bd.

**Tests:**
- (no new tests; this task gates the worker-scope suite)

**Acceptance:**
- All five worker-scope commands exit 0; `cargo xtask
  lint-unbounded-wait` output shows 0 findings against ceiling 0.
- `scripts/xtask/ratchet-unbounded-wait.max` untouched (git diff empty
  for that file).
- Docs scan result recorded (edited paths or "no doc drift").

- [x] 1.4
