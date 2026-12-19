# Tasks: slim-flavor-partner-validate-test

## camel-cli

### Task 1.1: Gate the slim-blocked driver tests behind their build capabilities

**Files:**
- `crates/camel-cli/src/commands/test/driver_tests.rs` (modified)

**Steps:**
1. Add `#[cfg(feature = "integration-http")]` on
   `validate_only_partner_proxies_varying_query` (currently at line ~2719):
   the attribute goes BETWEEN the doc comment (`/// The pilot pattern ...`)
   and `#[tokio::test(flavor = "multi_thread")]`, in this order:
   doc comment, `#[cfg(feature = "integration-http")]`,
   `#[tokio::test(flavor = "multi_thread")]`.
2. Add `#[cfg(any(feature = "integration-http", feature = "integration-sql",
   feature = "integration-surreal", feature = "integration-redis"))]` on
   `scenario_doc_error_counts_as_parse_error` (currently at line ~1127),
   same placement: doc comment, the `#[cfg(any(...))]` attribute,
   `#[tokio::test(flavor = "multi_thread")]`. The `any(...)` set is exactly
   the four cfg arms under which `scenario.rs` compiles a BOOT_SCHEMES
   containing `direct` (the test's `full-boot-failure` diagnostic requires
   it); do NOT narrow it to `integration-http` alone.
3. Change nothing else in the file: no import edits, no assertion edits,
   no doc-comment edits.
4. Run the slim-flavor targeted proof (EXACT filter — expert plan-stage
   finding): `CARGO_TARGET_DIR=/home/shared/tmp/slim-flavor-partner-validate-test/target
   TMPDIR=/home/shared/tmp cargo test -p camel-cli --no-default-features
   --features flavor-slim --lib
   commands::test::driver_tests::validate_only_partner_proxies_varying_query`
   — must compile and select 0 tests (gate compiles the test out), exit 0.
5. Run the FULL slim flavor `--lib` suite:
   `cargo test -p camel-cli --no-default-features --features flavor-slim
   --lib` — must be green: `test result: ok` with `0 failed` (both gated
   tests compiled out; every remaining slim-compatible test passes).
6. Run the default-feature proof:
   `cargo test -p camel-cli --lib commands::test::` (default features) —
   must be green AND the lines
   `commands::test::driver_tests::validate_only_partner_proxies_varying_query ... ok`
   and
   `commands::test::driver_tests::scenario_doc_error_counts_as_parse_error ... ok`
   must appear (both tests still run under default features).
7. Run `cargo clippy -p camel-cli --all-targets -- -D warnings`, the
   slim variant `cargo clippy -p camel-cli --no-default-features
   --features flavor-slim --all-targets -- -D warnings`, and
   `cargo check -p camel-cli --no-default-features --features
   flavor-slim` (slim compile parity).
8. Run `cargo fmt --check --all` and `cargo xtask lint-unwrap`.
9. Check `df -h /home/shared` shows at least 55G available, then run the
   local gate sweep as a transient unit, blocking on its result IN-TURN
   (never detached across turns):
   `systemd-run --user --wait --pipe --collect
   --unit=gates-slim-flavor-partner-validate-test
   --working-directory=/home/shared/rust-camel-worktrees/slim-flavor-partner-validate-test
   --setenv=CARGO_TARGET_DIR=/home/shared/tmp/slim-flavor-partner-validate-test/target
   --setenv=TMPDIR=/home/shared/tmp
   nix develop -c bash scripts/gates-local.sh`.
   `--wait --pipe` streams the sweep output and makes systemd-run return
   the unit's exit status as its own exit code; `--collect` garbage-
   collects the unit afterwards. Capture the full output. Require BOTH:
   (a) systemd-run exits 0, and (b) the output contains a
   `PASS lane camel-cli` line for the AGENTS.md `## COMPONENT LANES`
   camel-cli row (`cargo test -p camel-cli --no-default-features
   --features flavor-regular,exec --no-fail-fast`) — sweep exit 0 alone
   proves nothing: `GATES_LANES=0`, `GATES_SKIP=lanes` or `GATES_ONLY`
   silently disable the lane phase (scripts/gates-local.sh:451-470).

**Tests:** (existing tests — verification specs, no new tests; this change
authors zero new test code)
- `validate_only_partner_proxies_varying_query` (existing, default
  features): setup — the test file writes Camel.toml + routes.yaml + a
  scenario doc with a `provisioning: harness` http partner; action —
  `run_tests` boots the doc; assert — `summary.exit_code == 0`, output
  contains `PASS` and `scenario[1] validate`.
  command: `cargo test -p camel-cli --lib
  commands::test::driver_tests::validate_only_partner_proxies_varying_query`.
  expected: PASS after the gate (unchanged under default features).
- `scenario_doc_error_counts_as_parse_error` (existing, default features):
  setup — scenario doc with `routeFiles: [missing.yaml]` +
  `send: direct:start`; action — `run_tests_full` boots; assert — exit 2,
  stderr names `full-boot-failure` and `missing.yaml`, JUnit counts one
  doc-error testcase.
  command: `cargo test -p camel-cli --lib
  commands::test::driver_tests::scenario_doc_error_counts_as_parse_error`.
  expected: PASS under default features and under any single
  integration-* feature build; compiled out only when none of the four
  integration features is enabled (slim).
- slim gating (compilation-level checks): commands:
  `cargo test -p camel-cli --no-default-features --features flavor-slim
  --lib commands::test::driver_tests::validate_only_partner_proxies_varying_query`
  (expected: exit 0, `0 tests run` — gated out) and
  `cargo test -p camel-cli --no-default-features --features flavor-slim
  --lib` (expected: `test result: ok`, `0 failed`) — before this change
  the first failed on the harness-partner test (exit-2 class naming
  `infra-unavailable` on its `summary.exit_code` assertion, NOT a
  cargo-level exit) and the second failed 694 passed / 1 failed on
  `scenario_doc_error_counts_as_parse_error` (`full-boot-failure`
  assertion vs the smoke-path `infra-unavailable` diagnostic).

**Acceptance:**
- Slim targeted proof exits 0 with the harness-partner test gated out
  (0 selected).
- Full slim `--lib` suite exits 0: `test result: ok`, `0 failed` —
  proving no other slim-blocked test remains.
- Default-feature `commands::test::` suite exits 0 and BOTH gated test
  names appear as `ok` in the output.
- Both clippy variants + slim check exit 0; `cargo fmt --check --all`
  exits 0; `cargo xtask lint-unwrap` exits 0.
- `bash scripts/gates-local.sh` (transient unit, `--wait --pipe`, polled
  in-turn) exits 0 AND its output contains `PASS lane camel-cli`; the
  park report names each executed gate and its exit code.
- `git diff` for the task touches ONLY the two `#[cfg(...)]` attribute
  lines in `driver_tests.rs` — no assertion weakened or removed.

- [x] 1.1
