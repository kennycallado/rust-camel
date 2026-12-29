# Proposal: file-path-race-adr

## Why

GitHub AI Scan alert #11 (low, CWE-367) and the e_opus ruling of 2026-12-28
(item 9) identify the remaining concurrent-symlink race in `camel-file`.
`crates/components/camel-file/CONTEXT.md` documents the residual for the
producer and the consumer move path. The owner accepted ruling option (a):
record the residual as an accepted risk in a new ADR that extends ADR-0078,
with the ADR-0032 threat model. `rc-0ks57` closed the deterministic producer
escape and `rc-74n5d` closed the deterministic consumer open and move escapes.
The concurrent race stays open by design.

## What Changes

- New `docs/adr/0109-file-path-race-accepted-residual.md` records:
  - the concurrent-symlink race for producer and consumer paths (validation to
    open/rename windows; post-create re-verification rejects a symlink present
    at check time, but a symlink swapped in after the check can still send a
    write or rename outside the base, and directories created during the race
    may remain);
  - the threat model: ADR-0109 classifies a local writer inside the configured
    base as trusted operator configuration, consistent with ADR-0032; the
    untrusted input is route and message data, not the filesystem author. The
    operator must keep untrusted parties from creating symlinks or directories
    inside a configured base;
  - the accepted-residual rationale, residual exposure, and the clean-up path
    (descriptor-relative confinement, tracked as P4 `rc-5izks`);
  - that this ADR records a decision only and adds no mitigation.
- ADR-0078 gains a cross-reference row to ADR-0109.
- `crates/components/camel-file/CONTEXT.md` gains one pointer line to ADR-0109.
- `.openspec.yaml` sets `skip_specs: true` with a reason: no behavioral
  requirement changes.

Excluded: Rust source, other crates, descriptor-relative confinement
(option (b), P4 `rc-5izks`), GitHub state, archive, merge.

Affected crate: `camel-component-file` (documentation pointer only). No
runtime or API change.

## Acceptance criteria

- ADR-0109 exists at the next sequential number and follows the repo ADR
  format (Status, Date, Source, Cross-refs, Context, Decision, Consequences).
- ADR-0109 covers items (i) to (iv) of the mission deliverable and cites
  ADR-0078, ADR-0032, `rc-0ks57`, `rc-74n5d`, and `rc-5izks`.
- ADR-0078 gains a header bullet (`Extended by:`) citing ADR-0109 without unrelated rewrites.
- `crates/components/camel-file/CONTEXT.md` changes by one pointer line only.
- `openspec validate file-path-race-adr --type change --strict --json` exits 0.
- `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`,
  `cargo xtask lint-ignore`, and `cd docs && mdbook test` exit 0.
- No Rust source, other crate, `.github`, `.opencode`, or flake files change.

## Risk budget

Acceptable: prose and cross-reference wording, one CONTEXT pointer line.
Out of bounds: new mitigation code, a spec delta, any runtime change, any file
outside the allowed scope. If `skip_specs` is rejected by the tool or a gate,
stop and park `blocked: scope-stop`.
