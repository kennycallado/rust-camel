# Tasks: jms-support-pool-config-dedupe

<!-- Single-phase change: no ## Phase N headings (design.md has no ## Phases
     section). One atomic task: the visibility widening and the literal
     conversion must land together or the slice is half-done. -->

## camel-test (tests/support only)

### Task 1.1: Convert the fifth JmsPoolConfig literal to the shared pool_config builder

**Files:**
- `crates/camel-test/tests/support/jms.rs` (modified)
- `crates/camel-test/tests/support/jms_credentials_cases.rs` (modified)

**Steps:**
1. In `crates/camel-test/tests/support/jms.rs`: change the builder signature
   at line 22 from `fn pool_config(` to `pub(crate) fn pool_config(`. Do not
   change the parameter list, body, or `-> JmsPoolConfig` return type.
2. In the same file, replace line 14 of the builder doc comment
   (`/// Builds the single-broker pool config every JMS fixture in this module`)
   with exactly these two lines. Every other doc-comment line stays as-is:
   ```rust
   /// Builds the single-broker pool config every JMS fixture in the
   /// `jms_test` harness
   ```
3. In `crates/camel-test/tests/support/jms_credentials_cases.rs`: delete
   `use std::collections::HashMap;` (line 27) — its only use was the literal's
   `HashMap::from`.
4. In the same file, replace the three-line `camel_component_jms` import
   (pre-edit lines 33–35) with exactly this one line (rustfmt-canonical,
   92 columns):
   ```rust
   use camel_component_jms::{BrokerType, CapabilityRequirements, JmsBridgePool, JmsComponent};
   ```
5. In the same file, add `use super::support::jms::pool_config;` after the
   `use super::support::activemq::{...};` block (lines 38–40) and before
   `use super::support::wait::wait_until;` (line 41) — rustfmt-canonical
   position (verified during the spec bless).
6. In the same file, replace the literal inside `dedicated_jms_component`
   (lines 77–91: `let pool_config = JmsPoolConfig { ... };`) with:
   ```rust
   let pool_config = pool_config(
       broker.broker_url.clone(),
       BrokerType::ActiveMq,
       Some(ACTIVEMQ_USER),
       Some(ACTIVEMQ_PASSWORD),
       90_000,
   );
   ```
   Keep the surrounding code (`JmsBridgePool::from_config(pool_config)
   .expect("dedicated JMS pool config")`, the `bridge_bg_rt` slot start, the
   90 s `tokio::time::timeout`, and `JmsComponent::with_scheme("jms", pool)`)
   byte-identical. Field equivalence is proven in `design.md` (audit table):
   same `max_bridges=1`, key `"default"`, `BrokerType::ActiveMq`,
   `ACTIVEMQ_USER`/`ACTIVEMQ_PASSWORD` (`pub const &str`), `tls=None`,
   `bridge_start_timeout_ms=90_000`, `..JmsPoolConfig::default()`.

**Tests:** (this is a test-harness-internal refactor with no new test cases;
the executable proof is compile + lint parity — no red/green step applies,
every gate below is expected green BEFORE and AFTER the edits; baseline
`--no-run` exit 0 recorded at mission start on a pristine worktree.
Every `cargo` command in this task runs with
`CARGO_TARGET_DIR=/home/shared/tmp/jms-support-pool-config-dedupe/target`.)
- `jms_test_no_run_compile`: setup = worktree at the blessed-plan commit →
  action = `cargo test -p camel-test --features integration-tests --no-run` →
  assert = exit 0 and a `tests/jms_test.rs` binary among the built
  executables.
- `clippy_all_targets_clean`: setup = edits from steps 1–6 applied →
  action = `cargo clippy -p camel-test --features integration-tests
  --all-targets -- -D warnings` → assert = exit 0 (prototype run during the
  spec bless already exited 0 with this exact edit set).
- `fmt_clean`: setup = edits applied → action = `cargo fmt --check -p
  camel-test` → assert = exit 0.

**Acceptance:**
- Before the first edit, capture the starting commit:
  `BASE=$(git -C /home/shared/rust-camel-worktrees/jms-support-pool-config-dedupe rev-parse HEAD)`
  (the plan-bless commit). After the edits,
  `git -C /home/shared/rust-camel-worktrees/jms-support-pool-config-dedupe diff --numstat $BASE`
  prints exactly two lines (columns: added, removed, path):
  `3 2 crates/camel-test/tests/support/jms.rs`
  `9 19 crates/camel-test/tests/support/jms_credentials_cases.rs`
  and `git -C /home/shared/rust-camel-worktrees/jms-support-pool-config-dedupe status --porcelain`
  lists no path other than those two files.
- `grep -c "JmsPoolConfig {" crates/camel-test/tests/support/jms_credentials_cases.rs`
  prints `0` (literal gone).
- `grep -n "HashMap\|BrokerConfig" crates/camel-test/tests/support/jms_credentials_cases.rs`
  prints nothing (unused imports removed).
- `grep -c "^use super::support::jms::pool_config;" crates/camel-test/tests/support/jms_credentials_cases.rs`
  prints `1` (import present) and
  `grep -c "let pool_config = pool_config(" crates/camel-test/tests/support/jms_credentials_cases.rs`
  prints `1` (builder call replaces the literal).
- `grep -n "pub(crate) fn pool_config(" crates/camel-test/tests/support/jms.rs`
  matches exactly once.
- `grep -c 'every JMS fixture in this module' crates/camel-test/tests/support/jms.rs`
  prints `0` and
  `grep -c '^/// .jms_test. harness$' crates/camel-test/tests/support/jms.rs`
  prints `1` (doc comment states the cross-module use). Single-quote both
  patterns.
- All three Tests commands exit 0.
- `openspec validate jms-support-pool-config-dedupe --type change --json`
  exits 0 and reports `"valid": true` (proposal.md acceptance criterion 4).
- `cargo test -p camel-test --features integration-tests --no-run` exit 0
  re-confirmed after the edits (post-change evidence for the park report).

A `grep -c` with zero matches prints `0` and exits 1: judge the printed count,
not the exit status.

- [x] 1.1
