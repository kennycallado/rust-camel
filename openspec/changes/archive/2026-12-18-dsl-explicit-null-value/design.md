# Design: dsl-explicit-null-value

## Audit: value-source `value` fields and their lowering (deliverable 1)

`crates/camel-dsl/src/route_ast.rs` declares three value-source configs with
`value: Option<serde_json::Value>`; all of them lower through
`yaml.rs::parse_value_source` (`:2693-2743`), which counts a `Some` literal as
exactly one source (`:2707-2735`) and rejects `count != 1` with
`value_source_exactly_one_error` (`:2586-2590`):

| Config | field | lowering sites (yaml.rs) | authored verbs reached |
|---|---|---|---|
| `SetBodyConfig` | `:849` | `:1235` (set_body), `:1264` (transform) | `set_body`, `transform` |
| `SetHeaderData` | `:750` | `:1131` (set_header), `:2125` (internal) | `set_header`; internal-only below |
| `SetPropertyData` | `:775` | `:1204` | `set_property` |

Authored surface: exactly four verbs — `set_body`, `transform`, `set_header`,
`set_property`. The fifth lowering site, `set_header_if_absent`
(`yaml.rs:2125`), is NOT authored: `RouteDslStep`'s arm is
`#[serde(skip_deserializing)]` (`route_ast.rs:587-590`, also
`schemars(skip)`/`ts(skip)`), and the step is constructed only by REST
lowering (`rest.rs:611-622`) with a numeric `Some` value, bypassing serde
deserialization entirely. The attribute lands on its `SetHeaderData` but that
caller is unchanged by this fix; it is listed for audit completeness only.

Deserialization paths: `yaml.rs::parse_yaml_to_declarative` (actual parser:
`noyalib::compat::serde_yaml`, `yaml.rs:5` — the RUSTSEC-2025-0068 shim) and
`json.rs::parse_json_to_declarative` (serde_json) share one lowering path;
both map a `null` leaf to `serde_json::Value::Null`. The bug is identical on
both: explicit `null` collapses to `None`, `parse_value_source` counts 0
sources, and the route fails to load.

Adjacent `Option<serde_json::Value>` fields NOT touched (not value sources;
null-collapse is intended): `ThrowData.data` (`:708`, diagnostics object,
must be an object), `config`/`schema` payload fields (`:1355`, `:1369`,
`:1371`, `:1916`, `:1938`). `LogMessageExpr.value` (`:903`, `Option<String>`,
lowered at `:1108` via `expr.value.map(serde_json::Value::String)`) shares the
counting bug family, but its field type cannot take the same minimal
attribute (a null log message would need a marker enum, and a null literal
log message is semantically dubious) — recorded as a follow-up, out of scope.

Existing test coverage found: `tests/value_source_map_rejection_test.rs`
covers the bare-literal arm (`set_body: null` → `Literal(json!(null))`),
wrapped-object literals, and rejections; no test covers the WRAPPED
`value: null` form (the bug), `value`-null combined with a script selector,
or the sibling configs. CONTEXT.md (camel-dsl, `:94`) and the manual
`SetBodyData` JsonSchema impl (`route_ast.rs:839`, Literal branch type array
includes `null`) both treat null as a literal — doctrine the loader violates.

**Fix scope**: all three structs above — the same one-line serde attribute
fixes the four authored verbs soundly (`set_body`, `transform`, `set_header`,
`set_property`); the internal `set_header_if_absent` caller is unchanged (see
audit). `LogMessageExpr` is a follow-up.

## Approach

On each of the three `value` fields, replace
`#[serde(default)]` with
`#[serde(default, deserialize_with = "deserialize_present_value")]` and add
one helper in `route_ast.rs`:

```rust
/// Deserialize a value-source `value` field, preserving an explicit JSON
/// `null` as a provided literal distinct from an absent field (rc-4dh4c).
fn deserialize_present_value<'de, D>(deserializer: D) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer).map(Some)
}
```

