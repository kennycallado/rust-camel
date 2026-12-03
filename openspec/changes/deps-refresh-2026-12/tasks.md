# Tasks: deps-refresh-2026-12

Single-phase change (design.md has no `## Phases` section). Task order is the
implementation order; tasks 1.6 and 1.7 run last because the floor audit and
the integration sweep need the complete tree.

## Dependency manifests and lockfile

### Task 1.1: Verify the applied bump state (manifests + lock hygiene)

**Files:**
- `Cargo.toml` (modified — already applied, verify only)
- `crates/components/camel-ws/Cargo.toml` (modified — already applied, verify only)
- `crates/components/camel-http/Cargo.toml` (modified — already applied, verify only)
- `crates/components/camel-component-mcp/Cargo.toml` (modified — already applied, verify only)
- `Cargo.lock` (modified — already applied, verify only)

**Steps:**
1. Verify root `Cargo.toml` contains exactly `getrandom = "0.4"` and
   `redb = "5"` and that both `wasmtime` lines are byte-identical to `main`
   (`git diff main -- Cargo.toml` shows only the two bump lines).
2. Verify the three component manifests contain
   `axum-server = { version = "0.9", features = ["tls-rustls"] }` (caret
   pin, never a `>=0.8, <0.10` range).
3. Verify lock hygiene against `main`:
   `diff <(git show main:Cargo.lock | awk '/^name = "wasmtime"$/{f=1} f&&/^$/{exit} f') <(awk '/^name = "wasmtime"$/{f=1} f&&/^$/{exit} f' Cargo.lock)`
   must be empty; same for the `wasmtime-wasi` block. Record both results.
4. Verify `Cargo.lock` resolves `redb 5.0.1`, `axum-server 0.9.2`, and a
   `getrandom 0.4.3` entry reached from `camel-integration-test`
   (`grep -A1 '^name = "redb"' Cargo.lock` etc.); the pre-existing
   `getrandom 0.2.17` / `0.3.4` transitive entries remain.
5. Confirm the only lock drift beyond the three bumps is the two dev-tooling
   edges (`prost-build`, `prost-derive` → `itertools 0.14.0`; both itertools
   major entries remain present) and record it in the task report.

**Tests:** (verification commands, expected outputs)
- `wasmtime-block-unchanged`: setup = worktree at task start → run the two
  `diff <(...)` block comparisons from step 3 → assert both exit 0 with empty
  output.
- `bump-versions-resolved`: setup = step 4 state → grep `Cargo.lock` → assert
  `redb` = `5.0.1`, `axum-server` = `0.9.2`, a `getrandom` = `0.4.3` entry
  exists, `wasmtime` = `49.0.7` single entry.
- `caret-pin-no-range`: grep the three component manifests for
  `axum-server = { version = "0.9"` → assert all three match and none
  contains `>=0.8`.

**Acceptance:**
- `git -C <worktree> diff main -- Cargo.toml` shows exactly 2 changed lines
  (getrandom, redb).
- Both wasmtime lock-block diffs exit 0.
- The three caret pins verified.
- Task report lists the per-package versions found in `Cargo.lock`.

- [x] 1.1

### Task 1.2: Cherry-pick pr-78 and pr-79, restore the wasmtime-wasi rand edge

**Files:**
- `.github/workflows/*.yml` (modified — via cherry-pick of `3775738a`)
- `Cargo.lock` (modified — via cherry-pick of `57f87426` + manual edge restore)

**Steps:**
1. From the worktree root run
   `git -C <worktree> cherry-pick 3775738a` (pr-78, 22 workflow files only).
   On conflict: stop and report `conflict: pr-78` with the conflicted paths —
   do not resolve by hand.
2. Run `git -C <worktree> cherry-pick 57f87426` (pr-79, `Cargo.lock` only).
   A `merge-tree` pre-check at the blessed HEAD found exactly ONE expected
   conflict: the `prost-derive 0.14.6` block's `itertools` edge (pr-79 side
   `0.15.0` vs prepared `0.14.0`). Taking pr-79's edge there is explicitly
   allowed. Resolve by taking the cherry-picked version for the 24 group
   entries, then re-concile the three bumps by running
   `cargo metadata --format-version 1 > /dev/null` (never
   `cargo update --workspace` — that re-resolves the whole graph and
   reintroduces wasmtime edge drift). If the conflict touches
   `redb`/`getrandom`/`axum-server`/`wasmtime`/`wasmtime-wasi` entries,
   stop and report `conflict: pr-79-bump-entries` instead of resolving. Any
   conflict NOT identifiable as one of the 24 group entries, the bump
   entries, or the allowed `prost-derive` itertools edge → stop and report
   `conflict: pr-79-unclassified` — default to stop, never improvise.
