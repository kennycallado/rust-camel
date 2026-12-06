# Tasks: positioning-guard-roots

Single-phase change: one test file, one deliverable (guard roots extended +
non-vacuity proof). Spec coverage maps to the five sections of blessed
design.md, in order: root set + README inclusion, skip list unchanged,
implementation shape with `DirEntry::file_type` root pass and
`collect_hits`-owned sort, non-vacuity tests with red-first proof, gates.

**Command context (every cargo command in this task: steps 4 and 7, and the
pre-report fmt/clippy check):** run from the worktree root
`/home/shared/rust-camel-worktrees/positioning-guard-roots`, in the foreground
with a timeout of at least 3600000 ms (the first run is a cold camel-cli
build; never end the turn with it running), with this prefix on each command:
`CARGO_TARGET_DIR=/home/shared/tmp/positioning-guard-roots/target TMPDIR=/tmp`.
A worker shell does not inherit the conductor's `export`. The worker scope is
steps 1-7; step 8 is conductor-owned, do not run it.

## camel-cli guard test

### Task 1.1: extend walk roots + non-vacuity tests (red-first)

**Files:**
- `crates/camel-cli/tests/no_module_doc_claims_apache_camel.rs` (modified)

**Steps:**
1. Refactor: add `fn collect_hits(repo_root: &Path) -> Vec<String>` that runs
   the existing root loop and returns hits; move the `hits.sort()` call inside
   it (sorted return is now its contract). Rewrite
   `no_module_doc_claims_apache_camel()` to call it; the assert message string
   `positioning claim literals found (bd rc-y7wug, ADR-0046):\n{}` must remain
   byte-identical.
2. Add test `reports_hits_in_every_new_root_shape`: build a
   `tempfile::tempdir()` fixture tree (tempfile already a camel-cli
   dependency, `crates/camel-cli/Cargo.toml:45`, used by
   `compile_asset_test.rs`) with needle-bearing line-1 files at
   `examples/readme.md`, `docs/adr/0001-x.md`, `site/index.html`,
   `fuzz/fuzz_targets/x.rs`, `README.md` (tree root); needle-free filler
   (required, not optional: the fail-closed `walk` panics on a missing root,
   and the RED run still walks only these two roots)
   `crates/app/src/lib.rs`, `docs/src/guide.md`; needle-bearing prune probes
   `examples/app/guest/target/plant.md`, `fuzz/target/plant.md`.
3. Add test `empty_control_tree_reports_no_hits`: same tree shape (all six
   root directories and `README.md` present), no needles.
4. RED PROOF: `mkdir -p /home/shared/tmp/positioning-guard-roots`, then run
   `cd /home/shared/rust-camel-worktrees/positioning-guard-roots && CARGO_TARGET_DIR=/home/shared/tmp/positioning-guard-roots/target TMPDIR=/tmp cargo test -p camel-cli --test no_module_doc_claims_apache_camel 2>&1 | tee /home/shared/tmp/positioning-guard-roots/red-first-proof.txt`
   with the root list still `["crates", "docs/src"]` (pipeline exit status is
   `tee`'s — read the result from the file). The proof is valid only if the
   file shows `reports_hits_in_every_new_root_shape ... FAILED` with
   `assertion `left == right` failed`, `left: []`, and `right:` listing the
   five planted entries (a panic is NOT a valid red), plus control `ok`, repo
   test `ok`, and `test result: FAILED. 1 failed; 2 passed`. Both
   fixture tests live in this guard file, so the needle literals stay inside
   the existing allowlist entry
   `["crates","camel-cli","tests","no_module_doc_claims_apache_camel.rs"]` —
   do not touch `ALLOWLIST`.
5. GREEN: extend the root list in `collect_hits` to
   `["crates", "docs/src", "examples", "docs/adr", "site", "fuzz"]`, then add
   the root-markdown pass: `fs::read_dir(repo_root)` with the same
   fail-closed panic contract as `walk`, keep entries where
   `entry.file_type()` (a `DirEntry` method, NOT `Path::is_file`) reports a
   file and the path extension is `md`, scan each with the existing
   `scan_file`. `README.md` is included (design.md README decision).
6. Update the doc header in both places that name the roots, the summary
   sentence (lines 1-5) and the `- Roots:` bullet (lines 8-9): list all six
   roots plus the repo-root `*.md` files;
   delete the "Known blind spots by design (bd rc-0m11p)" line; keep the
   "Known limits" line (wrapped lines/case variants) unchanged. Do not change
   `NEEDLES`, `ALLOWLIST`, or the assert message.
7. Re-run the test binary: all three tests green. Run
   `cargo fmt --check --all` and
   `cargo clippy -p camel-cli --all-targets -- -D warnings`; fix findings.
8. Conductor-owned STAGE 4 verification (recorded in the park gate table):
   `openspec validate positioning-guard-roots --type change --json` (cwd
   worktree); `bash scripts/gates-local.sh` under
   `systemd-run --user --unit=gates-positioning-guard-roots --collect`,
   polled to exit in the same turn, with
   `CARGO_TARGET_DIR=/home/shared/tmp/positioning-guard-roots/target` and
   `TMPDIR=/tmp`; camel-cli lane
   `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast`.

**Tests:**
- `reports_hits_in_every_new_root_shape`: tempdir tree as in step 2 →
  `collect_hits(tmp.path())` → `assert_eq!(collect_hits(tmp.path()), ["README.md:1", "docs/adr/0001-x.md:1", "examples/readme.md:1", "fuzz/fuzz_targets/x.rs:1", "site/index.html:1"])`
  (assert_eq! so the RED output prints both sides); neither `target/plant.md`
  probe appears (both sit under walked roots, so only the `target` name prune
  keeps them out). Expected: FAIL before step 5 (red proof), PASS after.
- `empty_control_tree_reports_no_hits`: same tree shape, no needles →
  `collect_hits(tmp.path())` → empty. Expected: PASS before and after step 5
  (control).
- `no_module_doc_claims_apache_camel` (existing): real repo tree →
  `collect_hits` → empty. Expected: PASS before and after (probe: zero hits
  on extended roots, design.md).

**Acceptance:**
- `cargo test -p camel-cli --test no_module_doc_claims_apache_camel` exits 0
  with all three tests present.
- `/home/shared/tmp/positioning-guard-roots/red-first-proof.txt` exists and
  shows the failing run before step 5, with `left: []` and
  `test result: FAILED. 1 failed; 2 passed` (a panic is not a valid red).
- `git -C /home/shared/rust-camel-worktrees/positioning-guard-roots diff
  5ce27a979 -- crates/camel-cli/tests/no_module_doc_claims_apache_camel.rs`
  shows `NEEDLES`, `ALLOWLIST` entries, and the assert message byte-identical
  to base 5ce27a979.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- `openspec validate positioning-guard-roots --type change --json` exits with
  valid: true (conductor, STAGE 4).
- `bash scripts/gates-local.sh` exits 0 (conductor, STAGE 4, systemd-run unit
  polled in-turn).
- camel-cli lane `cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec --no-fail-fast` exits 0 (conductor, STAGE 4).
- No new dependency added (tempfile already at
  `crates/camel-cli/Cargo.toml:45`).

- [x] 1.1