Mechanism: with `deserialize_with`, serde invokes the helper only when the
key is present; an absent key takes `default` → `None`. Present `null` →
`Some(Value::Null)` → counts as one source → `bare_string_value_source`
returns `ValueSourceDef::Literal(Value::Null)` (null is not a `${` string, so
no template gate applies). The field type stays `Option<serde_json::Value>`,
so every construction site, lowering arm, and matcher is untouched.
Untagged `SetBodyData` selection is unchanged: `{value: null}` matched the
`Config` arm before the fix (with value `None`) and after (with
`Some(Null)`). Resulting behavior:

- `value: null` → 1 source → JSON-null literal body;
- `value` absent + `simple`/`source`/`source_file`/`language`/`rhai`/
  `jsonpath`/`xpath` → unchanged;
- `value: null` + any VALID script selector → 2 sources → existing
  exactly-one error. Error precedence is preserved and unchanged:
  `value: null` + an incomplete `language`/`source` pair fails with the
  pair's own error (checked before counting, `yaml.rs:2711-2718`);
  `value: null` + `source_file` resolves and reads the file FIRST
  (`yaml.rs:2698-2705`), so a missing file fails with the file error before
  the literal-conflict exactly-one error;
- no source → existing exactly-one error — for `set_body`/`transform`
  config (`{}`); `set_header`/`set_property` additionally require `key`/
  `name` to be present before counting is reached (serde enforces them as
  required fields), so their no-source error surfaces only with the key set.

An isolated probe (pinned dependencies, the actual AST definitions) already
confirmed the mechanism on both formats: wrapped null preserved, untagged
`SetBodyData` selection, JSON Schema, and TS declarations unchanged; the
field type stays `Option<serde_json::Value>`. Expected build artifact: three
additional nonfatal ts-rs "failed to parse serde attribute: deserialize_with"
warnings — the codebase already carries the same class for
`deserialize_cert_path`/`deserialize_key_path`/`deserialize_mcp_name`/etc.,
and `cargo xtask schema --check` remains the authoritative gate.

## Affected crates

- `camel-dsl`: `route_ast.rs` (three attributes + one helper), one new
  integration test file. No other crate; `camel-builder` is not touched.

## Architecture boundaries

DSL-authored surface only (`camel-dsl` route document parsing). The runtime,
components, languages, and services read `ValueSourceDef` and see only the
already-defined `Literal(Value::Null)` shape — the same shape a bare
`set_body: null` produces today. No cross-crate API change.

## Specs disposition (skip_specs)

Canon is NOT silent on value sources: `openspec/specs/language-value-boundary/spec.md`
carries `### Requirement: A value-source mapping is never a literal`
(`:1124-1132`) — wrapped `value: {...}` objects stay literal, bare null stays
literal, and "Existing exactly-one-source validation SHALL remain unchanged" —
with the scenario `Wrapped object and existing non-object literals remain
valid` (`:1170-1174`). This fix PRESERVES every one of those rules: the
exactly-one count still holds (explicit null counts as one source), bare null
is untouched, and no existing scenario contradicts wrapped null loading. The
case the canon does not specify is exactly the bug: the WRAPPED
`value: null` form. `CONTEXT.md:81-94` documents the wrapper gate (bare-map
rejection, object literals), not wrapped-null behavior.

Disposition per mission order: `skip_specs: true` in `.openspec.yaml`, with
this rationale — the change modifies no existing requirement or scenario
(ADD-only would restate behavior canon already implies through "exactly-one
validation remains unchanged" plus null-is-literal doctrine in
`route_ast.rs:839` and CONTEXT.md); it restores loader agreement with the
documented schema (`route-schema.json` accepts null for `value` — semantically
unchanged by this fix because schemars ignores `deserialize_with` and keeps
the field type). CONTEXT.md is not edited. No YAML reference doc claims null
is unset.

## Alternatives considered

- `Option<Option<Value>>` field type: forces every construction/lowering site
  and matcher to unwrap the inner option — larger diff, no benefit.
- Helper enum (`ValueOrAbsent`) with custom `Deserialize`: changes the public
  field type and the schema derive input; rejected for the same reason.
- Fixing at lowering time by re-inspecting raw YAML: impossible — lowering
  sees typed structs only; the information is already lost after
  deserialization.
- Fixing `LogMessageExpr.value` too: needs a different mechanism
  (`Option<String>`); not sound to squeeze into this change — follow-up.

Bd: rc-4dh4c