3. Restore the rand 0.10.3 state (amendment-1 guard). pr-79 bumps the rand
   package entry 0.10.3 → 0.10.4 AND re-points the wasmtime-wasi edge.
   Restoring only the edge line leaves the `0.10.4` package entry dangling
   and cargo re-adds the edge (verified in a scratch reproduction). Restore
   the COMPLETE `[[package]] rand` block `version = "0.10.3"` (with its
   checksum and dependency list) from `main`'s lock, delete pr-79's
   `rand 0.10.4` package block, and revert EVERY `"rand 0.10.4"` edge
   reference in the lock back to `"rand 0.10.3"` (grep for all of them).
   Then run `cargo metadata --locked --format-version 1 > /dev/null` to
   confirm the lockfile is self-consistent under `--locked` (if `--locked`
   fails, the lock disagrees with the manifests — stop and report
   `lockguard: rand-inconsistent`).
4. Re-run the wasmtime/wasmtime-wasi block diffs from task 1.1 step 3 — both
   must still exit 0 against `main`.
5. Verify the three bump versions from task 1.1 step 4 still hold
   (redb 5.0.1, axum-server 0.9.2, getrandom 0.4.3 reachable from
   camel-integration-test).
6. Record in the task report: the cherry-picked commit SHAs (they will be
   `git log --oneline` entries referencing `3775738a` / `57f87426`) and the
   final `git diff main -- Cargo.lock --stat` summary.

**Tests:** (verification commands, expected outputs)
- `pr78-workflows-only`: `git show <pick-sha> --stat` → assert only
  `.github/workflows/*.yml` paths (22 files) in the first pick.
- `rand-fully-restored`:
  `awk '/^name = "wasmtime-wasi"$/{f=1} f&&/^$/{exit} f' Cargo.lock | grep 'rand 0.10.3'`
  → assert match; `grep -c '"rand 0.10.4"' Cargo.lock` → assert 0 (no edge
  references anywhere); scan ALL `[[package]] name = "rand"` blocks (there
  are several rand majors — do NOT stop at the first; e.g. rand 0.8.8
  exists) → assert exactly one block at `version = "0.10.3"` and none at
  `0.10.4`;
  `cargo metadata --locked --format-version 1 > /dev/null` → exit 0.
- `wasmtime-blocks-still-unchanged`: same two block diffs as 1.1 → assert
  both exit 0 after the picks.
- `bumps-survive-the-pick`: same three greps as 1.1 step 4 → assert same
  versions.

**Acceptance:**
- Both cherry-picks landed without hand-resolved semantic conflicts (any
  resolution is lock-entry reconciliation only, documented in the report).
- rand fully restored: single `0.10.3` package block, zero `0.10.4`
  references, `cargo metadata --locked` exits 0.
- wasmtime/wasmtime-wasi blocks byte-match `main`.
- The only pr-79 conflict resolution beyond group entries was the allowed
  `prost-derive` itertools edge, if it occurred (documented).

- [x] 1.2

## camel-core (redb 5 migration)

### Task 1.3: Drop the redb 5 range turbofish and pin both range-semantics tests

**Files:**
- `crates/camel-core/src/cache/redb.rs` (modified)
- `crates/camel-core/src/idempotent/redb_repository.rs` (modified — test module only)

**Steps:**
1. In `crates/camel-core/src/cache/redb.rs` `invalidate_prefix` (~line 572),
   change
   `.range::<&str>((Bound::Included(prefix.as_str()), upper_ref))` to
   `.range((Bound::Included(prefix.as_str()), upper_ref))` — drop only the
   `::<&str>` turbofish. The tuple stays: `(Bound<KR>, Bound<KR>)` is a
   valid `KeyRange` impl in redb 5.0.1. Update the comment above the call to
   say the bounds and semantics are unchanged from the redb 4 call.
2. In `crates/camel-core/src/idempotent/redb_repository.rs`, add a
   test-only helper inside `impl RedbIdempotentRepository` guarded by
   `#[cfg(test)]`:
   `fn test_range_keys(&self, start: std::ops::Bound<&str>, end: std::ops::Bound<&str>) -> Result<Vec<String>, CamelError>`
   — opens a read txn over `KEYS_TABLE` (the file-private
   `TableDefinition<&str, ()>`), calls `.range((start, end))` (no turbofish),
   collects `k.value().to_string()` in table order, maps errors to
   `CamelError::Io(format!("redb range: {e}"))` exactly like the existing
   error paths in that file. This is `cfg(test)`-only; no production range
   API is added.
