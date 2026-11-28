# Design: deprecated-seed-audit

## Approach

Probe-then-delete, per the mission order's method. For each seeded site the
attribute was removed (marker kept), the owning crate was compiled with
deprecation warnings visible, and stderr was read directly — deprecation is a
warn-level lint, so exit status proves nothing. Both probe transcripts are
preserved under `/home/shared/tmp/deprecated-seed-audit/` and referenced
below.

## The three verdicts

| site | probe | stderr | verdict |
|---|---|---|---|
| `camel-processor/src/lib.rs` — `pub use error_handler::{...}` | `cargo build -p camel-processor` | 0 warnings (`probe1-camel-processor-stderr.log`) | DELETE attribute + marker |
| `camel-test/src/harness.rs` — `tst006_error_handler_invoked_on_failure` | `cargo test -p camel-test --features integration-tests --no-run` | 0 warnings (`probe2-camel-test-stderr.log`) | DELETE attribute + marker |
| `camel-test/src/harness.rs` — `tst007_dead_letter_channel_receives_failed_exchange` | same probe, same transcript | 0 warnings | DELETE attribute + marker |

No workspace item is deprecated — ADR-0090 deletes rather than deprecates,
and `lint-no-deprecated` flags declarations — so no warning could appear.
The only `deprecated` string matches in both transcripts are the worktree
path `.../deprecated-seed-audit/...` inside `Compiling`/`Executable` progress
lines; `grep -c '^warning'` is 0 for both logs.

Collateral cleanup (same commit): the `#[rustfmt::skip]` above the
`error_handler` re-export was seeded with the suppression and has no
remaining effect — `cargo fmt -p camel-processor -- --check` is clean without
it. Removed together with the suppression.

Behaviour check: `cargo test -p camel-test -- tst006 tst007` passes after the
deletions (2 passed, 0 failed). These two tests are the behavioural coverage
the suppressions sat on.

## Ratchet

`scripts/xtask/ratchet-allow-deprecated.max`: 4 → 1. Inventory comment
updated. The surviving entry is `resources_subscribe_declines`
(camel-component-mcp), whose marker already names the deprecated item it
silences (the rmcp `subscribe` method). `cargo xtask lint-no-deprecated`
exits 0 at count 1.

## Affected crates

- camel-processor: re-export attribute + dead skip removed; no API change.
- camel-test: two test attributes removed; tests unchanged and passing.
- xtask: ratchet data file only (`ratchet-allow-deprecated.max`).

## Architecture boundaries

No runtime, DSL, component, service, language, or function behaviour
changes; data/control plane untouched. Follows ADR-0090 (delete, do not
hide) and the `allow-deprecated-ratchet` spec. Respects mission 630's
ownership of `camel-file` and `camel-core/src/cache/` — untouched.
