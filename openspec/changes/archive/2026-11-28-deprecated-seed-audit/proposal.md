# Proposal: deprecated-seed-audit

## Why

Mission 625 seeded the `allow(deprecated)` ratchet at 4 and marked four
`#[allow(deprecated)]` sites with placeholder reasons ("seeded suppression,
audit in rc-rgajy"). ADR-0090 deletes rather than deprecates, so the
workspace holds no deprecated items of its own; three of the four
suppressions sit on items that are not deprecated (bd rc-rgajy). They hide
nothing, and a placeholder reason is indistinguishable from a real one —
which defeats the point of the marker rule.

## What Changes

- Audit the three seeded sites by removing each attribute and compiling the
  owning crate with deprecation warnings visible:
  - `crates/camel-processor/src/lib.rs` — `pub use` of five `error_handler`
    items: no warning appears → delete attribute, marker, and the now-dead
    `#[rustfmt::skip]` above the re-export.
  - `crates/camel-test/src/harness.rs` —
    `tst006_error_handler_invoked_on_failure`: no warning appears → delete
    attribute and marker.
  - `crates/camel-test/src/harness.rs` —
    `tst007_dead_letter_channel_receives_failed_exchange`: no warning
    appears → delete attribute and marker.
- Keep the fourth, real suppression (`resources_subscribe_declines` in
  `camel-component-mcp`, calling rmcp's deprecated `subscribe` on purpose);
  its marker already names the deprecated item.
- Shrink `scripts/xtask/ratchet-allow-deprecated.max` from 4 to 1 and update
  its inventory comment.
- Spec delta: a new requirement that a marker's reason names the deprecated
  item it silences, and the ratchet-equality requirement updated to the new
  count (1).
- Out of scope: lint parser changes, new dependencies, new test modules, any
  edit under `crates/components/camel-file/**` or
  `crates/camel-core/src/cache/`.

## Acceptance criteria

- Every audited site is deleted (attribute + marker); none is kept, because
  none produced a deprecation warning.
- `cargo xtask lint-no-deprecated` exits 0 with the ratchet at 1.
- `cargo test -p camel-test -- tst006 tst007` passes (behavioural coverage
  for the audited code is intact).
- `cargo test -p xtask` passes (ratchet-equality tests).
- No new suppression anywhere; no new dependency.

## Risk budget

- Acceptable: removing the `#[rustfmt::skip]` above the `error_handler`
  re-export (rustfmt accepts the block without it — verified with
  `cargo fmt -p camel-processor -- --check`).
- Out of bounds: extending the `lint-no-deprecated` parser, re-marking any of
  the three audited sites, touching mission 630's files.

Affected crates: camel-processor, camel-test, xtask (ratchet data file only).
Bd: rc-rgajy.
