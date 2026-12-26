# Tasks: wasm32-getrandom-rmeta-fix

Single-phase change. The `cargo update -p ahash --precise 0.8.17` lock fix
is already applied and committed with the blessed spec (commit `e53451006`);
these tasks VERIFY the fix and produce the required gate evidence. All work
runs in the worktree
`/home/shared/rust-camel-worktrees/wasm32-kernel-getrandom-fix` with
`CARGO_TARGET_DIR=/home/shared/tmp/wasm32-kernel-getrandom-fix/target`,
`TMPDIR=/home/shared/tmp`, and rustc 1.101.0 (CI's toolchain) via the
sysroot wrapper `/home/shared/tmp/bin/rustc-101-wasm` (merged sysroot
`/home/shared/tmp/wasm32-101-sysroot`) for the wasm32 commands. Baseline
(pre-fix) lock: `/home/shared/tmp/Cargo.lock.baseline`. Wrap every
`cargo`/`openspec`/script invocation with `nix develop -c` when
`$IN_NIX_SHELL` is unset (AGENTS.md dev-shell rule); inside this session
`$IN_NIX_SHELL` is already set, so commands run directly.

## Verification & gates

### Task 1.1: Verify Cargo.lock conforms to the sanctioned edge diff

**Files:**
- `Cargo.lock` (modified — already fixed; this task only verifies, no edits)

**Steps:**
1. Verify the saved baseline lock is authentic: assert
   `/home/shared/tmp/Cargo.lock.baseline` is byte-identical to
   `git show a5347bcf4:Cargo.lock`.
2. Fresh baseline capture from a SEPARATE worktree (owner-ruling
   operational condition: no lock swap in THIS verification worktree):
   the baseline worktree `/home/shared/rust-camel-worktrees/wasm32-getrandom-baseline-a5347bcf4`
   is a detached-HEAD checkout of `a5347bcf4` with its OWN
   `CARGO_TARGET_DIR` (`/home/shared/tmp/wasm32-baseline/target`). Run
   there, with its committed lock untouched:
   `RUSTC=/home/shared/tmp/bin/rustc-101-wasm RUSTC_WRAPPER=
   RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p
   camel-processor --target wasm32-unknown-unknown`, capture to
   `/home/shared/tmp/probe-baseline-fresh.log`; require exit 101.
3. Assert the fresh capture contains the exact getrandom diagnostic line
   `error[E0464]: multiple candidates for \`rmeta\` dependency
   \`getrandom\` found` and exactly TWO distinct candidate notes matching
   `libgetrandom-.*\.rmeta` (dedupe by the path hash), and that its tail
   contains ``could not compile `ahash` (lib)``. The ORIGINAL captured
   log `/home/shared/tmp/probe-fail.log` remains on file and must still
   satisfy the same assertions.
4. Run `git -C /home/shared/rust-camel-worktrees/wasm32-kernel-getrandom-fix diff a5347bcf4 -- Cargo.lock`
   and assert the diff is EXACTLY: the `ahash 0.8.17` stanza drops the
   `"getrandom 0.3.4",` line (keeping `"getrandom 0.4.4",`), and the
   `tempfile 3.27.0` stanza changes `"getrandom 0.3.4",` →
   `"getrandom 0.4.4",`. No other hunks (owner ruling: any other diff →
   stop again).
5. Assert package-set invariance: `grep -c '^\[\[package\]\]'` on the
   baseline lock (`/home/shared/tmp/Cargo.lock.baseline`) and the worktree
   lock both equal 1270, and
   `diff <(grep '^name = ' /home/shared/tmp/Cargo.lock.baseline | sort) <(grep '^name = ' Cargo.lock | sort)`
   is empty.
6. Assert the `getrandom 0.3.4` stanza itself is byte-identical to the
   baseline (checksum and dependency list unchanged).
7. Run `cargo metadata --locked > /dev/null` in THIS verification worktree
   and require exit 0.

**Tests:** (executable command specs — shell, no Rust code in this change)
- `lock-diff-shape`: arrange = worktree at the blessed commit; act =
  `git diff a5347bcf4 -- Cargo.lock`; assert = exactly two hunks matching
  the ahash/tempfile edge moves described above (any third hunk fails).
- `package-set-invariance`: arrange = baseline lock file present; act =
  stanza count + name-list diff; assert = 1270 == 1270 and empty diff.
- `lock-manifest-consistency`: arrange = fixed lock in place; act =
  `cargo metadata --locked > /dev/null`; assert = exit 0 (no resolution
  drift against the manifests).
- `baseline-evidence-intact`: arrange = fresh baseline capture at
  `/home/shared/tmp/probe-baseline-fresh.log` (Task 1.1 step 2, from the
  separate baseline worktree) and the original
  `/home/shared/tmp/probe-fail.log`; act = assert BOTH logs contain the
  exact diagnostic line `error[E0464]: multiple candidates for \`rmeta\`
  dependency \`getrandom\``, two DISTINCT `libgetrandom-*.rmeta`
  candidate notes, and the tail marker ``could not compile `ahash`
  (lib)``; assert = all present in both. The exit-101 fact is
  capture-time provenance recorded in design.md §Failure reproduction
  and required of the fresh capture (step 2), not greppable from the
  logs.
- `baseline-lock-authentic`: arrange = none; act =
  `git show a5347bcf4:Cargo.lock` vs
  `/home/shared/tmp/Cargo.lock.baseline`; assert = byte-identical.

**Acceptance:**
- All five command specs pass with the asserted outputs.
- No edit to `Cargo.lock` in this task (`git status --short Cargo.lock`
  shows no modification after the task).

- [x] 1.1

### Task 1.2: Re-run the eight `wasm32 kernel check` commands post-fix

**Files:**
- (none — evidence run only; transcript to `/home/shared/tmp/wasm32-checks.log`)

**Steps:**
1. Record the compiler version used by every wasm32 leg:
   `/home/shared/tmp/bin/rustc-101-wasm --version` must print
   `rustc 1.101.0` (capture into the transcript).
2. Run the mirror script `/home/shared/tmp/run-wasm32-checks.sh` (it
   executes, in CI order, the seven
   `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p <crate>
   --target wasm32-unknown-unknown` commands — `camel-api`,
   `camel-processor`, `camel-core`, `camel-dsl`, `camel-builder`,
   `camel-auth --no-default-features`,
   `camel-component-api --no-default-features` — followed by
   `cargo check -p camel-api --target wasm32-wasip2`, each against rustc
   1.101.0 via the wrapper). The script truncates the log on start, so a
   completed run's transcript is the fresh evidence.
3. Require overall exit 0 and per-command `exit: 0` lines 1-8 in the
   transcript.
4. Assert the eight `=== CMD <n>:` header lines in the transcript match
   the eight ci.yml:686-693 commands exactly (order, flags,
   `--no-default-features` on 6-7).
5. Assert the CMD 8 (wasm32-wasip2) header line does NOT contain
   `getrandom_backend` (the WASI leg runs without the wasm-js RUSTFLAGS).
6. Assert zero `E0464` occurrences: capture the count with
   `count=$(grep -c "E0464" /home/shared/tmp/wasm32-checks.log)` and
   compare `[ "$count" = "0" ]` — do NOT use grep's exit status (grep
   exits 1 on zero matches, which would false-fail the assertion).

