# Proposal: gcache-log-policy

## Why

Mission 711's ADR-0012 census (bd rc-zmj25) recorded three `// log-policy: g:cache:*`
markers in `crates/camel-processor/src/cache_eip.rs` as "unclassified": they reuse the
ADR-0012 `<category>:<component>:<site>` naming convention without matching any taxonomy
category. bd rc-f62hz asks for an explicit classification ruling, applied to the markers
and mirrored in the crate CONTEXT table. Leaving a self-invented marker family in the
source defeats the lint's annotation grammar (`system-broken | outside-contract |
handler-owned`) and leaves the census table with a dangling "follow-up bd" note.

## What Changes

- Classify the three cache skip sites against ADR-0012 Taxonomy: **category (a)
  handler-owned** (pipeline processor invocation; the skip is not a failure — the
  handler owns the outcome). Full argument in `design.md`.
- Rename the three markers to the (a) annotation: `// log-policy: g:cache:*` →
  `// log-policy: handler-owned`. Log level stays `debug!` — exactly what the (a) row
  prescribes. No behaviour change of any kind.
- Update the three `crates/camel-processor/CONTEXT.md` ADR-0012 table rows plus the
  census prose (28 marker hits unchanged; 11→14 handler-owned, g:cache family retired).
- No ADR amendment: category (a) fits, so the smallest amendment is "none". No ADR is
  edited.

Explicitly excluded: cache behaviour, eviction policy, skip conditions, any file outside
`cache_eip.rs`, its CONTEXT rows and this change dir (mission order).

## Spec impact

None (`skip_specs: true`). The taxonomy is normative in ADR-0012, not in
`openspec/specs/`. Checked: no requirement, scenario or capability surface exists for
log-marker classification; the change re-labels comments only.

## Acceptance criteria

- The three markers carry the `handler-owned` annotation; levels unchanged (`debug!`).
- `crates/camel-processor/CONTEXT.md` rows match the new markers; census counts stay
  internally consistent (28 sites total).
- `cargo xtask lint-log-levels`, `cargo xtask lint-context-citations` pass.
- `cargo test -p camel-processor`, `cargo clippy -p camel-processor --all-targets
  -- -D warnings`, `cargo fmt --check --all` pass.

## Risk budget

Zero runtime risk: the diff is comments only. The only real risk is taxonomy
disagreement at the blessing gate — if the expert rejects (a), the fallback is the
"no category fits" branch (park an ADR-0012 amendment proposal), not a re-classification
loop.
