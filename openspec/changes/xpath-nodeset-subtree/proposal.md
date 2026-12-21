# Proposal: xpath-nodeset-subtree

## Why

External report (camel-cache, bd rc-oz4f7): a declarative `split` with XPath
`//item` (element nodes) yields fragments containing XPath 1.0 §5.1
string-value — concatenated descendant text with no structure. That behavior is
spec-correct for the current default (sxd nodeset `string_value`,
`crates/languages/camel-language-xpath/src/lib.rs:221-233`), but element-node
matches lose the subtree shape callers want. The element-node case needs an
opt-in serialization mode; the legacy string-value mode stays the default and
the underneath implementation remains XPath 1.0 §5.1-correct.

## What Changes

- `XPathConfig` gains a `nodeset_serialization` field: enum
  `NodesetSerialization { StringValue (default), SubtreeXml }`. Default keeps
  every existing test and caller byte-identical.
- In `SubtreeXml` mode, a matched **element** node serializes its subtree to an
  XML string (hand-written serializer in a new `serialize.rs` submodule: correct
  escaping, deterministic DOM-order attributes — the sxd parser sorts
  attributes by name — children in document order, namespace declarations
  reconstructed at binding-change points). All non-element nodes (including
  `namespace::*` nodes) keep §5.1 string-value in both modes. Scalar
  (Boolean/Number/String) branches are untouched. Expressions only:
  predicates bypass the serializer, keeping their strict-`Bool`
  `TypeMismatch` diagnostics.
- Tests cover both modes: legacy pin, subtree single/multiple/mixed, escaping,
  namespaces (prefixed + default), zero nodes.
- `skip_specs: true` — canon (`openspec/specs/language-value-boundary/spec.md`,
  `eip-splitter/spec.md`) pins number projection, the regression kit, body-only
  evaluation, and *string*-nodeset split fragments, but no requirement pins the
  element-nodeset result mapping; reason recorded in `design.md`.

Excluded: any Camel.toml/DSL/config-file plumbing (knob reachable only via the
existing programmatic `XPathLanguage::with_config` seam; follow-up bd filed).
No new dependency. No change to other crates.

## Acceptance criteria

- Default mode behavior byte-identical to today (all existing tests green
  unchanged, minus mechanical `..Default::default()` at `XPathConfig` literals).
  Note: adding the public field is not Rust *source*-compatible for downstream
  exhaustive struct literals; no workspace crate outside the target crate
  constructs `XPathConfig` (verified), and the in-crate literals are migrated
  in this change.
- `SubtreeXml`: element matches return XML strings (escaped text, quoted
  attributes, DOM order, namespace declarations incl. `xmlns=""` resets);
  non-element matches keep string-value; 0 nodes → `Null`; cumulative output
  capped by `max_input_bytes` when set; invalid XML 1.0 characters refused
  payload-free.
- `cargo test -p camel-language-xpath`, clippy `-D warnings`, fmt, and
  `scripts/gates-local.sh` pass.

## Risk budget

Single leaf crate, additive config with a safe default. Risk is serializer
correctness (escaping/namespace edge cases); mitigated by pinning the exact
rules in `design.md` and executable tests per rule. sxd-xpath unmaintained
(XPH-002) posture unchanged.

Bd: rc-oz4f7
