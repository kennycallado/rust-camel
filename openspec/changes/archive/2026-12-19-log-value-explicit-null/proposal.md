# Proposal: log-value-explicit-null

## Why

`log: {message: {value: null}}` fails to load with a misleading error. The
`LogMessageExpr.value` field is `Option<String>` (`crates/camel-dsl/src/route_ast.rs:917`),
so an explicit JSON/YAML `null` deserializes to `None` — byte-identical to an
absent field. The lowering at `crates/camel-dsl/src/yaml.rs:1108` then counts
zero value sources and raises the generic exactly-one rejection
(`log.message must define exactly one value source: value, language+source, ...`),
which tells the author nothing about the actual problem: they wrote `value: null`.

This is the same counting-bug family mission 739 (rc-4dh4c) fixed for
`set_body` / `transform` / `set_header` / `set_property`, which excluded
`LogMessageExpr.value` because a `String`-typed field cannot take the
`Option<serde_json::Value>` hook and because a null log message needed a
semantic decision first (bd rc-16tpl).

## What changes

An explicit `null` log message is **not meaningful** for the string-only
`value` authoring contract, and the rejection preserves that contract:
admitting null would render an accidental null as the string `"null"` (the
existing non-string literal rendering), indistinguishable from the
intentional string. The change:

1. Distinguishes absent `value` from present `value: null` at deserialization
   (`Option<Option<String>>` via a `deserialize_present_string` serde hook —
   the `String` sibling of mission 739's `deserialize_present_value`).
2. Rejects present `null` at load with a specific `CamelError::RouteError`
   naming `log.message` and stating that `null` is not a valid log message
   value — checked BEFORE the exactly-one count, so
   `{value: null, simple: "..."}` reports the null problem, not a
   two-sources problem.
3. Leaves every **valid non-null or omitted-value** configuration unchanged:
   absent `value` with `simple` / `language`+`source` / `source_file` /
   `rhai` / `jsonpath` / `xpath`, `value: "string"` (plain literal or
   `${...}` Simple), and the bare `log: "..."` string. Intentional break:
   configs that previously ignored a present null (`{value: null,
   source_file: ...}` silently loaded) now reject. The generated schema is
   unchanged (probe-verified: schemars 1 renders `Option<Option<String>>`
   byte-identically as `["string","null"]`; a `ts(type = "string | null")`
   override keeps the TS type identical too) — schema-only validation still
   admits null; route loading owns the rejection. `LogMessageExpr.value`
   is a public Rust field; the `Option<Option<String>>` change is a
   source-breaking constructor migration (`Some(s)` → `Some(Some(s))`;
   no out-of-crate construction sites exist in this repo).

4. Adds one ADD-only requirement to the `dsl` spec canon
   (`specs/dsl/spec.md` delta: "log.message wrapped explicit null is
   rejected at load"): records the null-first precedence over the
   exactly-one alternatives error and `source_file` resolution for the
   explicit-null case only, without changing any valid source-file
   behavior. No existing requirement or scenario header is modified.

## Acceptance criteria

- `log: {message: {value: null}}` (JSON and YAML, with and without a
  selector) fails to load with an error naming `log.message` and
  `null` — not the generic exactly-one text.
- `{message: {value: null, simple: "..."}}` is rejected with the same
  specific null error.
- Valid non-null or omitted-value configurations behave exactly as before
  (existing suites stay green); configs that previously ignored a present
  null (`{value: null, source_file: ...}`) intentionally now reject.
- `cargo xtask schema --check` passes with zero drift.
- No doc edit: no doc states or implies null behavior for `log.message`
  (`docs/src/yaml-dsl/step-verbs/basic.md:75-80` needs no change). No new
  lint rule, no classifier machinery, no schema edit.

## Risk budget

Low. One struct field type + one serde hook + one rejection branch at the
existing lowering site. Schema drift is the main mechanical risk and is
probe-cleared. Two disclosed breaks: a source-breaking public-field type
change (`LogMessageExpr.value`, constructor migration) and an intentional
load-time rejection of previously-ignored null configs. Spec: ADD-only dsl
delta recording the null-first exception; no existing requirement or
scenario modified (language-value-boundary :1423-1440 references shared
lowering for log value forms but specifies neither the wrapped null nor a
log exactly-one contract; its unchanged-form constraints are preserved and
test-pinned).