3. In `crates/camel-core/src/idempotent/redb_repository.rs`'s existing
   `mod tests` (it already has the `new_repo(tmp)` helper and
   `use tempfile::tempdir`), add the prescribed test.
4. In `crates/camel-core/src/cache/redb.rs`'s existing `mod tests` (it
   already has `new_repo(tmp, token)` building a `RedbCacheRepository` with
   defaults), add the prescribed test.
5. Run the tests, then `cargo fmt -p camel-core` and
   `cargo clippy -p camel-core --all-targets -- -D warnings`; fix anything
   they flag in the touched files only.

**Tests:** (executable specs)
- `redb_repository_range_semantics_unchanged`: setup = `tempdir()` +
  `new_repo(&dir)` (existing test helper, `JournalDurability::Immediate`),
  then `repo.add("a").await?`, `repo.add("b").await?`, `repo.add("c").await?`
  (the `IdempotentRepository::add` trait method already in scope in that
  test module) → action =
  `repo.test_range_keys(Bound::Included("a"), Bound::Excluded("c"))?` →
  assert = the returned Vec is exactly `["a", "b"]` (inclusive lower bound
  keeps `a`, exclusive upper bound drops `c`, table order preserved).
  command = `cargo test -p camel-core --lib redb_repository_range_semantics_unchanged`;
  expected = the run reports exactly this one test executed and passed
  (assert the `1 passed` line, not just exit 0).
- `cache_redb_range_semantics_unchanged`: setup = `tempdir()` +
  `new_repo(&dir, token)` (existing test helper), then
  `repo.set("ns:", ...)` , `repo.set("ns:a", ...)`, `repo.set("ns;", ...)`
  via the `CacheRepository::set` trait method already used by sibling tests
  (match their exact argument shape — copy the `set` call form from the
  nearest existing test such as the `repo.get("k")` ones) → action =
  `repo.invalidate_prefix("ns:").await?` → assert = returned count is `2`
  and `repo.get("ns;").await?` is `Some` while `repo.get("ns:")` and
  `repo.get("ns:a")` are `None` (successor-bound upper limit preserved:
  `ns;` survives, everything under `ns:` dies).
  command = `cargo test -p camel-core --lib cache_redb_range_semantics_unchanged`;
  expected = the run reports exactly this one test executed and passed
  (assert the `1 passed` line).

**Acceptance:**
- `cargo test -p camel-core --lib` exits 0.
- The two prescribed test names exist and pass.
- `git diff` on `redb_repository.rs` touches only the test module and the
  `#[cfg(test)]` helper (zero production-line changes there).
- `git diff` on `cache/redb.rs` shows the turbofish drop + comment +
  the new test — nothing else.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-core` exits 0.

- [x] 1.3

## camel-integration-test (getrandom 0.4)

### Task 1.4: Pin the getrandom 0.4 run-id test

**Files:**
- `crates/camel-integration-test/src/namespace.rs` (modified — test module only)

**Steps:**
1. Append a `#[cfg(test)] mod tests` block at the end of
   `crates/camel-integration-test/src/namespace.rs` (the file currently has
   none) containing the prescribed test. The file imports getrandom only
   inside `generate_run_id`; the test needs no new `use` beyond
   `super::generate_run_id` and `super::is_valid_run_id` (the existing
   private helper) if desired — prefer asserting the shape directly.
2. Run the test, then `cargo fmt -p camel-integration-test` and
   `cargo clippy -p camel-integration-test --all-targets -- -D warnings`;
   fix anything they flag in the touched file only.

**Tests:** (executable specs)
- `getrandom_fill_still_yields_four_bytes`: setup = none (pure function) →
  action = call `super::generate_run_id()` three times, also call
  `super::mint_namespace("it", &run_id, 1)` with the first id → assert =
  each run_id `len() == 8`, all bytes in `0-9a-f` (i.e.
  `is_valid_run_id(&run_id)` is true), and `mint_namespace` accepts the id
  (returns `Ok`, pinning the eight-hex contract end-to-end). Do NOT claim
  the not-all-equal assert proves CSPRNG use — the shape check is
  deterministic; keep it only as a light non-constant sanity check, without
  CSPRNG wording.
  command = `cargo test -p camel-integration-test --lib getrandom_fill_still_yields_four_bytes`;
  expected = the run reports exactly this one test executed and passed
  (assert the `1 passed` line).

**Acceptance:**
- The prescribed test name exists and passes.
- Production code in `namespace.rs` is untouched (`git diff` shows only the
  new test module).
