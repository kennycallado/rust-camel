# Tasks: kube-redis-bump

Environment for every cargo command in every task: run from the
worktree root with `export CARGO_TARGET_DIR=/home/shared/tmp/kube-redis-bump/target TMPDIR=/home/shared/tmp`
in the same shell invocation. Never run cargo without
`CARGO_TARGET_DIR`. Never run a bare `cargo update`. No task edits a
manifest, a source file, the golden fixture, `.opencode/*`, or
`.github/*`.

## Lock move

### Task 1.1: Move the kube lock to 5.3.x and prove forcing

**Files:**
- `Cargo.lock` (modified)

**Steps:**
1. Capture the before-state ring counts on the base lock. For each
   command, write the tree output to a temp file under `$TMPDIR`
   (for example `"$TMPDIR/ring-before-workspace.txt"`; never into
   the worktree), record the tree exit code, then count with
   `grep -c 'rustls feature "ring"'` on the file: `cargo tree
   --locked --workspace -e features -i rustls`, `cargo tree
   --locked --workspace --all-features -e features -i rustls`,
   `cargo tree --locked -p camel-cli -e features -i rustls`.
   `grep -c` exits 1 when the count is 0; that is not a failure.
   Then record the direct dependents from `cargo tree --locked
   --workspace --all-features -i ring --depth 1`, which prints
   only direct dependents. Record all numbers and exit codes in
   your report.
2. Run `cargo update -p kube`. Expected lock changes: `kube`,
   `kube-client`, `kube-core`, `kube-derive`, `kube-runtime` 5.2.0
   to 5.3.0, and `ahash` 0.8.12 to 0.8.17.
3. Extract the package inventory from `git diff Cargo.lock`: list
   every `name`/`version` pair that changed, old to new. Inspect
   every `[[package]]` hunk explicitly: assert **0 added packages**
   (no `+[[package]]` block) and **0 removed packages** (no
   `-[[package]]` block). Any package outside `kube`, `kube-client`,
   `kube-core`, `kube-derive`, `kube-runtime`, `ahash`, and any
   added or removed package, stops the task: revert the lock with
   `git checkout -- Cargo.lock` and report `stop: unrelated-move
   <package>`.
4. Unpack the new manifests before reading them: `cargo update`
   alone does not extract `.crate` archives into
   `~/.cargo/registry/src/`. Run `cargo tree --locked -p
   camel-platform-kubernetes -e features -i kube > "$TMPDIR/kube-tree-1.1.txt"`
   so Cargo downloads and unpacks the resolved kube 5.3.x
   manifests. Use the exact kube version from step 3's inventory
   (expected 5.3.0) to parameterize the paths below.
5. Prove `ahash` forced: read the downloaded manifest at
   `~/.cargo/registry/src/index.crates.io-*/kube-runtime-<resolved-version>/Cargo.toml`
   and confirm it contains a `[dependencies.ahash]` table whose
   `version = "0.8.14"` line follows it. Published manifests write
   bare semver with no caret; bare `"0.8.14"` means `^0.8.14`, which
   locked 0.8.12 cannot satisfy. Also confirm
   `kube-<resolved-version>/Cargo.toml` still defines features
   `client`, `rustls-tls`, `aws-lc-rs`, `runtime`, `derive`, with
   the exact line `aws-lc-rs = ["kube-client?/aws-lc-rs"]`, and
   `kube-client-<resolved-version>/Cargo.toml` contains the exact
   line `aws-lc-rs = ["hyper-rustls?/aws-lc-rs"]`. If any of the
   five features or forwarding lines is absent, revert the lock and
   report `stop: feature-missing <name>`.
6. Return the inventory and the manifest evidence lines verbatim.

**Tests:**
- `cargo-update-kube`: setup is the base lock (kube family 5.2.0,
  ahash 0.8.12) → action is step 2 → assert the `cargo update` exit
  code is 0 and the diff inventory in step 3 matches the expected
  six packages exactly.
