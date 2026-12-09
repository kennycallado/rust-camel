# Tasks: cargo-version-updates

Environment for EVERY task (worker must export before any cargo command):
`CARGO_TARGET_DIR=/home/shared/tmp/cargo-version-updates/target`,
`TMPDIR=/home/shared/tmp`, cwd = worktree root
`/home/shared/rust-camel-worktrees/cargo-version-updates`.
Never build in `/home/kenny/dev/rust-camel` (main checkout stays cold).

`PLAN_BASE` = the sha of the plan-blessed commit (parent: spec-bless
`f41fa1f0e`; grandparent: main `7e04e200b`). Record it once
(`PLAN_BASE=$(git rev-parse HEAD)` at STAGE-3 start) and use
`git diff $PLAN_BASE` for task-local file-scope checks — `git diff main`
would always show the four blessed OpenSpec artifacts too.

AUTHORITATIVE PR #88 MOVE SET (verified from `gh pr diff 88` against the PR
head lock; 40 version transitions + 2 new nodes = the 42 lock nodes the order
cites; the order's "wat 0.101.0 / windows-numerics 0.101.0" node names were
wrong — the actual additions are windows-link and windows-sys):

```
fs4 1.1.0→1.1.1                       surrealdb-kvs-mem 4.0.1→4.0.2
http 1.5.0→1.6.0                      surrealdb-observe 4.0.1→4.0.2
lettre 0.11.24→0.11.25                surrealdb-parse-common 4.0.1→4.0.2
rand 0.10.3→0.10.4                    surrealdb-parser-next 4.0.1→4.0.2
rcgen 0.14.10→0.14.11                 surrealdb-rpc 4.0.1→4.0.2
rmcp 3.12.0→3.12.1                    surrealdb-runtime 4.0.1→4.0.2
rmcp-macros 3.12.0→3.12.1             surrealdb-stored-derive 4.0.1→4.0.2
rustls 0.23.46→0.23.48                surrealdb-strand 4.0.1→4.0.2
surrealdb 4.0.1→4.0.2                 surrealdb-types 4.0.1→4.0.2
surrealdb-catalog 4.0.1→4.0.2         surrealdb-types-derive 4.0.1→4.0.2
surrealdb-cnf 4.0.1→4.0.2             trybuild 1.0.125→1.0.126
surrealdb-collections 4.0.1→4.0.2     ureq 3.5.2→3.6.0
surrealdb-common 4.0.1→4.0.2          ureq-proto 0.7.1→0.7.2
surrealdb-core 4.0.1→4.0.2            wasm-encoder 0.263.0→0.264.0
surrealdb-datastore 4.0.1→4.0.2       wasmparser 0.263.0→0.264.0
surrealdb-engine-api 4.0.1→4.0.2      wast 263.0.0→264.0.0
surrealdb-engine-local 4.0.1→4.0.2    wat 1.263.0→1.264.0
surrealdb-expr 4.0.1→4.0.2            NEW: windows-link 0.101.0
surrealdb-iam 4.0.1→4.0.2             NEW: windows-sys 0.101.0
surrealdb-idx 4.0.1→4.0.2
surrealdb-keyspace-macro 4.0.1→4.0.2
surrealdb-kvs 4.0.1→4.0.2
surrealdb-kvs-any 4.0.1→4.0.2
```
The PR diff also contains same-version dependency-edge changes (edges
gained/lost between existing nodes, attributable to the moved crates) —
those are part of the set; NEW version nodes are NOT.

## Lock

### Task 1.1: Apply the exact PR #88 bump set to Cargo.lock

**Files:**
- `Cargo.lock` (modified)