**Tests:**
- `compiler-version-pinned`: act = `/home/shared/tmp/bin/rustc-101-wasm
  --version`; assert = output starts `rustc 1.101.0`.
- `eight-commands-green`: arrange = fixed lock (Task 1.1 passed); act =
  `bash /home/shared/tmp/run-wasm32-checks.sh`; assert = exit 0, all eight
  `CMD <n> exit: 0` lines present, all eight headers matching ci.yml, CMD 8
  header without `getrandom_backend`, captured E0464 count equal to "0"
  (string comparison, not grep exit).

**Acceptance:**
- Both command specs pass. If any command cannot run locally, report it as
  not-run with the reason — never claim pass.

- [x] 1.2

### Task 1.3: Native gates, CLI goldens, audit, registry sweep

**Files:**
- (none — gate evidence only)

**Steps:**
1. `cargo build --workspace` (build gate; not closure evidence) → exit 0.
2. `cargo test --workspace --lib` → exit 0.
3. `cargo audit` → exit 0 (11 allowed warnings: nine unmaintained, two
   yanked — pre-existing; allowlist untouched).
4. CLI goldens WITHOUT regeneration:
   `cargo test -p camel-cli --test feature_profiles` → exit 0 and no
   fixture regeneration (worktree diff shows no change under
   `crates/camel-cli/tests/fixtures/`).
