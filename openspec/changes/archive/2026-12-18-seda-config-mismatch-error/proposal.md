# Proposal: seda-config-mismatch-error

## Why

`camel-112`: a `seda:` producer/consumer pair whose URIs carry different
shared config (for example a route booting `from: seda:q?size=10` with
`to: seda:q?size=5`) fails boot with `endpoint 'q' already exists with
different config: size: 5 vs 10` — at static boot the route compiles its
`to:` endpoint before it creates the `from:` endpoint, so the producer's
`size=5` is the existing state and the consumer's `size=10` is the
requested config (send-time producer registration conflicts the other
way, `size: 10 vs 5` against the already-booted `from:`). The failure
class is correct (deterministic terminal boot failure), but the message
names only the queue name — the operator must mentally reconstruct which
two endpoint registrations collided. The error must name **both endpoint
URIs** and the **mismatching fields** so the fix is a one-look diff.

## What Changes

- `camel-component-seda`: the endpoint config-conflict rejection detail
  (`SedaConfig::is_compatible_with` → `endpoint_config_conflict_rejection`)
  is enriched to name both endpoint URIs (the already-registered endpoint's
  and the newly requested one) alongside the existing per-field diffs. Both
  URIs are rendered through a safe diagnostic filter (recognized seda
  parameter pairs only — unrecognized URI material is suppressed, never
  echoed into the error).
- `SedaEndpointState` records the safe rendering of the originating URI of
  the first registration (later compatible registrations do not replace it)
  so both URIs are available at the conflict site (the only new state; no
  new config options, no new error kinds — the existing
  `CamelError::EndpointCreationFailedWithSource` detail carries the fields).
- Update the two camel-cli tests that pin the old wording (substring
  assertions only — the typed terminal-config classification
  (`TerminalConfigError::EndpointConfigConflict`, rc-3px7o doctrine) is
  untouched, so detretry fast-fail behavior is unchanged).
- Delta spec MODIFIES the `typed SEDA terminal-config-error classification`
  requirement of `seda-component` (all existing scenario headers kept; the
  byte-identical pin moves to the new canonical wording) and adds scenarios
  for both-URIs-named and every-differing-field-named.

Explicitly excluded: any change to which fields are compared
(`size`, `multipleConsumers`, `exchangePattern`, `concurrentConsumers` —
producer-only options stay excluded by design), runtime behavior beyond the
error text, new error kinds, docs (no doc describes the mismatch error text
today), ADRs.

## Acceptance criteria

- A producer/consumer config mismatch fails boot with a detail naming both
  endpoint URIs and every differing field with values, proven by a static
  `from:`/`to:` route fixture (mismatching variant fails; the CLI one-shot
  job harness boots the route).
- A matching-config `from:`/`to:` pair boots and passes endpoint creation
  (no conflict; the remaining failure class, if any, is not the config
  conflict).
- Two differing fields in one pair are both named in the one detail
  (component-level fixture).
- Unrecognized URI material (for example a `password=<sentinel>` query
  pair, which seda accepts and ignores) never appears in the error detail.
  Ordinary URI rendering stays byte-identical (`seda:q?size=10` renders
  as itself); the full error detail is re-pinned to the new canonical
  conflict wording.
- Classification stays typed-provenance only: the enriched carrier still
  classifies terminal (`is_seda_terminal_config_error` true,
  `is_direct_startup_race` false); a text-imitating plain variant still
  does not.
- `cargo test -p camel-component-seda` and the camel-cli startup-retry
  classification tests pass.

## Risk budget

Low. The only semantic surface is diagnostic text; classification is
marker-based and byte-identical wording is re-pinned (not dropped). Risk is
missing a text-pin site — mitigated by a repo-wide grep for the historical
fragment (two camel-cli test files, both updated in this change).

Affected crates: `camel-component-seda`, `camel-cli` (tests only).
bd: rc-o33za.
