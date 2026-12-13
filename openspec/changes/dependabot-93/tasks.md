# Tasks: dependabot-93

<!--
Single-phase change (design.md ## Phases: no decomposition). Flat tasks 1.1-1.4.
Lock-only delivery: NO source-file edits anywhere in this plan. A compile or
test failure is a scope-widening event: STOP, report the failing call sites,
do not fix (blessed proposal, "What Changes" + "Risk budget").
-->

**Environment (applies to EVERY cargo command in every task):** run from the
worktree root `/home/shared/rust-camel-worktrees/dependabot-93`, with
`CARGO_TARGET_DIR=/home/shared/tmp/dependabot-93/target`,
`TMPDIR=/home/shared/tmp`, `SCCACHE_CACHE_SIZE=12G`. Before the first compile
in a session, confirm `df -h /home/shared` reports ≥ 55 G free (sleep 120 and
re-check if not; never delete another mission's target). Record every command
plus its exit code in the task result — the park report is assembled from
these. **Approved override (conductor, 2026-12-13, Task 1.3):** for
`cargo test` runs, `TMPDIR=/tmp/nix-shell.4wYK7X/opencode` (ext4) replaces
`TMPDIR=/home/shared/tmp` — that mount is ntfs3 `windows_names` and rejects
POSIX-filename test fixtures (EINVAL on `weird\..\name.md`,
`skills_extension_test.rs:755`); `CARGO_TARGET_DIR` stays on /home/shared.

## Cargo.lock

### Task 1.1: Move the four lock targets

**Files:**
- `Cargo.lock` (modified)

**Steps:**
1. Record the before-versions into the task result: `rmcp 3.12.1`,
   `surrealdb 4.0.2`, `serde 1.0.229` (+ `serde_core 1.0.229`),
   `rand 0.10.4` of the three lock entries `rand 0.8.8 / 0.9.5 / 0.10.4`,
   and the two lock entries `jsonwebtoken 10.4.0 / 11.1.0`.
2. Capture the base package set before touching the lock (must exit 0; keep
   the file):
   `cargo metadata --locked --format-version 1 | jq -r '.packages[]|"\(.name) \(.version)"' | sort > base-pkgs.txt`
3. Run exactly these four commands, in this order, from the worktree root:
   `cargo update -p rmcp@3.12.1 --precise 3.13.0`
   `cargo update -p surrealdb@4.0.2 --precise 4.1.0`
   `cargo update -p serde@1.0.229 --precise 1.0.230`
   `cargo update -p rand@0.10.4 --precise 0.10.5`
   Each must exit 0. If any fails, STOP and report the resolver error.
4. Evidence by observation - all three go into the task result and the park:
   - `git diff --stat Cargo.lock` and the full `git diff Cargo.lock`,
     including the header line;
   - `cargo metadata --locked --format-version 1 > /dev/null` - record the
     exit code;
   - the package-set delta:
     `cargo metadata --locked --format-version 1 | jq -r '.packages[]|"\(.name) \(.version)"' | sort > moved-pkgs.txt`
     then `diff base-pkgs.txt moved-pkgs.txt`.
   Do NOT assert counts, a touched-record count, identity-field equality or
   dep-ref rewrite lists. Cargo owns the dependency-list rewrites.
5. Stop rule, judged by READING the package-set diff (never by a parser):
   every listed name@version change must be inside {`rmcp`, `rmcp-macros`,
   `serde`, `serde_core`, `serde_derive`, `rand 0.10.x`, `surrealdb*`,
   `surrealmx`} or be the removal of `jsonwebtoken 10.4.0`; and no name from
   the deny set (`wasmtime*`, `pulley*`, `wiggle*`, `cranelift*`,
   `wasmparser`, `wasm-encoder`, `wasm-compose`, `wasm-metadata`,
   `wasmprinter`, `wit-*`) may appear. Anything else: STOP and park
   `unexplained-drift` with the diff.
6. Compose the jsonwebtoken evidence for the park:
   `cargo tree --locked -p camel-component-surrealdb -i jsonwebtoken -e features`
   must exit 0. The native build must still select `aws_lc_rs`; if the tree
   names `rust_crypto` for the native build, STOP and escalate (ADR-level).
7. Commit the lock by explicit path and verify the commit is lock-only:
   `git add Cargo.lock && git commit -m "chore(deps): bump rmcp, surrealdb, serde, rand" -- Cargo.lock`
   then `git show --stat HEAD` must print exactly one file, `Cargo.lock`.

**Tests:**
- `lock-target-versions`: after step 3, `grep -A1 'name = "rmcp"' Cargo.lock`
  shows `3.13.0`; `surrealdb` shows `4.1.0`; `serde` shows `1.0.230`; `rand`
  shows three entries `0.8.8`, `0.9.5`, `0.10.5`.
- `metadata-locked`: `cargo metadata --locked --format-version 1` exits 0 on
  the moved lock.
- `package-set-delta`: `diff base-pkgs.txt moved-pkgs.txt` names only entries
  inside the step-5 families and no deny-set name - asserted by reading the
  diff, whose full text is pasted in the task result.
- `lock-only-commit`: `git show --stat HEAD` prints exactly `Cargo.lock`.
- `rand-ambiguity`: step 3's fourth command uses `-p rand@0.10.4` (version
  qualified); a bare `-p rand` is ambiguous with three majors and fails this
  task's review.
- `jwt-backend`: `cargo tree --locked -p camel-component-surrealdb -i jsonwebtoken -e features`
  exits 0 and its output names `aws_lc_rs`; `rust_crypto` may appear only on
  wasm-target deps. `rust_crypto` on the native build fails the task.

**Acceptance:**
- All four `cargo update` commands exit 0.
- `cargo metadata --locked` exits 0.
- The package-set diff contains no change outside the authorized families and
  no deny-set name; the full diff, the `git diff Cargo.lock` and the
  `git diff --stat` are in the park.
- The `cargo tree ... -i jsonwebtoken -e features` output is in the park and
  the native backend is `aws_lc_rs`.
- Commit contains exactly `Cargo.lock`.
- Commit subject <= 72 chars.

- [x] 1.1

## Compile proof

### Task 1.2: Locked compile proof for both consumers

**Files:**
- none (verification-only task; a failure here is a STOP-and-report event, not
  a fix)

**Steps:**
1. Record the toolchain: `rustc --version` (and `rustup toolchain list` if
   rustup exists). If toolchain `1.97.0` is installed locally, run steps 2-3
   under it (`rustup run 1.97.0 cargo …` or `cargo +1.97.0 …`) and say so;
   otherwise run on the default stable and record its version — the
   workspace-wide MSRV floor check stays with CI under ADR-0095 either way.
2. `cargo check --locked -p camel-component-mcp --all-targets` — must exit 0.
   On compile errors: STOP, report the exact failing call sites
   (file:line + error), do NOT edit source.
3. `cargo check --locked -p camel-component-surrealdb --all-targets` — must
   exit 0. Same stop rule as step 2.
4. Record both exit codes and the rustc version used in the task result.

**Tests:**
- `mcp-compiles-locked`: lock at post-1.1 state →
  `cargo check --locked -p camel-component-mcp --all-targets` → exit 0.
- `surrealdb-compiles-locked`: lock at post-1.1 state →
  `cargo check --locked -p camel-component-surrealdb --all-targets` → exit 0.

**Acceptance:**
- Both check commands exit 0 with `--locked` (any "the lock file needs to be
  updated" error means the lock drifted — STOP and report).
- rustc version (and 1.97.0-vs-default note) recorded.

- [x] 1.2

## Suites

### Task 1.3: Consumer test suites (local surface; docker deferred to CI)

**Files:**
- none (verification-only task; a failure here is a STOP-and-report event, not
  a fix)

**Steps:**
1. `cargo test --locked -p camel-component-mcp` — own `tests/` suite plus
   `#[cfg(test)]` units. Must exit 0. Failures: STOP, report failing test
   names + assertion output; classify each as "version-behavior change" vs
   "flaky-infra" only in the report, do not patch tests.
2. `cargo test --locked -p camel-component-surrealdb --lib` — must exit 0.
   Same stop rule.
3. Note in the task result: the docker lanes (`integration-surreal` CI job,
   `itest-e2e`) are NOT run here — explicitly deferred to CI (mission order).

**Tests:**
- `mcp-own-suite-green`: lock at post-1.1 state →
  `cargo test --locked -p camel-component-mcp` → exit 0, test summary line
  shows 0 failed.
- `surrealdb-lib-green`: lock at post-1.1 state →
  `cargo test --locked -p camel-component-surrealdb --lib` → exit 0, test
  summary line shows 0 failed.

**Acceptance:**
- Both test commands exit 0; failing counts are 0.
- CI-deferral sentence present in the task result.

- [x] 1.3

## Order gates

### Task 1.4: The five order gates

**Files:**
- none (verification-only task)

**Steps:**
1. `cargo xtask lint-publish-cycles` — must exit 0.
2. `cargo xtask lint-component-deps` — must exit 0.
3. `cargo xtask schema --check` — must exit 0.
4. `cargo fmt --check --all` — must exit 0.
5. `cargo clippy -p camel-component-mcp -p camel-component-surrealdb
   --all-targets -- -D warnings` — must exit 0.
6. Copy the three ADR-trigger answers into the task result (they must reach
   the park report):
   - MSRV floor: cite Task 1.2 step 1 evidence (rustc version used, 1.97.0
     availability).
   - Feature removal: none — no manifest touched; features probed in design
     (rmcp 5/5, surrealdb 4/4 survive).
   - Sandbox posture: cite Task 1.1 step 4's package-set diff (read, not
     parsed) and state that it names no deny-set family.
7. State the terminal handoff in the task result: with all evidence recorded,
   the mission **parks at the merge gate**; bd `rc-2a6pf` stays open; no
   merge, no push, no archive from this mission (the master conductor and the
   human own the squash-merge decision).
8. Record all five gate exit codes in the task result (the park gate table is
   assembled from them). Any non-zero exit: STOP and report the gate output;
   pre-existing-failure claims require showing the same failure on `main`.

**Tests:**
- `gate-exit-codes`: steps 1-5 as run → each command's exit code is 0.
- `adr-triggers-stated`: step 6 → task result contains the three answers,
  each citing its evidence task.
- `park-handoff-stated`: step 7 → task result states park-at-merge-gate, bd
  `rc-2a6pf` open, no merge/push/archive.

**Acceptance:**
- All five gates exit 0; the five exit codes appear in the task result.
- The three ADR-trigger answers appear in the task result with citations.
- The terminal-handoff sentence appears in the task result.

- [x] 1.4