5. `cargo fmt --check --all` → exit 0.
6. `cargo test -p camel-core --test
   hexagonal_architecture_boundaries_test` → exit 0 (conductor-added
   local substitute gate for CI's boundary suite; the lock-only lane
   sweep does not select it, so it runs explicitly here).
7. `bash scripts/gates-local.sh` (full AGENTS.md registry sweep minus
   network gates; N/A or CI-owned gates enumerated in the report — never
   silently skipped; run in the foreground or as a transient
   `systemd-run --user --unit=gates-wasm32-getrandom-rmeta-fix --collect`
   unit polled in-turn; never detached; do NOT set `GATES_LANES=0` — the
   report must be non-partial, with the lane phase enabled and every
   touched-crate row resolved; with a lock-only diff the touched-crate set
   is empty and the sweep's own guard covers that) → exit 0.
8. Clippy: no `.rs` file changed by this mission, so per-crate clippy has
   no touched-crate target; the registry sweep's clippy gate covers the
   workspace. Record the N/A basis explicitly.
9. `openspec validate wasm32-getrandom-rmeta-fix --type change --json` →
   exit 0 with `"valid": true` and the skip_specs INFO line (design
   Verification item 6 / proposal acceptance criterion 6).
10. Confirm the committed lock survived the gates unchanged:
    `git status --short Cargo.lock` is empty and
    `git diff a5347bcf4 -- Cargo.lock` still shows exactly the two
    sanctioned hunks.
11. Member-level closure census, FAIL-CLOSED, no lock swap
    (owner-ruling operational condition): run
    `bash /home/shared/tmp/member-census-v2.sh`, which captures
    `cargo tree -p <member> -e normal,build,features --prefix none
    -f '{p} [{f}]' --locked` for all 184 workspace members in BOTH the
    baseline worktree
    (`/home/shared/rust-camel-worktrees/wasm32-getrandom-baseline-a5347bcf4`,
    committed a5347bcf4 lock, never modified) and THIS verification
    worktree (committed fix lock, never modified), checks both capture
    exit codes (a cargo failure aborts naming the member and worktree)
    AND requires empty stderr per capture (wait-noise can never enter
    the compared stream; `LC_ALL=C` pinned so `sort` and `comm` agree),
    normalizes each side retaining the `[f]` configuration suffix, diffs
    per member, and FAILS CLOSED — non-zero exit naming the member and
    the offending line — if ANY member's diff contains any line other
    than `getrandom v0.3.4` removals (with any feature suffix) or
    `getrandom v0.4.4` additions (with any feature suffix), the
    owner-ruled allowed consequence class. The script
    prints the census counts (identical / loss-only / swap) for the
    record. NOTE: run it with no concurrent cargo builds (package-cache
    lock contention pollutes nothing now, but serial keeps runs clean).

**Tests:**
- `native-build-green`: act = `cargo build --workspace`; assert = exit 0.
- `native-lib-tests-green`: act = `cargo test --workspace --lib`; assert =
  exit 0, no failing test lines.
- `audit-green`: act = `cargo audit`; assert = exit 0.
- `cli-goldens-green`: act =
  `cargo test -p camel-cli --test feature_profiles`; assert = exit 0 and
  empty `git status --short crates/camel-cli/tests/fixtures/` afterwards.
- `closure-tree-captures-identical`: arrange = baseline worktree at
  `a5347bcf4` (committed lock) and verification worktree at the fix
  commit (committed lock), NO swapping; act = locked
  CONFIGURATION-PRESERVING comparisons — `cargo tree <root> -e
  normal,build,features --prefix none -f '{p} [{f}]' --locked` captured
  in BOTH worktrees, normalized only by stripping path suffixes and
  `(*)` repeat markers then `LC_ALL=C sort -u` (the `[f]` suffix is
  RETAINED so distinct feature-configurations stay distinct lines) — for
  four roots: native workspace, native `camel-auth`, `camel-cli` default,
  `camel-cli` `flavor-regular,exec`; assert = `camel-auth` and both CLI
  roots IDENTICAL, and the workspace root diff equals EXACTLY the
  owner-ruled authorized delta recorded in design.md "Owner ruling"
  (single line removed: `getrandom v0.3.4 []`; all other lines
  unchanged on both sides) — the equality checks and the authorized
  delta are kept SEPARATE: the three protected-root equalities must be
  empty diffs, the workspace-root diff must match the authorized shape
  line-for-line and nothing else. Captures live under
  `/home/shared/tmp/census-v2/` (census run) and
  `/home/shared/tmp/review-census/` (review regeneration). The
  behavioral CLI goldens (`feature_profiles` test) additionally pass
  without regeneration.
- `member-closure-census`: arrange = baseline worktree at `a5347bcf4`
  and verification worktree at the fix commit, both with their committed
  locks (no swapping); act = `bash /home/shared/tmp/member-census-v2.sh`
  (per-member CONFIGURATION-PRESERVING tree diff — `[{f}]` retained —
  serial, capture exits AND empty-stderr checked, `LC_ALL=C` pinned);
  assert = exit 0 under the fail-closed
  invariant: every per-member diff consists ONLY of `getrandom v0.3.4`
  removals and/or `getrandom v0.4.4` additions (each with any feature
  suffix — the owner-ruled allowed
  consequence class); any other line in any member fails the task naming
  that member (this is the strict-lens delta recorded and ruled on in
  design.md "Owner ruling", not a pass-by-narrowing).
- `fmt-green`: act = `cargo fmt --check --all`; assert = exit 0.
- `hex-boundaries-green`: act = `cargo test -p camel-core --test
  hexagonal_architecture_boundaries_test`; assert = exit 0.
- `registry-sweep-green`: act = `bash scripts/gates-local.sh`; assert =
  exit 0, with every skipped/N/A gate named in the captured report AND
  the report non-partial (lane phase enabled — no `GATES_LANES=0`).
- `openspec-validate-green`: act =
  `openspec validate wasm32-getrandom-rmeta-fix --type change --json`;
  assert = exit 0, `valid: true`, zero errors.
- `lock-unchanged-after-gates`: act = `git status --short Cargo.lock` and
  `git diff a5347bcf4 -- Cargo.lock` at task end; assert = status empty
  and diff exactly the two sanctioned hunks.

**Acceptance:**
- Every gate above exits 0; any gate that is N/A (e.g. doc-guide-test is
  network/CI-owned per script default and `docs/**` is unchanged) is
  enumerated with its basis in the final report. A gate failure NOT
  attributable to this change requires the pre-existing-failure exemption
  procedure: verify the failure reproduces in a SEPARATE baseline
  worktree cut from `a5347bcf4` (never the main checkout — main stays
  cold), file the bd follow-up from the repo root, note it explicitly in
  the final report, and mark the mission's gate table as degraded for
  that gate.

- [x] 1.3
