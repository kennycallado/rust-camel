# Proposal: dsl-explicit-null-value

## Why

`set_body: { value: null }` fails to load. The DSL declares every value-source
`value` field as `Option<serde_json::Value>`, so an explicit JSON/YAML `null`
deserializes to `None` — indistinguishable from an absent field. Shared
lowering (`parse_value_source`) then counts 0 sources and raises the
"exactly one value source" error. `CONTEXT.md` (camel-dsl) treats `null` as a
literal, and the generated route JSON schema accepts `null` for `value`, so
the loader contradicts both the documented doctrine and the schema. (bd
rc-4dh4c, p2, user feedback item 8.)

## What Changes

- Preserve an explicit `value: null` as a provided literal value source in the
  three value-source configs that lower through `parse_value_source`:
  `SetBodyConfig` (serves `set_body` and `transform`), `SetHeaderData` (serves
  `set_header` and `set_header_if_absent`), and `SetPropertyData`.
- Absent `value` behavior is unchanged; exclusivity counting treats explicit
  null as one source, so `value: null` + any script selector still fails.
- No generated-schema change (`schemars` ignores `deserialize_with`), no new
  lint rule, no classifier machinery.
- Excluded: `LogMessageExpr.value` (`Option<String>` — same counting bug
  family, different mechanism; recorded as a follow-up), payload fields
  (`throw.data`, `config`, `schema`) where null-collapse is intended.

## Acceptance criteria

- `set_body: { value: null }` loads in JSON and YAML and lowers to
  `ValueSourceDef::Literal(Value::Null)`.
- `value` absent + a script selector works unchanged; `value: null` + a script
  selector fails with the existing exactly-one error; `{}` still fails.
- Siblings fixed in the same change: `set_header`, `set_property`,
  `transform` (the four authored verbs reached by the touched configs).
  `set_header_if_absent` shares `SetHeaderData` but is never deserialized
  (REST constructs it directly) — unchanged, listed for audit completeness.
- `cargo xtask schema --check` passes with the schema semantically unchanged.

## Risk budget

Minimal: one serde attribute plus a small helper on three fields; no
lowering-code changes (`parse_value_source` already counts `Some(_)` as one
source). Untagged `SetBodyData` branch selection is unchanged (`{value: null}`
matched the `Config` arm before and after).

## Affected crates

- `camel-dsl`: `route_ast.rs` (three field attributes + helper), tests.

Bd: rc-4dh4c