**Steps:**
1. Export the task environment. Record `PLAN_BASE=$(git rev-parse HEAD)`; confirm the working tree is clean (`git status --porcelain` empty) and HEAD is the plan-blessed commit (spec-bless `f41fa1f0e` is its parent). Take the "before" snapshot of the protected records NOW, before any update: extract the full `[[package]]` blocks (name/version/source/checksum/dependencies lines) for `serde_json`, `getrandom`, `uuid`, `uuid-rng-internal` from BOTH `git show 7e04e200b:Cargo.lock` and the working `Cargo.lock`, and diff them — they must already be identical on main (assert; if not, STOP and report).
2. Run, in this order, each from the worktree root. Use the `name@current-version` form for every pin — bare `-p rand` is AMBIGUOUS (rand 0.8.8, 0.9.5, 0.10.3 all in the lock) and errors:
   ```
   cargo update -p rmcp@3.12.0 --precise 3.12.1
   cargo update -p rustls@0.23.46 --precise 0.23.48
   cargo update -p surrealdb@4.0.1 --precise 4.0.2
   cargo update -p http@1.5.0 --precise 1.6.0
   cargo update -p fs4@1.1.0 --precise 1.1.1
   cargo update -p rand@0.10.3 --precise 0.10.4
   cargo update -p lettre@0.11.24 --precise 0.11.25
   cargo update -p rcgen@0.14.10 --precise 0.14.11
   cargo update -p ureq@3.5.2 --precise 3.6.0
   cargo update -p trybuild@1.0.125 --precise 1.0.126
   cargo update -p wat@1.263.0 --precise 1.264.0
   ```
   Cascades (rmcp-macros, ureq-proto, the 27 surrealdb-* subcrates, wasm-encoder/wasmparser 0.264, wast 264.0.0, and the NEW nodes windows-link 0.101.0 + windows-sys 0.101.0) must appear ONLY as consequences of these pins. (The order's "wat 0.101.0 / windows-numerics 0.101.0" node names do NOT match the verified PR diff — see the authoritative table above; windows-link/windows-sys is correct.)
3. If any command fails with a version-requirement conflict (a manifest constraint blocks the precise version): STOP. Do NOT edit any `Cargo.toml` (PR #88 is lock-only). Report the exact resolver error and mark the task failed — that is a park condition, not a local manifest fix.
4. Fetch the new sources (the pins write the lock but do NOT download `.crate` files; without this, the offline checks below false-fail on an empty cache): `cargo fetch` from the worktree root.
5. Produce the move table: `git diff $PLAN_BASE -- Cargo.lock` and parse every changed `[[package]]` block into `name: <before> → <after>` (new nodes: `name: NEW <version>`). Every version move must be in the authoritative table above (40 transitions + 2 additions); additionally accept: checksum/source-line changes on moved crates, and same-version dependency-edge changes whose edge references a moved crate. Any version move outside the set → pin that crate back to its previous lock version (`cargo update -p CRATE@PREVIOUS --precise PREVIOUS-VERSION`) and re-check.

**Tests:**
- `lock_move_set_audit`: setup = worktree with the 11 pins applied → act = parse `git diff $PLAN_BASE -- Cargo.lock` into before→after pairs → assert = every pair is in the authoritative set (40 transitions + windows-link 0.101.0 NEW + windows-sys 0.101.0 NEW + edges as defined in step 5); print the full table into the task report.
  command: `git diff $PLAN_BASE -- Cargo.lock` + the parse from step 5
  expected: exactly the PR #88 move set — 42 version moves total (report the actual count found).
- `protected_records_intact`: setup = the before-snapshot from step 1 → act = re-extract the serde_json/getrandom/uuid/uuid-rng-internal `[[package]]` blocks from the working lock and diff against `git show 7e04e200b:Cargo.lock`'s blocks → assert = BYTE-IDENTICAL records (version, checksum, source, dependencies edges) — not merely same-version strings.
  command: block extraction + diff per step 1, rerun post-update
  expected: empty diff.
- `lock_resolves`: setup = same tree, after step 4's fetch → act = locked offline resolve → assert = exit 0, no lock rewrite.
  command: `cargo metadata --locked --offline --format-version 1 > /dev/null`
  expected: exit 0.

**Acceptance:**
- `cargo metadata --locked --offline --format-version 1` exits 0
- move table = the authoritative 42-move set (edges allowed per step 5); protected records byte-identical to 7e04e200b
- `git diff $PLAN_BASE --stat` shows ONLY `Cargo.lock` changed
- the before→after table (all nodes) is in the task report

- [x] 1.1

### Task 1.2: Reproduce and fix the clippy failure on the bumped tree

**Files:**
- only source files a reproduced diagnostic forces (modified); none are known in advance — every touched file must be listed in the task report with its diagnostic.

**Steps:**
1. Export the task environment. Run the workspace clippy gate exactly as the registry defines it:
   ```
   cargo clippy --workspace --all-features \
     --exclude camel-cli --exclude camel-component-kafka \
     --exclude security-keycloak --exclude security-wasm-policy \
     --all-targets -- -D warnings
   ```
   Capture the full diagnostics to a file under `$CARGO_TARGET_DIR/clippy-bumped.log`.
2. Classify: if it exits 0, the CI failure does NOT reproduce on this tree — STOP, report "clippy-nonrepro: workspace clippy green on bumped tree", run the three per-crate variants below once each for completeness, and finish the task with that evidence (no source edits allowed in this case).
3. If it fails: for each diagnostic, classify `lint-fix` / `signature-adaptation` / `behavioural`. When it is unclear whether a diagnostic is new because of a bump, reproduce the same command on unbumped `7e04e200b` in a scratch worktree (`git -C /home/kenny/dev/rust-camel worktree add /home/shared/tmp/cargo-version-updates/baseline 7e04e200b --detach`, delete the scratch worktree afterwards) with `CARGO_TARGET_DIR=/home/shared/tmp/cargo-version-updates/baseline-target` (its OWN target dir — never the bumped tree's, or every baseline↔bumped switch invalidates fingerprints and forces full rebuilds) and otherwise identical toolchain, TMPDIR, and command; attribute by difference. A diagnostic present on the baseline is pre-existing: do NOT fix it, record it as `pre-existing` in the report.
4. Fix only reproduced, bump-attributed diagnostics. Each fix is minimal: the smallest edit that satisfies the lint/compiler. Record per fix: file:line, the exact diagnostic text, the lint name, and the one-sentence rationale. NEVER change runtime behaviour to satisfy a lint; NEVER change a public API signature (pub items in lib.rs-reachable paths) — if a fix would need either, STOP and report `behavioural-change: <diagnostic + the change it would require>`.
5. Run the remaining registry clippy variants: `cargo clippy -p camel-component-kafka --all-targets -- -D warnings`, `cargo clippy -p camel-cli -- -D warnings`, `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings`. Same rules: reproduce → classify → attribute → minimal fix.
6. Re-run the full workspace clippy gate from step 1: must exit 0.

**Tests:**
- `clippy_workspace_green`: setup = bumped lock from task 1.1 (+ any attributed fixes) → act = full workspace clippy gate → assert = exit 0.
  command: `cargo clippy --workspace --all-features --exclude camel-cli --exclude camel-component-kafka --exclude security-keycloak --exclude security-wasm-policy --all-targets -- -D warnings`
  expected: exit 0 (either directly, or after attributed fixes).
- `clippy_variants_green`: setup = same tree → act = the three per-crate variants from step 5, verbatim → assert = each exits 0.
  command: the three `cargo clippy -p` variants from step 5, verbatim
  expected: exit 0 each.
- `fix_attribution_complete`: setup = the task report → act = inspect each source change in `git diff $PLAN_BASE --stat` → assert = every changed source file names its diagnostic (file, lint name, diagnostic text) in the report; zero source changes exist that no diagnostic forced.
  command: `git diff $PLAN_BASE --stat` + cross-check against the report
  expected: full 1:1 mapping diff↔diagnostics (or empty diff in the non-repro case).

**Acceptance:**
- workspace clippy gate exit 0, all three per-crate variants exit 0
- every source change attributed to an exact diagnostic, or diff is empty (non-repro)
- no behavioural change, no public-API shape change (any such need → STOP with `behavioural-change:` report)
- `cargo fmt --check --all` exits 0 after any source edit

- [x] 1.2

## Build and consumers

### Task 1.3: Workspace build, lib tests, trybuild harnesses

**Files:**
- none expected (verification task; a failure here loops back to task 1.2, it does not edit source)

**Steps:**
1. Export the task environment. Run `cargo build --workspace`. Record exit code and duration.
2. Run `cargo test --workspace --lib`. Record exit code.
3. Run the trybuild compile-fail harnesses (invisible to `--lib`, both exist under `tests/`):
   `cargo test -p camel-endpoint --test endpoint_macros_ui_tests`
   `cargo test -p camel-auth --test seal_compile_fail`
   Record exit codes. A trybuild failure on the bumped tree: if the bumped dependency changed a diagnostic STRING the UI test snapshots, that is a signature-level adaptation — update ONLY the `.stderr` snapshot files, quote the old/new diagnostic text in the report, and re-run. Anything else (missing method, changed behaviour) → STOP, report `behavioural-change: <detail>`.
4. File-scope check: at TASK ENTRY (before running anything) snapshot the cumulative diff: `git diff $PLAN_BASE > $CARGO_TARGET_DIR/pre-1.3.diff`. At task exit, `git diff $PLAN_BASE` must equal that snapshot PLUS only `.stderr` snapshot changes (and only if step 3 justified them). (A plain diff against `$PLAN_BASE` here would always contain task 1.1's `Cargo.lock` — the snapshot isolates task 1.3's own contribution. The cumulative audit against `$PLAN_BASE` stays in task 1.7.)
5. If ANY step fails: report the failure verbatim; do not "fix" source in this task.

**Tests:**
- `workspace_build_ok`: setup = tree after tasks 1.1–1.2 → act = `cargo build --workspace` → assert = exit 0.
  command: `cargo build --workspace`
  expected: exit 0.
- `workspace_lib_tests_ok`: setup = same → act = `cargo test --workspace --lib` → assert = exit 0.
  command: `cargo test --workspace --lib`
  expected: exit 0.
- `trybuild_endpoint_ui_ok`: setup = same → act = run the endpoint UI compile-fail suite → assert = exit 0 (or exit 0 after snapshot-only `.stderr` updates quoted in the report).
  command: `cargo test -p camel-endpoint --test endpoint_macros_ui_tests`
  expected: exit 0.
- `trybuild_auth_seal_ok`: setup = same → act = run the auth seal compile-fail suite → assert = exit 0 (same snapshot-only rule).
  command: `cargo test -p camel-auth --test seal_compile_fail`
  expected: exit 0.

**Acceptance:**
- all four commands exit 0 (snapshot-only `.stderr` updates allowed, quoted in report)
- `git diff $PLAN_BASE` after this task = the entry snapshot plus `.stderr` snapshots only (step 4)

- [x] 1.3

### Task 1.4: Consumer-crate lanes for every bumped crate

**Files:**
- none expected (verification task)

**Steps:**
1. Export the task environment. The consumer set is mandated by the mission order (lock-only diffs trigger no lanes by path).
2. Run these consumer lanes explicitly (they are the per-crate blast radius; each matches the AGENTS.md lane registry):
   - surrealdb 4.0.2: `cargo test -p camel-component-surrealdb`
   - surrealdb 4.0.2 (cli surreal feature): `cargo test -p camel-cli --no-default-features --features integration-surreal,itest-e2e --test test_scenario_cli_e2e --no-run` (compile-only here; the live run is the docker lane, CI-owned — record that)
   - rmcp 3.12.1: `cargo test -p camel-component-mcp`
   - rustls/http/rcgen/ureq: `cargo test -p camel-component-http`, `cargo test -p camel-auth`, `cargo test -p camel-platform-kubernetes`
   - lettre 0.11.25: `cargo test -p camel-component-mail`
   - wat 1.264: `cargo test -p camel-component-wasm`, `cargo test -p camel-bridge`
   - rand 0.10.4: `cargo test -p camel-api`, `cargo test -p camel-processor`
3. Record every command's exit code. A lane failure: report verbatim; classify bump-attributed vs pre-existing (baseline comparison per task 1.2 step 3 if unclear). Bump-attributed failure → STOP and report (do not fix inside this task; it loops to task 1.2's owner with the evidence).

**Tests:**
- `consumer_lanes_green`: setup = tree after task 1.3 → act = run all step-2 lanes → assert = every exit code is 0.
  command: the eleven `cargo test -p` lane commands from step 2, verbatim
  expected: exit 0 each.
- `lane_coverage_complete`: setup = the task report → act = cross-check the blast-radius table (surrealdb→component-surrealdb+cli, rmcp→mcp, rustls/http/rcgen/ureq→http+auth+kubernetes, lettre→mail, wat→wasm+bridge, rand→api+processor) → assert = every consumer exercised by at least one lane command with a recorded exit code.
  command: report cross-check
  expected: all 11 consumer crates covered (fs4 and trybuild are workspace-only, covered by Tasks 1.3/1.7, not these lanes).

**Acceptance:**
- all consumer lanes exit 0 with recorded exit codes
- any failure classified with evidence, none silently skipped

- [x] 1.4

## Fuzz and wasm evidence

### Task 1.5: Regenerate fuzz/Cargo.lock with the pinned nightly (via the flake shim)

**Files:**
- `fuzz/Cargo.lock` (modified)

**Steps:**
1. Verify the pinned toolchain dispatch. There is NO rustup on this machine (`command -v rustup` fails); the PATH `cargo` is the flake shim (`/nix/store/*-fuzz-cargo-shim/bin/cargo`) whose `+nightly` branch execs the `fuzzNightly` toolchain. Verify: `readlink -f "$(command -v cargo)"` names a `fuzz-cargo-shim` store path, and the shim's nightly branch resolves to the `rust-minimal-1.100.0-nightly-2026-09-24` store path (grep the shim script for the store paths). `cargo +nightly --version` must print a `nightly` version string. Record all three proofs — the park cites them in place of a rustup toolchain list. `flake.nix` `fuzzNightly` = `nightly-2026-09-24` (verified at spec time); the shim IS that dated pin by construction, so `cargo +nightly` locally is equivalent to CI's `cargo +nightly-2026-09-24` (CI runners have rustup; this machine cannot spell the dated form).
2. From the worktree root, mirror Task 1.1's pin list with targeted updates (NOT a blanket `update` — a blanket re-resolve moves every fuzz-lock node to latest-compatible and drags non-family crates with it; targeted pins leave everything else untouched by construction):
   ```
   cargo +nightly update -p rmcp@3.12.0 --precise 3.12.1 --manifest-path fuzz/Cargo.toml
   cargo +nightly update -p rustls@0.23.46 --precise 0.23.48 --manifest-path fuzz/Cargo.toml
   cargo +nightly update -p surrealdb@4.0.1 --precise 4.0.2 --manifest-path fuzz/Cargo.toml
   cargo +nightly update -p http@1.5.0 --precise 1.6.0 --manifest-path fuzz/Cargo.toml
   cargo +nightly update -p fs4@1.1.0 --precise 1.1.1 --manifest-path fuzz/Cargo.toml
   cargo +nightly update -p rand@0.10.3 --precise 0.10.4 --manifest-path fuzz/Cargo.toml
   cargo +nightly update -p lettre@0.11.24 --precise 0.11.25 --manifest-path fuzz/Cargo.toml
   cargo +nightly update -p rcgen@0.14.10 --precise 0.14.11 --manifest-path fuzz/Cargo.toml
   cargo +nightly update -p ureq@3.5.2 --precise 3.6.0 --manifest-path fuzz/Cargo.toml
   cargo +nightly update -p trybuild@1.0.125 --precise 1.0.126 --manifest-path fuzz/Cargo.toml
   cargo +nightly update -p wat@1.263.0 --precise 1.264.0 --manifest-path fuzz/Cargo.toml
   ```
   A pin that errors because the crate is not (yet) a fuzz-lock node: record it and move on (it may only enter the graph transitively via a family cascade — verify via the diff in step 3 that the family moved).
3. Inspect `git diff $PLAN_BASE -- fuzz/Cargo.lock`. VERIFIED BASELINE REPAIR (plan-bless round 2, scratch-proven): the pinned-nightly `--locked` metadata ALREADY FAILS on main `7e04e200b` — main's fuzz/Cargo.lock is stale relative to main's workspace lock (the camel-api uuid-rng-internal edge never propagated into it). The FIRST unlocked resolve performs a small baseline repair — ADD `uuid-rng-internal 1.29.3`, REMOVE `signal-hook-registry 1.4.8`, dependency-edge updates inside the `camel-api`, `tokio`, and `uuid` blocks — IN ADDITION to the version moves from the pins. This repair is REQUIRED for the lock-drift check to pass and is IN SCOPE of the mission's "regenerate fuzz/Cargo.lock" deliverable. Allowed fuzz-lock diff = the authoritative move-set families + EXACTLY that enumerated repair (list each repaired node/edge in the task report). Any other version move: pin that crate back to its previous fuzz-lock version (`cargo +nightly update -p CRATE@PREVIOUS --precise PREVIOUS-VERSION --manifest-path fuzz/Cargo.toml`). If pin-backs conflict pairwise (an old version is required by a node that already moved): STOP, report the conflict verbatim.
4. Prove CI's fuzz-lock-drift check (rc-v6xeu) with the local pinned-nightly equivalent: `cargo +nightly metadata --locked --format-version 1 --manifest-path fuzz/Cargo.toml` must exit 0. (CI spells it `+nightly-2026-09-24` via rustup; the shim dispatches `+nightly` to the same toolchain — same resolve, same verdict.)

**Tests:**
- `fuzz_lock_drift_clean`: setup = regenerated fuzz/Cargo.lock → act = locked metadata resolve under the pinned shim → assert = exit 0.
  command: `cargo +nightly metadata --locked --format-version 1 --manifest-path fuzz/Cargo.toml`
  expected: exit 0.
- `fuzz_lock_move_set_scoped`: setup = `git diff $PLAN_BASE -- fuzz/Cargo.lock` → act = parse moved nodes → assert = every moved node is either (a) a counterpart of the authoritative move table, or (b) part of the enumerated baseline repair (uuid-rng-internal 1.29.3 add, signal-hook-registry 1.4.8 remove, camel-api/tokio/uuid block edge updates); list every repair node in the report (expected: repair present, no other movers).
  command: `git diff $PLAN_BASE -- fuzz/Cargo.lock`
  expected: moves = bump families + the enumerated baseline repair, nothing else.

**Acceptance:**
- shim identity proofs recorded (store path + nightly version string)
- fuzz-lock-drift command exits 0
- fuzz lock diff = bump families + enumerated baseline repair (each repair node listed)
- only `fuzz/Cargo.lock` changed by this task

- [x] 1.5

### Task 1.6: Re-prove the wasm entropy evidence with rand 0.10.4

**Files:**
- none expected (evidence task)

**Steps:**
1. Export the task environment. Inverse feature-tree check (wasm32-unknown-unknown): `cargo tree -p camel-api --locked --offline --target wasm32-unknown-unknown -e features -i getrandom@0.4.3`. The `@0.4.3` qualifier is REQUIRED — bare `-i getrandom` is AMBIGUOUS (getrandom 0.2.17, 0.3.4, 0.4.3 all in the lock) and errors after the bump+fetch. Assert the EXACT topology (verified identical on the pre-bump baseline; rand is a getrandom consumer so the bump can reshuffle it):
   a. `getrandom v0.4.3` is the single inverted node, and `feature "wasm_js"` occurs EXACTLY ONCE on it, enabled by `camel-api` (camel-api is the feature's parent — this is the baseline shape).
   b. BOTH `rand` (post-bump: v0.10.4) AND `uuid-rng-internal v1.29.3` appear in the inverse tree as dependents of that same getrandom 0.4.3 node (they are parents of the NODE, not of the wasm_js feature).
   Save the raw output to the task report.
2. Forward package-tree check (wasm32-wasip2): `cargo tree -p camel-api --locked --offline --target wasm32-wasip2` — must exit 0, and its full output must contain zero matches for `web-time|gloo|js-sys|wasm-bindgen` (the inverse `-i getrandom` tree is kept for wasm32-unknown-unknown only — on wasip2 it could miss a JS crate on another branch). Save the raw output.
3. If either check fails: STOP. Report the exact tree output; do not "fix" feature unification inside this task (a lost edge on a dependency bump is a park finding, not a local hack).

**Tests:**
- `wasm_js_feature_singleton_camel_api_enabled`: setup = bumped tree → act = run the inverse tree command → assert = `feature "wasm_js"` occurs exactly once on the getrandom v0.4.3 node, parented by camel-api.
  command: `cargo tree -p camel-api --locked --offline --target wasm32-unknown-unknown -e features -i getrandom@0.4.3`
  expected: exactly one wasm_js feature, parent camel-api.
- `rand_and_uuid_rng_parents_of_getrandom_node`: setup = same inverse-tree output → act = parse the node-dependents section → assert = rand v0.10.4 AND uuid-rng-internal v1.29.3 both listed as parents of getrandom v0.4.3.
  command: same output, dependent parse
  expected: both present.
- `wasip2_forward_tree_clean`: setup = bumped tree → act = run the forward tree command → assert = exit 0 and zero `web-time|gloo|js-sys|wasm-bindgen` matches in output.
  command: `cargo tree -p camel-api --locked --offline --target wasm32-wasip2`
  expected: exit 0, zero matches.

**Acceptance:**
- all three commands recorded with raw output in the report
- assertions hold exactly as stated

- [x] 1.6

## Audit and sweep

### Task 1.7: cargo audit, openspec validate, gates-local sweep, final diff audit

**Files:**
- none expected (gate task)

**Steps:**
1. Run `cargo audit` from the worktree root. Record the full advisory list and the count. Compare against main's advisory set: any advisory NEW because of this bump set is a finding — report it as `audit-finding: <advisory>`; do NOT exempt it.
2. Run the mission-order gate `openspec validate cargo-version-updates --type change --json` from the worktree root; must be `"valid": true` with no delta-structure errors. Record exit code.
3. Record the blessing evidence for the park: `git rev-parse HEAD` (plan-blessed base `$PLAN_BASE`) and the blessed artifact paths (`proposal.md`, `design.md`, `tasks.md`, `.bless.json`) under `openspec/changes/cargo-version-updates/`.
4. Run the local gate sweep as a transient unit WITH `--wait`, and capture the exit code of `systemd-run` itself. HAZARD (measured by the plan reviewer): after `--collect`, a finished unit is unloaded, so `systemctl show` on it reports `LoadState=not-found` and `ExecMainStatus=0` — a FALSE GREEN even for a failed run. `--wait` makes systemd-run block until the unit terminates and exit with its status. Clear any stale failed unit first, then run (this call blocks for the whole sweep — run it as a background shell polled in-turn; never detach-and-end the turn):
   ```
   systemctl --user reset-failed gates-cargo-version-updates 2>/dev/null || true
   systemd-run --user --wait --collect --unit=gates-cargo-version-updates \
     -p WorkingDirectory=/home/shared/rust-camel-worktrees/cargo-version-updates \
     -p Environment=TMPDIR=/home/shared/tmp \
     -p Environment=CARGO_TARGET_DIR=/home/shared/tmp/cargo-version-updates/target \
     -p Environment=HOME=/home/kenny \
     --setenv="PATH=$PATH" \
     bash scripts/gates-local.sh
   echo "GATES_EXIT:$?"
   ```
   The `--setenv="PATH=$PATH"` line is REQUIRED (plan-bless round 2, probe-verified): without the flake shell's PATH the unit exits 2 before running any gate — python, cargo, and pkg-config are not on the user manager's default PATH. The systemd-run process's exit status IS the gate verdict (0 = all gates passed). Read the per-gate table from the journal (`journalctl --user -u gates-cargo-version-updates --no-pager`).
5. Final diff audit: `git diff $PLAN_BASE --stat` — must show exactly `Cargo.lock`, `fuzz/Cargo.lock`, plus any attributed clippy/snapshot fixes from tasks 1.2–1.3. Re-run the FULL task-1.1 assertions one last time on the final tree: the protected-record byte-comparison against 7e04e200b AND the exact move-set audit (42 moves) against the working Cargo.lock. Report the final `du -sh /home/shared/tmp/cargo-version-updates/target` size.

**Tests:**
- `audit_count_recorded`: setup = bumped tree → act = `cargo audit` → assert = count and advisory list recorded; zero `audit-finding:` entries (or each one escalated in the report, never exempted).
  command: `cargo audit`
  expected: runs to completion; count recorded; no new advisory attributable to the bumps.
- `openspec_validate_clean`: setup = final tree → act = validate the change → assert = JSON reports valid true, zero delta-structure errors.
  command: `openspec validate cargo-version-updates --type change --json`
  expected: exit 0, valid true.
- `gates_local_exit_zero`: setup = transient unit as in step 4 → act = `--wait` blocking run, capture systemd-run's exit status in-turn → assert = `GATES_EXIT:0`.
  command: reset-failed + systemd-run --wait --collect + journalctl (step 4)
  expected: exit 0.
- `final_diff_minimal`: setup = final tree → act = `git diff $PLAN_BASE --stat` + protected-record diff + move-set re-audit → assert = only the expected files; serde_json/getrandom/uuid/uuid-rng-internal records byte-identical to 7e04e200b; exactly the 42-move set; target size reported.
  command: `git diff $PLAN_BASE --stat` + task-1.1 record diff + move-set parse
  expected: minimal file set, records intact, 42 moves.

**Acceptance:**
- audit count recorded, no silently-exempted new advisory
- openspec validate exit 0 recorded (mission-order gate)
- blessing evidence (HEAD sha + artifact paths) recorded for the park
- gates-local exit 0 via `--wait` exit status (per-gate table captured from the journal)
- final diff = Cargo.lock + fuzz/Cargo.lock + attributed fixes only; protected records intact; 42-move set exact; target size reported

- [x] 1.7