- `cargo clippy -p camel-integration-test --all-targets -- -D warnings`
  exits 0.
- `cargo fmt --check -p camel-integration-test` exits 0.

- [x] 1.4

## camel-component-http (docs)

### Task 1.5: Document the shutdown contract in the camel-http crate docs

**Files:**
- `crates/components/camel-http/src/lib.rs` (modified — module docs only)

**Steps:**
1. `crates/components/camel-http/src/lib.rs` currently has NO module docs
   (verified: zero `//!` lines; the file starts with `pub mod`). Create a
   module doc block at the very top of the file (before the first `pub mod`)
   containing a `# TLS and graceful shutdown` section.
2. Add exactly this contract (plain prose, no guarantees beyond the code):
   stopping the camel process triggers HTTP server shutdown via the CLI's
   settle path (`ServerRegistry::settle_all`): the listener closes FIRST,
   before the wait for connections begins — not "immediately on signal",
   and not on route-level stop. Connections that finished the TLS handshake
   have their in-flight requests drained; axum sets no drain deadline, and
   camel-cli bounds its own settle wait, so a response may be truncated
   when the budget expires (no completion promise). Idle keep-alive
   connections and connections still in TLS handshake are closed (since
   axum-server 0.9 a cancelled handshake fails at connect, which is safe
   for proxies to retry). Removing one of several routes does not close
   the shared listener. For rolling updates use a kubernetes `preStop`
   delay to reduce rollout risk. Reference the axum-server 0.9 behavior
   change in one sentence.
3. Run `cargo fmt -p camel-component-http` and
   `cargo clippy -p camel-component-http --all-targets -- -D warnings`.
4. Run `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-component-http
   --no-deps` — the doc build must be warning-free (module docs are part of
   the crate page).

**Tests:** (verification commands)
- `doc-build-clean`: `RUSTDOCFLAGS="-D warnings" cargo doc -p
  camel-component-http --no-deps` → exit 0.
- `contract-present`: grep the module docs for `graceful shutdown` and
  `preStop` → both found in `crates/components/camel-http/src/lib.rs` top
  docs.

**Acceptance:**
- Module docs contain the contract verbatim-equivalent (no invented
  guarantees: nothing about zero-loss, nothing about drain deadlines that
  do not exist).
- `git diff` touches only module docs in that file.
- rustdoc leg exits 0 with `-D warnings`.
- `cargo fmt --check -p camel-component-http` exits 0.

- [x] 1.5

## MSRV floor verification

### Task 1.6: Static rust-version audit over the final resolved graph

**Files:**
- None modified (verification-only task; produces a report).

**Steps:**
1. Run `cargo metadata --locked --all-features --format-version 1 >
   /home/shared/tmp/deps-refresh/metadata-final.json` from the worktree
   root. Plain `cargo metadata` omits locked packages (a scratch check
   missed 13 of them); `--locked --all-features` covers the full graph
   (~1267 packages). This re-verification must not change `Cargo.lock`; if
   it does, stop and report `lockguard: metadata-drift`.
2. Audit every package in the final graph: parse
   `metadata-final.json`'s `packages[]`, read each package's
   `rust_version` field, and flag any package whose `rust_version` is
   greater than `1.96`. Join by name + version + source (not name alone).
   Packages with NO declared `rust_version` are reported as **unknown**,
   not as passes — the report must show the unknown count explicitly.
3. Cross-check the pr-79 delta specifically: list the packages that
   `git diff main -- Cargo.lock` changed (added or version-bumped) and
   confirm each appears in the audit as ≤ 1.96 (or explicitly unknown).
   Pay particular attention to any new transitive entries the group added
   (jiff, objc2, objc2-system-configuration, aws-sdk bumps, reqwest-family
   bumps).
4. Record in the task report: the full audit result (per-package declared
   floors, unknown count, flagged packages), the pr-79 delta list, and the
   note that the local environment has no rustup (nix toolchain 1.99.1), so
   CI's pinned `cargo check --workspace --locked` MSRV job (toolchain
   `1.96.0`, `.github/workflows/ci.yml`) remains the authoritative gate
   after push — and is pending at park.
5. If any package requires rustc > 1.96: STOP. Do not bump the workspace
   `rust-version` (ADR-0095 floor movement is owner policy — see rc-6yspc).
   Report `msrv-violation: <crate>-<version> needs <rustc>` and park the
   mission; the conductor splits that crate out of pr-79 per amendment 1.

