# Design: log-value-explicit-null

## Audit (deliverable 1)

### Deserialization surface

`crates/camel-dsl/src/route_ast.rs`:

- `LogBody` untagged (`:886-889`): `Message(String) | Config(LogConfig)`.
- `LogConfig` (`:894-899`, `deny_unknown_fields`): `message: LogMessageData`,
  `level: Option<String>`.
- `LogMessageData` untagged (`:907-910`): `Literal(String) | Expr(LogMessageExpr)`.
- `LogMessageExpr` (`:915-934`, `deny_unknown_fields`): `value: Option<String>`
  (serde default), plus `language`, `source`, `source_file`, `simple`, `rhai`,
  `jsonpath`, `xpath` — all `Option<String>`.

serde's default `Option<String>` maps a present JSON/YAML `null` to `None`,
byte-identical to an absent key. Both parse paths share the collapse:
`yaml.rs::parse_yaml_to_declarative` (noyalib compat serde_yaml shim,
RUSTSEC-2025-0068) and `json.rs::parse_json_to_declarative` (serde_json).
`LogMessageExpr` has exactly one consumer: the log lowering. No other crate,
test, or construction site touches the struct.

### Lowering

`crates/camel-dsl/src/yaml.rs:1077-1124`, `RouteDslStep::Log` arm:

- `LogBody::Message(s)` → `Literal(s)` + Info level (`:1079-1082`).
- `LogBody::Config` → level parsed from
  `trace|debug|info|warn|error` (else `unsupported log level` error,
  `:1084-1095`).
- `Literal(s)` → `ValueSourceDef::Expression(simple s)` (`:1102-1107`) —
  bare strings are always Simple, per `language-value-boundary`
  "Bare top-level string value sources interpolate consistently".
- `Expr(expr)` → `parse_value_source(expr.value.map(Value::String), args
  with context "log.message", script_ctx)` (`:1108-1121`).

`parse_value_source` (`yaml.rs:2693-2743`) counts the literal `Some` plus each
selector form; `count != 1` → `value_source_exactly_one_error`
(`:2586-2590`): `log.message must define exactly one value source: value,
language+source, source_file, simple, rhai, jsonpath, or xpath`. For
`{value: null}` the count is 0 → this generic error fires — the misleading
rejection. `{value: null, source_file: "x"}` is worse: `source_file` short-
circuits through `resolve_script_expression` and the null literal is silently
ignored (`:2699-2704`) — the route loads with the null swallowed.

### Runtime rendering

`crates/camel-dsl/src/model.rs:309` `LogStepDef { message: ValueSourceDef,
level }` → `crates/camel-dsl/src/compile.rs:1499-1521`: `Literal(v)` →
`camel_processor::LogProcessor` (programmatic construction, e.g.
`LogStepDef::info`; a non-string literal renders through `to_string()` —
`Value::Null` would render as the string `"null"`, see
`compile_log_message` at `:2353-2359`); `Expression(_)` →
`BuilderStep::DeclarativeLog`, the expression evaluates per-exchange. So a
null message COULD be mechanically threaded as a `Literal(Value::Null)` and
would deterministically render `"null"` — the rejection is an authoring-
contract decision, not a mechanism impossibility (see Decision).

### Existing tests

`crates/camel-dsl/tests/bare_string_interpolation.rs` covers
`{message: {value: "Got ${header.h}"}}` → Simple (`:96-98`) and
`{message: "plain"}` → Simple (`:203-205`). No test covers `value: null` for
`log.message` (mission 739's `tests/explicit_null_value_test.rs` covers the
four `Option<serde_json::Value>` verbs only).

### Schema

`schemas/dsl/route-schema.json`: `LogMessageExpr.value` is
`{"default": null, "type": ["string","null"]}`. `cargo xtask schema --check`
regenerates from the Rust types (schemars 1 + ts-rs 12) and diffs.

### Canon specs

The DSL canon DOES cover adjacent behavior — `openspec/specs/dsl/spec.md`
"Script file source on expression objects" (`:1065-1074`, scope includes
value-source expressions: exactly-one alternatives error when no source
form is set) and "Script file resolution and loading" (`:1134-1142`,
missing-file diagnostic) — but it specifies neither the wrapped log.message
object form's explicit null nor its precedence. The null-first rule creates
a narrow exception to both for the explicit-null case only.

