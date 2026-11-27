# Proposal: allow-deprecated-ratchet

## Why

ADR-0090 sets the pre-1.0 policy: delete, do not hide. The xtask command
`lint-no-deprecated` flags each declared `#[deprecated]` attribute. It lets an
`#[allow(deprecated)]` attribute pass, and two unit tests assert that pass
(`allow_deprecated_passes`, `cfg_attr_allow_deprecated_passes`).

No gate stops a change from silencing a deprecation warning in place of
removing the call. Four suppressions exist, all from before the 2026-11-26/27
fleet window.

| File | Line | Item that carries the attribute |
|---|---|---|
| `crates/camel-processor/src/lib.rs` | 87 | `pub use` of five `error_handler` items |
| `crates/camel-test/src/harness.rs` | 467 | `tst006_error_handler_invoked_on_failure` |
| `crates/camel-test/src/harness.rs` | 511 | `tst007_dead_letter_channel_receives_failed_exchange` |
| `crates/components/camel-component-mcp/tests/server_resource_dispatch_test.rs` | 278 | `resources_subscribe_declines` (it calls the deprecated rmcp `subscribe` method on purpose) |

bd: `rc-efo1d`.

## What Changes

Included:

- `lint-no-deprecated` flags each `allow(deprecated)` or `expect(deprecated)`
  suppression with no `// allow-deprecated: <reason>` marker, or with an empty
  reason. The `cfg_attr` form follows the same rule.
- The new file `scripts/xtask/ratchet-allow-deprecated.max` holds the
  permitted number of marked suppressions, 4. The lint fails when the marked
  count differs from that number.
- The four existing sites get a marker with a one-line reason. These edits
  add comment lines only.
- Unit tests in `scripts/xtask/src/lint_no_deprecated.rs` cover each rule.

Excluded:

- Any new `#[allow(deprecated)]`, and any change to an attribute, an import,
  or code at the four sites.
- A path allowlist. The mission order names the `lint-test-sleep` mechanism:
  an inline marker plus a ratchet file.
- Roots other than `crates/` and `bridges/`. A suppression in `scripts/`,
  `examples/`, `benchmarks/`, or `fuzz/` passes the lint. bd `rc-2y2fz` tracks
  a wider walk.
- The gate registry and the CI workflow. `cargo xtask lint-no-deprecated` is
  already a `## QUALITY GATES` entry and a CI step.

Affected crates: `xtask` (logic and tests). Comment-only edits in
`camel-processor`, `camel-test`, and one `camel-component-mcp` test file.

## Acceptance criteria

- An unmarked suppression fails `cargo xtask lint-no-deprecated`. The output
  names the file, the line, and the required marker format.
- A suppression with an empty reason fails in the same way.
- `#[cfg_attr(.., allow(deprecated))]` and `#[expect(deprecated)]` follow the
  same rules.
- A marked count of 5 or of 3 with ratchet value 4 fails the lint. The message
  names `scripts/xtask/ratchet-allow-deprecated.max` and both numbers. A count
  below the value also says to shrink the file.
- Four marked suppressions with ratchet value 4 pass.
- A moved marked site passes. The lint does not read the site list in the
  ratchet header.
- A declared `#[deprecated]` attribute still fails the lint in the bare form,
  the `cfg_attr` form, and the `deprecated(since = ..)` form.
- The diff at the four sites adds comment lines only.
- `cargo xtask lint-no-deprecated` exits 0 on the finished branch.

## Risk budget

Acceptable: a stricter gate. A suppression without a marker fails with a
remedy in its own output line.

Out of bounds: a change in source behavior, a new suppression, a higher
ratchet value, and an edit to the gate registry or the CI workflow.
