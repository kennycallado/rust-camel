# Design: jms-support-pool-config-dedupe

## Approach

Convert the fifth hand-rolled `JmsPoolConfig` literal to the existing builder
by widening its visibility one step. Probe results (mission 819, pre-design):

### Module inclusion layout (probe)

- `tests/jms_test.rs` is the test-binary crate root and is entirely gated by
  `#![cfg(feature = "integration-tests")]`.
- It declares `mod support;` plus focused scenario modules via `#[path]`:
  `#[path = "support/jms_credentials_cases.rs"] mod jms_credentials_cases;`.
  So `jms_credentials_cases` is a **crate-root child**; its `super` is the
  crate root. That is why it imports helpers as `super::support::activemq`,
  `super::support::wait`, `super::support::{bridge_bg_rt, init_tracing}`.
- `tests/support/mod.rs` declares `#[cfg(feature = "integration-tests")] pub
  mod jms;` (line 135), so `support::jms` is already `pub`.
- Therefore `pool_config` in `support/jms.rs` needs **`pub(crate)`**: visible
  to `super::support::jms::pool_config` from the sibling crate-root module.
  `pub(super)` would only reach the `support` module itself — wrong here.
- Dead-code safety: `support/jms.rs` has a file-level `#![allow(dead_code)]`
  (line 1), matching the support style used across `tests/support/` (e.g.
  `#[allow(dead_code)] // not every test binary including `support` uses it`
  in `mod.rs`). Widened visibility cannot regress `--no-run` builds of other
  test binaries that include `support` without `integration-tests` (the module
  is feature-gated out there anyway).

### Builder vs literal field audit (byte-identical)

| Field | Builder `pool_config` (jms.rs:22–43) | Literal (jms_credentials_cases.rs:77–90) | Match |
|---|---|---|---|
| `max_bridges` | `1` | `1` | ✓ |
| brokers key | `"default".to_string()` | `"default".to_string()` | ✓ |
| `broker_url` | param `String` | `broker.broker_url.clone()` | ✓ arg |
| `broker_type` | param `BrokerType` | `BrokerType::ActiveMq` | ✓ arg |
| `username` | `username.map(str::to_string)` | `Some(ACTIVEMQ_USER.to_string())` | ✓ arg `Some(ACTIVEMQ_USER)` |
| `password` | `password.map(str::to_string)` | `Some(ACTIVEMQ_PASSWORD.to_string())` | ✓ arg `Some(ACTIVEMQ_PASSWORD)` |
| `tls` | `None` | `None` | ✓ |
| `bridge_start_timeout_ms` | param `u64` | `90_000` | ✓ arg |
| remainder | `..JmsPoolConfig::default()` | `..JmsPoolConfig::default()` | ✓ |

`ACTIVEMQ_USER`/`ACTIVEMQ_PASSWORD` are `pub const &str` (`"admin"`/`"admin"`,
`support/activemq.rs:30–31`), matching the `Option<&str>` parameters. The call
convention `let pool_config = pool_config(...)` (binding shadowing the fn on
the RHS) is the established pattern inside `jms.rs` itself (lines 67, 98, 127,
162).

### Sixth-literal sweep (probe)

`grep -rn "JmsPoolConfig {" crates/**/tests` finds exactly **one** remaining
literal in the test harness: the target literal. Other occurrences are out of
scope by construction:

- `tests/core_catalog_real_metadata_test.rs:170` uses
  `JmsPoolConfig::single_broker(...)` — a constructor, not a literal.
- `src/bin/jms_crash_probe.rs:104` — bin target in `src/`, key
  `BROKER_NAME.to_string()` (≠ `"default"`); mission order constrains edits to
  `tests/support/`. Recorded as a candidate follow-up, not done here.
- `crates/components/camel-jms/src/**` (~25 sites) — the owning crate's own
  scaffolding; sharing across crates would change the public API /
  credentials model, an explicit non-goal of rc-w80gl.
