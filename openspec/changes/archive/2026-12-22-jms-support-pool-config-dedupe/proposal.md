# Proposal: jms-support-pool-config-dedupe

## Why

Mission 544 (rc-fpn7p) deduped four hand-rolled `JmsPoolConfig` literals in
`crates/camel-test/tests/support/jms.rs` behind a private
`pool_config(url, broker_type, username, password, bridge_start_timeout_ms)`
builder. One structurally identical literal was left behind in the sibling
file under `tests/support/`, `crates/camel-test/tests/support/jms_credentials_cases.rs`
— compiled as a crate-root child module of the `jms_test` binary via
`#[path]`, not as a child of `support` —
(`dedicated_jms_component`, mission 5.5 credentials battery): ActiveMq,
`ACTIVEMQ_USER`/`ACTIVEMQ_PASSWORD`, `max_bridges=1`, key `"default"`,
`tls=None`, `bridge_start_timeout_ms=90_000`. It was left untouched because
544's scope ended at `jms.rs`. The builder is private (`fn`), so the sibling
module cannot call it. bd follow-up **rc-w80gl** (p3 task).

## What Changes

- Widen `pool_config` in `tests/support/jms.rs` from `fn` to `pub(crate) fn`
  and adjust its doc comment to state the cross-module use.
- Replace the inline `JmsPoolConfig` literal in
  `tests/support/jms_credentials_cases.rs::dedicated_jms_component` with a
  builder call using byte-identical values.
- Drop the imports that become unused in `jms_credentials_cases.rs`
  (`HashMap`, `BrokerConfig`, `JmsPoolConfig`).

Excluded (unchanged, out of scope): the remaining `JmsPoolConfig` literals in
`crates/camel-test/src/bin/jms_crash_probe.rs` (bin target in `src/`, keyed
`BROKER_NAME`, not `"default"`) and inside `crates/components/camel-jms/src/**`
(the owning crate's own unit scaffolding; sharing cross-crate would change the
public API / credentials model — a non-goal per rc-w80gl). No production
`src/**`, no `docs/**`.

## Acceptance criteria

- `dedicated_jms_component` builds its pool config via the shared builder;
  every field value is byte-identical to the removed literal (audit table in
  `design.md`).
- `cargo test -p camel-test --features integration-tests --no-run` exits 0
  before and after (compiles the harness; required by the camel-test lane).
- `cargo clippy -p camel-test --features integration-tests --all-targets --
  -D warnings` exits 0 (no unused imports, no dead-code regressions).
- `openspec validate jms-support-pool-config-dedupe --type change --json`
  passes with `skip_specs: true` (test-support dedupe, no product behavior).

## Risk budget

Low: test-harness-internal refactor, no runtime code touched. Acceptable risk:
import-list churn in `jms_credentials_cases.rs` (caught by clippy `-D
warnings`). Out of bounds: credentials-model changes, cross-crate helpers,
Docker-backed suite execution, new fixtures.

Affected crates: `camel-test` (tests/support only). bd: rc-w80gl.