→ ADD-only DSL delta (`specs/dsl/spec.md` in this change, "log.message
wrapped explicit null is rejected at load", 3 scenarios): records the
exception and its precedence over the exactly-one count and file
resolution, without changing any valid source-file behavior. Every existing
requirement and scenario header is untouched; the `:1423-1440`
language-value-boundary constraints on unchanged forms are preserved and
test-pinned. `language-value-boundary` "A value-source mapping is never a
literal" (`:1124`) names `set_body`/`transform` only and needs no delta.
`openspec/specs/observability/spec.md:340-341` is runtime log buffering,
not config deserialization.

### Docs

`docs/src/yaml-dsl/step-verbs/basic.md:73-80` documents the log message
forms and says the nested `message: { value: ... }` form "goes through the
same top-level gate as the other value sources" — no null claim, still true
after this change (null is rejected, by a more specific message).
`crates/camel-dsl/CONTEXT.md:94` null-as-literal is set_body doctrine.
No doc states or implies null behavior for `log.message` → no doc edit.

## Decision (deliverable 2)

**An explicit `null` log message is not meaningful** (the order's preferred
default). The `value` field's authoring contract is string-only, and the
rejection preserves that contract: admitting null would render an
accidental null as the string `"null"` (the existing non-string literal
rendering), indistinguishable from the intentional string `"null"`.
Rejected at load with a specific error; absent-`value` selector forms
unchanged.

**Rejected alternative — preserve null with a marker, corrected rationale.**
A marker is NOT technically required: `ValueSourceDef::Literal(Value::Null)`
already renders deterministically today — `compile.rs::compile_log_message`
(`:2353-2359`) maps a non-string literal through `to_string()`, producing the
string `"null"` at runtime, and canonical compilation does the same. The
alternative is rejected on authoring-contract grounds, not mechanism
grounds: (a) it would expand the string-only authoring contract of
`LogMessageExpr.value` (`Option<String>`) to admit a value no author can
mean for a text message; (b) an accidental `value: null` would become
indistinguishable in output from the intentional string `"null"` — the same
ambiguity the fix is removing.

**String-form distinction (unchanged).** Bare message strings
(`log: "..."`, `message: "plain"`) are always compiled as Simple
expressions (`yaml.rs:1102-1107`). Wrapped plain strings
(`{message: {value: "plain"}}`) stay literals through
`bare_string_value_source` (`yaml.rs:2484-2494`); only strings containing
`${` become Simple. `{value: "null"}` is a literal string, untouched by
this change.

## Compatibility break (disclosed)

`LogMessageExpr` is public (`route_ast.rs:915-917`, `pub mod route_ast` in
`lib.rs`) and re-imported by `yaml.rs`; `LogMessageExpr.value` is a public
Rust field. Changing its type to `Option<Option<String>>` is a
**source-breaking change**: any out-of-crate constructor must migrate
`Some(s)` → `Some(Some(s))`. In-crate: no construction sites exist outside
the serde derive (verified by grep — `LogMessageExpr` has exactly one
lowering consumer at `yaml.rs:1108`).

Behavior break, intentional, two distinct classes:

1. **Null with NO selector** (`{value: null}` alone): previously FAILED with
   the generic exactly-one alternatives error (`yaml.rs:2586-2590`, count 0)
   — same rejection outcome, now with the specific null error instead of the
   misleading diagnostic.
2. **Null with one valid selector** (`{value: null, simple: "..."}`,
   `{value: null, language}+{source}`, `{value: null, source_file: ...}`,
   `{value: null, rhai/jsonpath/xpath}`): previously **LOADED successfully**
   with the null silently ignored — `parse_value_source` counts only the
   selectors (`yaml.rs:2707-2742`), and the `source_file` branch short-
   circuits entirely (`:2699-2704`). Now rejected with the null error.
   This class is the real behavior change.

"Unchanged"
is limited to **valid non-null or omitted-value configurations and the
generated schemas**. Schema-only validation still admits `null`
(`type: ["string","null"]`); route loading owns the semantic rejection.

## Mechanism (probe-verified)

1. **`route_ast.rs`**: add
   `deserialize_present_string` — the `Option<String>` sibling of mission
   739's `deserialize_present_value`: serde calls the hook only when the key
   is present; absent stays `None`, present `null` yields `Some(None)`,
   present string yields `Some(Some(s))`. Field becomes
   `value: Option<Option<String>>` with
   `#[serde(default, deserialize_with = "deserialize_present_string")]` and
   `#[cfg_attr(feature = "schema", ts(type = "string | null"))]`.
2. **`yaml.rs:1108`**: in the `Expr` arm, before `parse_value_source`:
   `if let Some(None) = expr.value` → `CamelError::RouteError` naming
   `log.message` and stating `value: null` is not a valid log message value.
   Remaining lowering uses `expr.value.flatten().map(Value::String)`
   (`Some(Some(s))` → `Some(s)`, `None` → `None`) — all accepted forms
   behave exactly as before.

**Error precedence**: the null check runs BEFORE the exactly-one count, so
`{value: null, simple: "..."}` and `{value: null, source_file: ...}` report
the null problem (the order requires the specific rejection; the silent
`source_file` swallow is closed too). `{value: "x", simple: "y"}` still
gets the two-sources exactly-one error. Exact wording:

```
log.message: `value: null` is not a valid log message value; set `value` to a string or remove it
```

**Probe log** (run during this design, uncommitted, then reverted):
`Option<Option<String>>` + hook + ts override → `cargo xtask schema --check`
passes with zero drift. schemars 1 renders the nested Option byte-identically
(`type: ["string","null"]`, null deduped in the type array); ts-rs 12 without
the override renders `string | null | null`, which the `ts(type=...)`
override eliminates. Mechanism sound; schema stays untouched.

## Tests (deliverable 3)

New suite `crates/camel-dsl/tests/log_message_explicit_null_test.rs` using
both declarative parse entry points (YAML and JSON). Rejection assertions
match the `CamelError::RouteError` payload AFTER the `"{fmt} DSL error: "`
prefix added by `input_format.rs::annotate_format` (`:26-41`). Exact
payloads:

- Null error (proposed text, asserted exactly as the annotated suffix):
  `log.message: \`value: null\` is not a valid log message value; set \`value\` to a string or remove it`
- Existing exactly-one payload, pinned verbatim from `yaml.rs:2586-2590`:
  `log.message must define exactly one value source: \`value\`, \`language+source\`, \`source_file\`, \`simple\`, \`rhai\`, \`jsonpath\`, or \`xpath\``

Named tests:

1. **`log_explicit_null_rejected`** — YAML and JSON
   `log: {message: {value: null}}` (no selector) and
   `log: {message: {value: null, simple: "Got ${body}"}}`: each parse
   errors with the exact null-error payload above; each assertion also
   checks the message does NOT contain `exactly one value source` (the
   misleading generic diagnostic).
2. **`log_explicit_null_precedes_source_file_resolution`** — writes an
   absolute temporary `.rhai` fixture containing `1 + 1`, then:
   (a) `{message: {source_file: <abs>}}` alone parses to the exact Rhai
   expression `1 + 1` (file present); (b) `{message: {value: null,
   source_file: <abs>}}` parses to the exact null error — proving the
   former silent swallow is closed; (c) the same config after REMOVING the
   file still yields the exact null error — proving null precedence over
   file-IO errors (`yaml.rs:2623-2643`, `:2699-2704`).
3. **`log_non_null_forms_unchanged`** — exact-value assertions for every
   accepted form, in BOTH formats, with concrete inputs and lowered values:

   | input (`log: {message: ...}`) | lowered value |
   |---|---|
   | bare `log: "Got ${header.h}"` | `Expression { language: "simple", source: "Got ${header.h}" }` |
   | `{message: "plain"}` | `Expression { language: "simple", source: "plain" }` |
   | `{value: "plain"}` | `Literal(Value::String("plain"))` |
   | `{value: "null"}` | `Literal(Value::String("null"))` |
   | `{value: "Got ${header.h}"}` | `Expression { language: "simple", source: "Got ${header.h}" }` |
   | `{simple: "Got ${body}"}` | `Expression { language: "simple", source: "Got ${body}" }` |
   | `{language: "simple", source: "Got ${body}"}` | `Expression { language: "simple", source: "Got ${body}" }` |
   | `{rhai: "1 + 1"}` | `Expression { language: "rhai", source: "1 + 1" }` |
   | `{jsonpath: "$.a"}` | `Expression { language: "jsonpath", source: "$.a" }` |
   | `{xpath: "/a/b"}` | `Expression { language: "xpath", source: "/a/b" }` |
   | `{source_file: <abs .rhai fixture>}` | `Expression { language: "rhai", source: "1 + 1" }` (inferred from extension) |

   Plus the pre-existing exactly-one diagnostic pinned verbatim for the
   two-sources config `{value: "x", simple: "y"}` (non-null `value` +
   selector — unchanged generic message).

## Constraints honored

- No schema edit (probe-cleared zero drift), no doc edit, no CONTEXT.md edit.
- No new lint rule, no classifier machinery.
- Spec disposition: ADD-only DSL delta (`specs/dsl/spec.md`,
  "log.message wrapped explicit null is rejected at load") — no existing
  requirement or scenario modified; recorded in the audit (Canon specs).