- `examples/jms-container-example/src/main.rs:171` — standalone example
  crate outside `crates/` (key `"default"`, Artemis, `BROKER_USER`/
  `BROKER_PASS`, 90_000, `..default()`); not a test fixture, outside the
  order's path constraint.

### Edits

1. `tests/support/jms.rs`: `fn pool_config(` → `pub(crate) fn pool_config(`;
   doc first line "every JMS fixture in this module" → "every JMS fixture in
   the `jms_test` harness" (accuracy for the new caller); rest of the doc
   stays valid.
2. `tests/support/jms_credentials_cases.rs`:
   - add `use super::support::jms::pool_config;` next to the existing
     `super::support` imports (one module per `use`, ADR-0091 style);
   - replace the literal (lines ~76–91) with the five-argument builder call
     using the audited values;
   - remove now-unused imports: `use std::collections::HashMap;`,
     `BrokerConfig`, and `JmsPoolConfig` from the `camel_component_jms` use
     list (`BrokerType`, `CapabilityRequirements`, `JmsBridgePool`,
     `JmsComponent`, `Arc`, `Duration` all remain used).

## Affected crates

- `camel-test`: `tests/support/jms.rs`, `tests/support/jms_credentials_cases.rs`
  only. No production code, no other crate.

## Architecture boundaries

Test-support-only refactor inside the `camel-test` integration harness. No
runtime, DSL, component, service, language, or function surface changes; no
data/control-plane interaction. `JmsPoolConfig` itself (camel-jms `config.rs`)
is untouched.

## Spec decision

`skip_specs: true` — test-support dedupe with byte-identical fixture values;
no product behavior is added or changed, so no capability requirement or
scenario is created or modified. Validation gate still runs
(`openspec validate ... --type change`).

## Tests

The change is test-harness internal; proof is compile + lint parity, not new
test design (no test cases exercise builder wiring beyond what compiles the
harness):

- Baseline and post-change: `cargo test -p camel-test --features
  integration-tests --no-run` exit 0 (compiles `jms_test` incl. the
  `#[path]`-included `jms_credentials_cases` module and `support/jms`;
  required by the camel-test lane row).
- Post-change: `cargo clippy -p camel-test --features integration-tests
  --all-targets -- -D warnings` exit 0.
- Docker-backed `jms_test` execution is NOT run (CI/infra-owned), per mission
  order.

## Alternatives considered

- **Move the builder to a shared support helper** (mod.rs or new module) —
  rejected: `support::jms` is already `pub`; one-visibility-word change is the
  minimal slice, and the builder's doc/comment context lives with the four
  existing call sites in `jms.rs`.
- **`pub` (not `pub(crate)`)** — rejected: the module path (`mod support;`
  private in every test binary) already prevents any reach beyond the
  `jms_test` crate, so plain `pub` declares more visibility than the path can
  use; `pub(crate)` states exactly the intended boundary.
- **Convert `src/bin/jms_crash_probe.rs` too** — rejected: outside the order's
  path constraint (`tests/support/` only) and keyed differently; noted as a
  follow-up candidate in the audit.
- **Replace `dedicated_jms_component` with `support::jms::jms_component_for_broker`**
  (`jms.rs:161–180`) — deferred, not done here: after this change that twin
  builds the byte-identical config and performs the same eager slot start, but
  swapping the fixture over also replaces the explicit
  `tokio::time::timeout(Duration::from_secs(90), handle)`
  (`jms_credentials_cases.rs:98–103`) with the internal
  `bridge_start_timeout_ms` bound + `allow-test-wait` marker
  (`jms.rs:172–178`) and `.expect(...)` with `.unwrap()` — an await-semantics
  change verifiable only under Docker-backed `jms_test`, which the order
  excludes. rc-w80gl also mandates byte-identical values for the literal
  conversion. Recorded as a follow-up candidate (dedupe the fixture
  *function*, not only the literal).
