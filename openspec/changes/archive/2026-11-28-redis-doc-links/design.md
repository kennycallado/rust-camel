# Design: redis-doc-links

## Context

The ticket `rc-ys8we` was filed on 2026-11-18 from mission 597 against main
`2942dfe79`. On this branch (main `be3e6a26c`) the default-feature acceptance
command is already green: the twelve doc-link sites named by the ticket were
downgraded to plain code spans in `82669850d` ("feat(redis): SCAN family with
cursor iteration", 2026-11-21), three days after the ticket was filed. That
commit never mentioned `rc-ys8we`, so the ticket stayed open.

Verification already performed before authoring this change:

- `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-component-redis --no-deps`
  on a fresh `CARGO_TARGET_DIR`: exit 0, 0 warnings.
- Negative controls: re-linking `reply_to_body` in
  `commands/mod.rs:575` and `BatchEntryError` in
  `transport_error.rs:618` each made the same command exit 101 with
  `private_intra_doc_links`; both edits were reverted and the tree is clean.
- `--all-features`: exit 101 on `topology.rs:394`. A default-feature build
  leaves `#[cfg(feature = "sentinel"/"tls"/"cluster")]` items undocumented,
  so this class was invisible to the ticket's command. Replacing that one
  private link with a code span makes the all-features run exit 0.

## Fixed-link table

Rows 1-12 are doc-comment edits already on main in `82669850d`; row 13 is the
one repair this change makes. Pre-fix line numbers refer to `2942dfe79` and
current line numbers to `be3e6a26c`. "Before" shows only the changed token; the
surrounding prose is unchanged.

| # | File | Pre → now | Before | After | Target visibility |
|---|------|-----------|--------|-------|-------------------|
| 1 | `commands/mod.rs` | 574 → 575 | `` [`reply_to_body`] `` | `` `reply_to_body` `` | `pub(crate) fn` (line 436) |
| 2 | `executor.rs` | 549 → 554 | `` ([`Self::next_gen`]) `` | `` (`Self::next_gen`) `` | private struct field |
| 3 | `executor.rs` | 918 → 923 | `` [`RequestKind::Script`] `` | `` `RequestKind::Script` `` | `pub enum` in private `mod transport_error`, not re-exported |
| 4 | `executor.rs` | 931 → 936 | `` ([`invalidates_connection`](crate::transport_error::invalidates_connection)) `` | `` `invalidates_connection` `` | `pub fn` in private module, not re-exported |
| 5 | `transport_error.rs` | 618 | `` [`BatchEntryError`] `` | `` `BatchEntryError` `` | `pub(crate) struct` (line 360) |
| 6 | `transport_error.rs` | 630 | `` [`NOT_EXECUTED_SERVER_CODES`] `` | `` `NOT_EXECUTED_SERVER_CODES` `` | `pub(crate) const` (line 227) |
| 7 | `transport_error.rs` | 638 | `` [`NEVER_TRANSIENT_SERVER_CODES`] `` | `` `NEVER_TRANSIENT_SERVER_CODES` `` | `pub(crate) const` (line 236) |
| 8 | `transport_error.rs` | 642 | `` ([`invalidates_connection`]) `` | `` (`invalidates_connection`) `` | `pub fn` in private module |
| 9 | `transport_error.rs` | 691 | `` [`ScriptTerminalError`] `` | `` `ScriptTerminalError` `` | `pub(crate) struct` (line 294) |
| 10 | `transport_error.rs` | 695 | `` [`ScriptTerminalError`] `` | `` `ScriptTerminalError` `` | same as 9 |
| 11 | `transport_error.rs` | 698 | `` [`invalidates_connection`] `` | `` `invalidates_connection` `` | same as 8 |
| 12 | `transport_error.rs` | 713 | `` [`NOT_EXECUTED_SERVER_CODES`] `` | `` `NOT_EXECUTED_SERVER_CODES` `` | same as 6 |
| 13 | `topology.rs` | 394 | `` [`StandaloneTopology::new_with_ca`] `` | `` `StandaloneTopology::new_with_ca` `` | `pub(crate) fn` (line 75); docs public under `sentinel` + `tls` |

The ticket says "18+"; that is rustdoc's warning count (one per link
occurrence), while the edits are 12 doc lines. Row 13 is the extra occurrence
found by the all-features sweep.

Links that remain links are valid: `executor.rs:916` and `executor.rs:922`
link `crate::transport_error::retry_class_script` / `retry_class`; rustdoc
resolves them to the public re-exports in `config.rs:1898` / `config.rs:1895`
and renders `../config/fn.retry_class*.html`. They do not warn and need no
change.

## Approach

One doc-comment repair (row 13), then verification. The sweep is two
`cargo doc` runs — default features and `--all-features` — because a
default-feature run does not document `#[cfg(feature = ...)]` items, and the
mission's acceptance command alone would miss row 13. A negative control per
feature set proves the lint is armed, so the green runs are not vacuous.

The all-features run is red-first: the worker captures exit 101 on
`topology.rs:394`, applies the one-line edit, and re-runs to exit 0.

## Affected crates

- `camel-component-redis`: one doc-comment line in `topology.rs`; verified
  with the default and all-features doc builds and a test-target compile.
- `AGENTS.md`: not modified. Follow-up bd recommends adding
  `-p camel-component-redis` to the `doc-build` gate. The gate list is shared
  with CI, so the order keeps it out of this diff.

## Architecture boundaries

None. No runtime, DSL, component-execution, service, language or function
surface changes. No visibility or lint-allow changes.

## Gate-coverage recommendation

**Yes — the `doc-build` gate should cover `camel-component-redis`.** The crate
is published and exposes documented public API; the gate cost is one `-p`
argument on a workspace that CI already builds; the crate is green today, so
adding it is safe.

Caveat recorded for the follow-up: the gate's `cargo doc` invocation runs
default features, so feature-gated docs (exactly the class fixed in row 13)
remain unchecked. Whether to add an all-features leg, and which other
component crates should join the list, is a wider policy decision noted in the
follow-up bd, not decided here.

## Alternatives considered

- Re-apply rows 1-12 here: rejected — already on main since `82669850d`; a
  duplicate diff would misrepresent the history.
- Leave row 13 broken because the mission's command passes: rejected — it is
  the same defect class, the sweep requirement covers it, and the fix is one
  line.
- Widen the private helpers to `pub`: rejected by the order and by API
  hygiene; the prose stands on its own with code spans.
- `#[allow(rustdoc::private_intra_doc_links)]` or `#[doc(hidden)]`: rejected;
  they hide a real doc defect instead of fixing it.
- Add `-p camel-component-redis` to the gate in this diff: rejected; the
  order reserves that one-line change for a separate bd because the gate list
  is shared with CI.