- `kube-runtime-ahash-requirement`: setup is the downloaded
  kube-runtime resolved-version manifest → action is step 5 →
  assert a
  `[dependencies.ahash]` table exists with the next version line
  reading `version = "0.8.14"`.

**Acceptance:**
- `git diff --stat` shows only `Cargo.lock` modified by this task.
- Inventory lists exactly the six expected packages, old to new.
- Manifest evidence quoted in the report shows the
  `[dependencies.ahash]` table with `version = "0.8.14"` and all
  five kube features present.

- [x] 1.1

### Task 1.2: Move the redis lock to 1.8.x

**Files:**
- `Cargo.lock` (modified)

**Steps:**
1. Snapshot the lock before touching it: `cp Cargo.lock
   "$TMPDIR/Cargo.lock.pre-1.2"`.
2. Run `cargo update -p redis`. Expected lock change: `redis` 1.8.3
   to 1.8.4, and no other package.
3. Extract this task's delta with `diff -u
   "$TMPDIR/Cargo.lock.pre-1.2" Cargo.lock` (never `git diff`,
   which would mix Task 1.1's uncommitted move into this task).
   Inspect every `[[package]]` hunk: assert **0 added packages**,
   **0 removed packages**, and `redis` as the only version change.
   Any other change stops the task: restore atomically with `cp
   "$TMPDIR/Cargo.lock.pre-1.2" Cargo.lock` and report `stop:
   unrelated-move <package>`.
4. Confirm the redis feature surface still resolves after the move:
   `cargo tree --locked -p camel-component-redis --all-features -e
   features -i redis` must list `feature "tokio-comp"`, `feature
   "aio"`, `feature "script"`, `feature "sentinel"`, `feature
   "tls-rustls-webpki-roots"`, and `feature "tokio-rustls-comp"` on
   redis edges at the resolved version (other redis features, for
   example `cluster`, may also appear; absence of any named one
   stops the task with `stop: redis-feature-missing <name>`).
5. Return the inventory verbatim.

**Tests:**
- `cargo-update-redis`: setup is the lock after Task 1.1 → action
  is step 2 → assert exit code 0 and exactly one package changed.
- `redis-feature-tree`: setup is the moved lock → action is step 4
  → assert all six named redis features appear in the output.

**Acceptance:**
- `diff -u "$TMPDIR/Cargo.lock.pre-1.2" Cargo.lock` names only
  `redis`, with 0 added and 0 removed packages.
- The `cargo tree` output in the report contains all six named
  features.

- [x] 1.2

## Invariants

### Task 1.3: Prove TLS invariant and feature trees after the bump

**Files:**
- none (evidence only; no file changes)

**Steps:**
1. Re-run the three rustls inverse trees on the bumped lock,
   writing each output to a temp file under `$TMPDIR` (for example
   `"$TMPDIR/ring-after-workspace.txt"`; never into the worktree):
   `cargo tree --locked --workspace -e features -i rustls`,
   `cargo tree --locked --workspace --all-features -e features -i
   rustls`, and `cargo tree --locked -p camel-cli -e features -i
   rustls`. Record each tree exit code separately, then count
   `grep -c 'rustls feature "ring"'` on each file (`grep -c` exits
   1 when the count is 0; that is not a failure). From the
   `--all-features` output, quote the lines naming
   `kube-client v<resolved-version>` and `redis v<resolved-version>`
   (resolved versions from Tasks 1.1 and 1.2); absence of either
   stops the task with `stop: bumped-lock-not-resolved`, proving
   this task ran against the bumped lock.
2. Run `cargo tree --locked --workspace --all-features -i ring
   --depth 1` and quote its full output verbatim in the report
   (about 5 lines). The direct dependents of `ring` must be a
   subset of the base set recorded in Task 1.1 step 1 (base:
   `rcgen`, `x509-parser`). A new direct dependent stops the task:
   report `stop: ring-dependent <package>`.
3. Run `cargo tree --locked -p camel-platform-kubernetes -e
   features -i kube`. Assert the output shows `feature "client"`,
   `feature "rustls-tls"`, `feature "aws-lc-rs"`, `feature
   "runtime"`, and `feature "derive"` on kube edges at the resolved
   version from Task 1.1.
4. Return the three `rustls feature "ring"` counts (before values
   from Task 1.1 step 1, after values from here), all tree exit
   codes, the quoted kube-client and redis lines, the full depth-1
   ring output, and the five-feature evidence.

**Tests:**
- `ring-count-workspace`: setup is the bumped lock → action is the
  first command in step 1 → assert tree exit 0 and count 0.
- `ring-count-all-features`: setup is the bumped lock → action is
  the second command → assert tree exit 0 and count 0.
- `ring-count-cli`: setup is the bumped lock → action is the third
  command → assert tree exit 0 and count 0.
- `ring-dependents-confined`: setup is the bumped lock → action is
  step 2 → assert depth-1 dependents are a subset of the base set.

**Acceptance:**
- All three ring counts are 0 and quoted with their before-values.
- The five kube features are quoted from the tree output.
- No new depth-1 `ring` dependent appears, or the task reports the
  stop line instead of passing.

- [x] 1.3

## Consumer crates

### Task 1.4: Run consumer crate test suites

**Files:**
- none (evidence only; no file changes)

**Steps:**
1. Run `cargo test --locked -p camel-platform-kubernetes`.
   Expected: pass. Note in the report that `wiring_test.rs`
   returns early without a kubeconfig while the `src/` unit tests
   exercise the fake API.
2. Run `cargo test --locked -p camel-component-redis
   --all-features`. Expected: pass. `--all-features` is required
   because the crate declares `default = []` and gates its TLS,
   sentinel, and cluster tests behind features.
3. Run `cargo test --locked -p camel-redis-repo --all-features`.
   Expected: pass, for the same `default = []` reason.
4. Name the Docker-only suites that stay CI-owned in your report:
   `kubernetes_test`, `redis_test`, `redis_repositories_test`,
   `camel-integration-test --features redis`, and the camel-cli
   `itest-e2e` scenario tests. Do not run them and do not claim
   they passed.
5. Return, for each of the three commands: the exact command line
   run, the exit code, every line beginning with `Running`, and
   every `test result:` line verbatim. For every `unittests` and
   `tests/*` binary suite assert `passed` is greater than 0 and
   `failed` is 0; a `0 passed` binary suite or a missing
   `--all-features` flag does not count as a pass. For `Doc-tests`
   suites assert only `failed` is 0 (0 passed is expected:
   camel-platform-kubernetes and camel-redis-repo have zero
   doc-tests at base). Any
   failure stops the task: report `stop: test-failure <crate>
   <test-name>` with the failure output excerpt. Editing any
   source, manifest, or test file to silence a failure is
   forbidden.

**Tests:**
- `kubernetes-crate-tests`: setup is the bumped lock → action is
  step 1 → assert exit 0 and every suite reports `ok`.
- `redis-component-tests`: setup is the bumped lock → action is
  step 2 → assert exit 0 and every suite reports `ok`.
- `redis-repo-tests`: setup is the bumped lock → action is step 3
  → assert exit 0 and every suite reports `ok`.

**Acceptance:**
- All three commands exit 0, every `unittests`/`tests/*` suite
  shows `passed` > 0 and `failed` = 0, every `Doc-tests` suite
  shows `failed` = 0, and the exact commands plus `Running`/`test
  result:` lines are quoted; any failure reports the stop line
  and the task does not pass.
- The report names the five CI-owned Docker suites.

- [x] 1.4

### Task 1.5: Run the camel-cli closure oracle without touching the fixture

**Files:**
- `crates/camel-cli/tests/fixtures/default-deptree.txt` (not modified)

**Steps:**
1. Run `cargo test --locked -p camel-cli --test feature_profiles`.
   Expected:
   pass, because the golden comparison canonicalizes package
   versions on both sides (rc-2eal2), so the kube, redis, and ahash
   version moves cannot fail it.
2. Run `git status --porcelain -- crates/camel-cli/tests/fixtures/default-deptree.txt`.
   Expected: no output. The fixture stays byte-identical in this
   change even though it still records kube v5.2.0 and redis
   v1.8.x-era version lines; the test comparison ignores versions
   by design.
3. If the oracle fails, do not edit the fixture and do not
   regenerate it. Report `stop: closure-drift` with the test's
   `missing` and `extra` line lists verbatim.
4. Return the exact command line run, the exit code, the verbatim
   `default_closure_matches_golden` result line ending in `ok`,
   every line beginning with `Running`, and every `test result:` line. Assert
   `passed` > 0 and `failed` = 0 for every suite; a filtered or
   empty run does not count as a pass. Return the fixture status
   output from step 2 as well.

**Tests:**
- `feature-profiles-oracle`: setup is the bumped lock and the
  untouched fixture → action is step 1 → assert exit 0, the quoted
  `default_closure_matches_golden` result line ending in `ok` present, and every
  suite `passed` > 0 with `failed` = 0.
- `fixture-untouched`: setup is the completed step 1 → action is
  step 2 → assert the porcelain output is empty.

**Acceptance:**
- `cargo test --locked -p camel-cli --test feature_profiles` exits
  0 with the `default_closure_matches_golden` ok-line quoted and every
  suite `passed` > 0, `failed` = 0.
- `git status --porcelain` for the fixture path is empty.

- [x] 1.5

### Task 1.6: Build and clippy the touched crates

**Files:**
- none (evidence only; no file changes expected)

**Steps:**
1. Run `cargo build --locked -p camel-platform-kubernetes -p
   camel-component-redis -p camel-redis-repo -p camel-cli`.
   Expected: exit 0. A failure stops the task: report `stop:
   build-failure` with the error excerpt. Editing source,
   manifests, or adding `#[allow]` attributes to silence a
   failure is forbidden.
2. Run `cargo clippy --locked -p camel-platform-kubernetes -p
   camel-component-redis -p camel-redis-repo --all-features
   --all-targets -- -D warnings`. Expected: exit 0. `--all-features`
   matches the Task 1.4 test feature set, so the feature-gated code
   paths are clippy-covered locally, not only by the merge-gate
   sweep. Run `cargo clippy --locked -p camel-cli --all-targets --
   -D warnings`. Expected: exit 0. A failure stops the task:
   report `stop: clippy-failure` with the lint excerpt; silencing
   edits are forbidden as in step 1.
3. Run `cargo fmt --check --all`. Expected: exit 0 (this change
   touches no source, so any formatting failure pre-exists: report
   it verbatim and mark the task's fmt criterion as pre-existing,
   do not reformat unrelated files).
4. Run `git status --porcelain` and `git diff --name-only
   004df955b` (the branch base commit, so per-task commits and
   uncommitted changes both count). Assert every changed or
   untracked path is either `Cargo.lock` or under
   `openspec/changes/kube-redis-bump/` (that directory carries the
   change artifacts, plan-bless records, and checkbox ticks). Any
   other path — source, manifest, fixture, `.opencode/*`,
   `.github/*`, or a leftover temp file in the worktree — fails
   the task: report `stop: stray-change <path>`.
5. Return each exit code and both git outputs verbatim.

**Tests:**
- `consumer-build`: setup is the bumped lock → action is step 1 →
  assert exit 0.
- `consumer-clippy`: setup is the bumped lock → action is step 2 →
  assert exit 0 for both clippy invocations.

**Acceptance:**
- Build and both clippy invocations exit 0, or the task reports
  its stop line and does not pass.
- Fmt check exit code is quoted; a failure is reported as
  pre-existing with evidence, never fixed by reformatting.
- `git status --porcelain` plus `git diff --name-only 004df955b`
  show no changed or untracked path outside `Cargo.lock` and
  `openspec/changes/kube-redis-bump/`, and no stray temp files.

- [x] 1.6