**Tests:** (verification commands, expected outputs)
- `msrv-audit-pass`: the step-2 audit over all `packages[]` → assert zero
  packages with declared `rust_version > 1.96`, and the unknown-count is
  reported (unknowns are not failures but are not hidden).
- `pr79-delta-clean`: the step-3 cross-check → assert every changed package
  in the lock diff audits ≤ 1.96 or is explicitly reported unknown.
- `lock-untouched-by-audit`: `git status --short Cargo.lock` after the task
  → assert empty.

**Acceptance:**
- Audit report produced with per-package results.
- Zero `rust_version > 1.96` packages in the final graph, or a parked
  `msrv-violation` report naming the exact crates.
- `Cargo.lock` unmodified by this task.
- Report notes the no-rustup constraint and defers authority to CI's MSRV
  job.

- [x] 1.6

## Final integration verification

### Task 1.7: Lanes for every touched crate, workspace check, landing checklist

**Files:**
- None modified (verification-only task; produces the gate-table evidence
  the park note and the conductor's merge gate consume).

**Steps:**
1. Run the AGENTS.md `## COMPONENT LANES` `local` rows for every touched
   crate, from the worktree root with
   `CARGO_TARGET_DIR=/home/shared/tmp/deps-refresh/target`:
   - `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
   - `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`
     (second camel-core lane per AGENTS.md — camel-core holds code under
     test there)
   - `cargo test -p camel-integration-test`
   - `cargo test -p camel-component-ws`
   - `cargo test -p camel-component-http`
   - `cargo test -p camel-component-mcp`
   Long rows run in the background and are polled in-turn; record each
   exit code.
2. Run `cargo test -p camel-core` (full crate: lib + tests/, not just
   `--lib`) and `cargo check --workspace --all-targets` (same target dir,
   background + poll) — proposal acceptance criteria.
3. Final locked lockfile check: `cargo metadata --locked
   --format-version 1 > /dev/null` exits 0; then assert from `Cargo.lock`:
   redb = 5.0.1, axum-server = 0.9.2, a getrandom 0.4.3 entry reached from
   camel-integration-test (direct workspace edge), wasmtime = 49.0.7 as the
   ONLY wasmtime major, wasmtime-wasi = 49.0.7, and no new duplicate
   version lines for the three manually bumped crates (getrandom,
   axum-server, redb) vs `main` — scoped exactly like the proposal's
   duplicate guard. pr-79 legitimately introduces coexistence (e.g. jiff /
   jiff-core / jiff-static new entries); report that coexistence list
   separately as expected pr-79 content, not as a violation.
4. Record the per-leg exit codes as the gate-table evidence for the park
   note, plus the per-PR mapping handoff: for each of the five PRs, the
   exact dependency version now on the branch and its source (cherry-pick
   SHA or "equivalent manual bump"), and the pr-83 deferral (rc-6yspc).
   The full `bash scripts/gates-local.sh` sweep and the merge gate remain
   the conductor's STAGE 4 duty (transient systemd unit, polled in-turn) —
   this task produces the lane/check evidence, not the merge verdict.
5. Landing checklist (record in the task report): the changelog note
   required by amendment 2 — "axum-server 0.9: on graceful stop, TLS
   connections still in handshake are closed immediately instead of being
   completed and then dropped unserved. In-flight requests still drain.
   Clients see a connect-phase error, which is safe to retry." — must
   appear in the body of the final landing commit (the conductor composes
   it at merge; this report is its source), and the park note must list the
   five PRs (78, 79, 80, 81, 82) the owner should close as superseded.

**Tests:** (verification commands, expected outputs)
- `hexagonal-lane-green`: `cargo test -p camel-core --test
  hexagonal_architecture_boundaries_test` → exit 0.
- `sql-deadline-lane-green`: `cargo test -p camel-test --features
  integration-sql --test sql_deadline_ordering` → exit 0.
- `component-lanes-green`: the four component `cargo test -p ...` rows →
  each exit 0.
- `camel-core-full-green`: `cargo test -p camel-core` → exit 0.
- `workspace-check-clean`: `cargo check --workspace --all-targets` → exit 0.
- `locked-final-state`: `cargo metadata --locked --format-version 1 >
  /dev/null` → exit 0; the step-3 version asserts all hold.

**Acceptance:**
- All six lane/test rows exit 0 (or the mission parks with the failing leg
  named).
- `cargo check --workspace --all-targets` exits 0.
- Locked lockfile check passes with the exact expected versions.
- Gate-table evidence recorded per leg.
- Per-PR mapping + pr-83 deferral + landing checklist (changelog note text +
  superseded-PR list) present in the task report.

- [x] 1.7
