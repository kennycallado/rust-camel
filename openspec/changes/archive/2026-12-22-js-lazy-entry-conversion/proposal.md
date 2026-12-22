# Proposal: js-lazy-entry-conversion

## Why

Building the `js` engine's `camel.headers`/`camel.properties` views converts
every header and property value eagerly (`build_map_object`, one
`value_to_js` call per entry). A value the JS engine cannot represent exactly
— a JSON integer beyond the ±(2^53−1) safe range — makes that per-entry
conversion fail, and the `?` in the install loop fails the whole install.
Result (bd rc-97et2, Mission488 stage-4 finding b): a header-only mutating
step that never reads the offending entry is refused anyway. The refusal is
spec-consistent (native-or-refuse, owner decision 2026-10-02: no lossy float
conversion) but ergonomically wrong: an unrelated script cannot run because
of data it never touches.

The contract is narrowed per **e_opus ruling 808** (2026-12-22, which
adjudicated the prior all-lazy design's round-3 REJECT): only entries whose
conversion refuses become lazy. Everything else is today's code path.

## What Changes

- In `crates/languages/camel-language-js` only: the install loop keeps its
  eager `value_to_js` attempt for every entry. An entry that refuses with
  the conversion class installs as a **pending accessor** on the `__data`
  backing object instead of failing the install: its host getter always
  throws the identity-marked refusal (read-time native-or-refuse); its host
  setter redefines `__data[k]` as a plain data property, so facade `set`,
  the `set_header`/`set_property` aliases, and direct backing assignment
  all complete writes through one mechanism.
- `extract_maps_snapshot` stays and skips pending keys, recording raw JSON
  for them; representable keys keep the converted snapshot. Post-run
  extraction classifies pending keys against the live descriptor: still our
  accessor → raw passthrough (not written back); absent → removal; data
  property or script-authored accessor → the existing `js_to_value`
  extraction. Validate-before-commit and rollback are unchanged.
- The refusal marker classifies as `TypeConversion` (operand-free public
  message, `conversion` class) wherever it escapes — evaluation or
  extraction.
- Explicitly excluded (unchanged): representable-entry install and
  write-back, error classes, read-surface signatures, the facade/`__data`
  shape, the body path, read-only mode mechanics. Laziness is per top-level
  entry only; representable entries stay eager (no performance laziness);
  whole-map value enumeration refuses when any entry is pending. Full
  per-entry laziness and a round-trip-faithful baseline are out of scope
  (bd rc-cyoda).

## Acceptance criteria

- A mutating step with an untouched beyond-safe-integer header or property
  succeeds and keeps that entry bit-identical (the rc-97et2 headline); same
  for read-only evaluation.
- Reading a pending entry refuses with class `Conversion`, operand-free
  message, uncaught failing the step and caught staying handled; the
  existing refusal test stays green.
- Writing a pending key without reading it (facade, alias, or direct
  backing assignment) commits the written value; removing a pending key
  commits the removal; remove-then-reinsert commits the new value.
- Staged writes before an uncaught refusal roll back fully (body included).
- Representable entries show no behavior change: untouched float `10.0`
  stays `10.0`, deep in-place mutation of a read entry still writes back,
  equivalent overwrites are skipped.
- Whole-map value enumeration (spread, `JSON.stringify` of the backing
  object) refuses when an entry is pending; presence and key reads never
  refuse.
- Probe facts P1–P6 (boa accessor semantics) pass before the gate opens.

## Risk budget

- The contract rests on six boa facts, pinned by an executable probe run
  in this mission before the gate opens.
- Pending accessors are observable via `Object.getOwnPropertyDescriptor` —
  documented limitation, advisory.
- Realm recycling is out of scope: pending state lives in the fresh
  per-eval `camel` bindings, which the js-engine-cache spec already
  guarantees are fresh per evaluation.

Bd: rc-97et2 (contract narrowed per e_opus ruling 808; follow-up rc-cyoda)
