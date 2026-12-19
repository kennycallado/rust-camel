# Tasks: log-value-explicit-null

Single-phase change. Workers: execute the task block above the checkbox.
Expected strings provenance (binding): the NEW null-rejection text comes from
the blessed `design.md` Decision (it does not exist in `yaml.rs` until Task 1
writes it); the EXISTING exactly-one payload MUST be copied LITERALLY from
`crates/camel-dsl/src/yaml.rs:2586-2590` (`value_source_exactly_one_error`),
never from any prose file.

String convention (binding): `\`` inside artifact prose is MARKDOWN ESCAPING
for a literal backtick. The Rust string literal written in Step 3 and the
emitted error payload contain PLAIN backticks and ZERO backslash characters —
match `yaml.rs:2588`'s convention (it contains no backslashes; verified with
`cat -A`, e_opus ruling 745 "byte for byte, ignoring markdown backtick
escaping").

## Task 1: mechanism, lowering, and executable log-null suite

Files:
- `crates/camel-dsl/src/route_ast.rs` (modified)
- `crates/camel-dsl/src/yaml.rs` (modified)
- `crates/camel-dsl/tests/log_message_explicit_null_test.rs` (new)

Steps:
1. In `crates/camel-dsl/src/route_ast.rs`, immediately after
   `deserialize_present_value` (~line 756), add:
   ```rust
   /// Deserialize an `Option<String>` value-source field, preserving an
   /// explicit JSON/YAML `null` as `Some(None)`, distinct from an absent
   /// field (`None`) (rc-16tpl).
   ///
   /// serde calls this hook only when the key is present; an absent key
   /// takes `#[serde(default)]` and stays `None`.
   fn deserialize_present_string<'de, D>(
       deserializer: D,
   ) -> Result<Option<Option<String>>, D::Error>
   where
       D: serde::Deserializer<'de>,
   {
       Option::<String>::deserialize(deserializer).map(Some)
   }
   ```
2. Change `LogMessageExpr.value` (`route_ast.rs:915-917`) from
   `Option<String>` to `Option<Option<String>>` with exactly these field
   attributes:
   - `#[serde(default, deserialize_with = "deserialize_present_string", skip_serializing_if = "Option::is_none")]`
     (`default` is REQUIRED: without it an absent key fails deserialization;
     `skip_serializing_if` makes a deserialized `None` serialize as omitted
     while `Some(None)` serializes as `"value": null`);
   - `#[cfg_attr(feature = "schema", schemars(with = "Option<String>", !skip_serializing_if))]`
     (pins the generated schema to the `Option<String>` shape,
     `type: ["string","null"]` INCLUDING `"default": null` — the bare
     `with` alone drops the default; the `!skip_serializing_if` negation
     restores it. Probe-verified against the locked schemars version);
   - `#[cfg_attr(feature = "schema", ts(type = "string | null", optional = false))]`
     (keeps the generated TS binding `value: string | null` — WITHOUT
     `optional = false` ts-rs emits `value?: string | null`. Probe-verified).
   Add `Serialize` to the struct's unconditional `#[derive(...)]` list as
   `serde::Serialize` (qualified — the file currently derives only
   `Deserialize, Debug, Clone`; write
   `#[derive(Deserialize, serde::Serialize, Debug, Clone)]`).
2b. In `crates/camel-dsl/src/yaml.rs:1108-1109`, apply the MECHANICAL
   lowering update NOW (before the schema checkpoint): change
   `expr.value.map(serde_json::Value::String)` to
   `expr.value.flatten().map(serde_json::Value::String)` — required for
   compilation, because `xtask` builds `camel-dsl` and the old `.map`
   fails with E0631 once the field type changes. (At this intermediate
   state the null still collapses to absent — the null guard lands in
   Step 3; behavior parity is restored there.)
   THEN run `cargo xtask schema --check` immediately and require ZERO diff
   (schemas and TS) before proceeding to Step 3. On any diff: STOP and
   report `schema-drift: <what>` — do NOT regenerate (ruling 745 §5).
3. In `crates/camel-dsl/src/yaml.rs`, two ordered changes:
   a. `LogBody::Config` arm (`:1083-1097`): the unsupported-level error
      (`yaml.rs:1084-1096`) currently returns BEFORE the message match and
      would mask the null diagnostic for `{value: null, level: "bogus"}`.
      DEFER it: evaluate the level into a
      `Result<LogLevelDef, CamelError>` (same message text
      `unsupported log level \`{other}\``, unchanged) and do NOT return
      early.
   b. `RouteDslStep::Log` arm, `Expr(expr)` match arm (`:1108`): BEFORE the
      `parse_value_source` call, insert
      ```rust
      if let Some(None) = expr.value {
          return Err(CamelError::RouteError(
              "log.message: `value: null` is not a valid log message value; set `value` to a string or remove it".into(),
          ));
      }
      let level = level_result?;
      ```
      (the string literal above is plain Rust — plain backticks, no
      backslash escapes), and change the literal argument to
      `expr.value.flatten().map(serde_json::Value::String)`. Propagate the
      deferred level error (`?`) AFTER the null guard but BEFORE source
      lowering — so `{message: {value: null}, level: "bogus"}` reports the
      null error, while non-null configs with a bogus level keep the level
      error, and every level error still precedes source lowering. The null
      check runs before `parse_value_source`, which places it before BOTH
      the exactly-one count (`yaml.rs:2733-2735`) AND the `source_file`
      short-circuit (`yaml.rs:2699-2704`).
   c. `LogMessageData::Literal` arm WITHIN `LogBody::Config` (`yaml.rs`
      lower arm for `Literal(s)`) must ALSO propagate the deferred level:
      `let level = level_result?;` before building the Simple expression —
      ONLY the bare `LogBody::Message(s)` arm hardcodes
      `Ok(LogLevelDef::Info)` (`yaml.rs:1077-1082`); a CONFIG with a
      literal `message: "plain"` and `level: "warn"` must keep `warn`, and
      with `level: "bogus"` must raise the level error.
4. Write `crates/camel-dsl/tests/log_message_explicit_null_test.rs` following
   the suite idiom of `tests/explicit_null_value_test.rs` (helpers
   `yaml_doc`/`json_doc`, entry points
   `parse_yaml_to_declarative`/`parse_json_to_declarative`, matching step
   extraction against `DeclarativeStep::Log`). Write a shared
   `route_err_payload` helper instead of copying that suite's
   `rendered_err`: match `CamelError::RouteError(payload)` (NEVER compare
   `.to_string()` — Display prepends `Route error: `), strip the
   `{fmt} DSL error: ` prefix, return the bare payload. Tests below.
5. Run `cargo test -p camel-dsl`, then the Task-1 acceptance commands.

Tests:
- name: `log_explicit_null_rejected`
  setup: none (inline route docs).
  action: for both `yaml_doc("      - log: {message: {value: null}}\n")` →
  `parse_yaml_to_declarative` and
  `json_doc(r#"{"log":{"message":{"value":null}}}"#)` →
  `parse_json_to_declarative`, expect `Err`; repeat the same two configs
  with `value: null` COMBINED with each selector form —
  `simple: "Got ${body}"`, `language: "rhai", source: "1 + 1"`,
  `source_file: "hello.rhai"`, `rhai: "1 + 1"`, `jsonpath: "$.a"`,
  `xpath: "/a/b"` (all 6 selector forms × 2 formats).
  assert: for every error, MATCH `CamelError::RouteError(payload)` (do NOT
  compare `Display` output — `.to_string()` prepends `Route error: `, see
  `camel-api/src/error.rs:331-332` and the `rendered_err` helper's
  `.to_string()` in the suite idiom), then strip the
  `{fmt} DSL error: ` format prefix (`YAML DSL error: ` /
  `JSON DSL error: ` per `input_format.rs::annotate_format :26-41`) and
  compare the remaining payload with EXACT EQUALITY (`assert_eq!`, full
  payload, not substring) against
  `log.message: \`value: null\` is not a valid log message value; set \`value\` to a string or remove it`
  (after Step 3 exists, copy this constant LITERALLY from the new yaml.rs
  string — plain backticks, zero backslashes); each assertion also checks
  the payload does NOT contain `exactly one value source`. Include two
  extra rows with `level` as a SIBLING of `message` inside the log config
  (NOT inside the message object — `LogMessageExpr` has
  `deny_unknown_fields`): `log: {message: {value: null}, level: "bogus"}`
  and the JSON equivalent (YAML and JSON) must ALSO yield the exact null
  error — the deferred level error must not mask it (Step 3a).
  command: `cargo test -p camel-dsl --test log_message_explicit_null_test log_explicit_null_rejected`
  expected: FAILS before Steps 2-3 (configs either fail to compile the suite
  or reject with the generic error), PASSES after.
- name: `log_explicit_null_precedes_source_file_resolution`
  setup: `tempfile::TempDir`; write absolute-path fixture `<dir>/hello.rhai`
  containing `1 + 1`.
  action: (a) parse
  `log: {message: {source_file: <abs>}}` (YAML and JSON) and extract
  `DeclarativeStep::Log`; (b) parse
  `log: {message: {value: null, source_file: <abs>}}` (both formats) with
  the file present; (c) `std::fs::remove_file(<abs>)`, then parse the same
  config again (both formats).
  assert: (a) lowers to
  `ValueSourceDef::Expression(LanguageExpressionDef { language: "rhai", source: "1 + 1" })`;
  (b) and (c) both yield, via the same RouteError-payload extraction as
  `log_explicit_null_rejected` (match `CamelError::RouteError`, strip the
  format prefix, `assert_eq!`), the exact null error from the provenance
  line above — (c) proves null precedence over missing-file IO, (b) proves
  the former silent swallow (`yaml.rs:2699-2704`) is closed.
  command: `cargo test -p camel-dsl --test log_message_explicit_null_test log_explicit_null_precedes_source_file_resolution`
  expected: FAILS before Step 3, PASSES after.
- name: `log_non_null_forms_unchanged`
  setup: `tempfile::TempDir` with the same `.rhai` fixture (for the
  `source_file` row).
  action: for BOTH formats, parse each config and assert the exact lowered
  value:
  - bare step `log: "Got ${header.h}"` →
    `ValueSourceDef::Expression(LanguageExpressionDef { language: "simple", source: "Got ${header.h}" })`
  - `{message: "plain"}` → Expression simple `"plain"`
  - `{message: {value: "plain"}}` → `ValueSourceDef::Literal(Value::String("plain"))`
  - `{message: {value: "null"}}` → Literal `"null"`
  - `{message: {value: "Got ${header.h}"}}` → Expression simple
    `"Got ${header.h}"`
  - `{message: {simple: "Got ${body}"}}` → Expression simple `"Got ${body}"`
  - `{message: {language: "simple", source: "Got ${body}"}}` → Expression
    simple `"Got ${body}"`
  - `{message: {rhai: "1 + 1"}}` → Expression rhai `"1 + 1"`
  - `{message: {jsonpath: "$.a"}}` → Expression jsonpath `"$.a"`
  - `{message: {xpath: "/a/b"}}` → Expression xpath `"/a/b"`
  - `{message: {source_file: <abs>}}` → Expression rhai `"1 + 1"`
  - `{message: "plain", level: "warn"}` → lowers with
    `LogLevelDef::Warn` preserved (message Expression simple `"plain"`)
    — proves the Config-literal arm keeps the configured level (Step 3c)
  then parse `{message: {value: "x", simple: "y"}}` (both formats) expecting
  `Err`; also parse `log: {message: "plain", level: "bogus"}` (both
  formats) expecting `Err` — the configured-literal arm still raises the
  level error.
  assert: the exactly-one rejection yields its payload via RouteError
  matching (NOT Display comparison — `.to_string()` prepends
  `Route error: `), then the `{fmt} DSL error: ` prefix
  stripped and the remaining payload compared with EXACT EQUALITY
  (`assert_eq!`) against the LITERAL copy from `yaml.rs:2588` (context
  `log.message`):
  `log.message must define exactly one value source: \`value\`, \`language+source\`, \`source_file\`, \`simple\`, \`rhai\`, \`jsonpath\`, or \`xpath\``
  (single backticked token `language+source` — copied from source, not
  prose); the level-error payload contains `unsupported log level \`bogus\``
  (verbatim text from `yaml.rs:1091-1092`).
  command: `cargo test -p camel-dsl --test log_message_explicit_null_test log_non_null_forms_unchanged`
  expected: PASSES before and after (regression guard; must stay green).
- name: `log_value_field_serialization_round_trip`
  setup: none; operate on `camel_dsl::route_ast::LogMessageExpr` directly
  (`pub mod route_ast`) with `serde_json`.
  action: for each of the three states — construct/parse
  `LogMessageExpr` with `value` absent (deserialize `{}`),
  `{"value":null}`, `{"value":"x"}` — then
  `serde_json::to_value(...)` and `serde_json::from_value::<LogMessageExpr>(...)`.
  assert: absent → `to_value` map has NO `value` key; null →
  `to_value` map has `value == null`; string → `value == "x"`; each
  `from_value` round-trip preserves the state exactly
  (`None` / `Some(None)` / `Some(Some("x".into()))`).
  command: `cargo test -p camel-dsl --test log_message_explicit_null_test log_value_field_serialization_round_trip`
  expected: FAILS before Steps 2-3 (type/derive missing), PASSES after.
  Implementation note: to distinguish a MISSING `value` key from a present
  JSON `null`, use `.get("value")` on the serialized object — absent →
  `None`, null → `Some(Value::Null)`; a plain map index cannot tell them
  apart.

Acceptance:
- `cargo test -p camel-dsl` exits 0 (all suites, incl.
  `bare_string_interpolation.rs` and `explicit_null_value_test.rs`).
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask schema --check` exits 0 with ZERO diff (schemas and TS). If a
  diff appears: STOP and report `schema-drift: <what>` — do NOT regenerate
  (ruling 745 §5: stop and disclose rather than regenerate quietly).
- `cargo xtask lint-unwrap` exits 0.
- No new `unwrap()`/`expect()` outside tests; error text matches the
  provenance strings byte-exactly.

- [x] 1

## Task 2: public-field break sweep, ruling lints, and integration lanes

Files: none planned. Fixups land only where Step 2 finds construction sites.

Steps:
1. Sweep all tracked Rust, including inferred users of the log structs:
   `git grep -n -w -e LogMessageExpr -e LogMessageData -e LogBody -- '*.rs'`
   (worktree). List every site that constructs
   `LogMessageExpr { value: ... }` or reads `.value` outside camel-dsl
   (expected: none — the field has exactly one lowering consumer at
   `yaml.rs:1108`; audit conclusion in `design.md`). Record the list in the
   task report.
2. Run `cargo check --workspace --all-targets` (catches every
   `LogMessageExpr { value: … }` construction site, including camel-lsp,
   camel-cli, benches, tests — ruling 745 §3). If any site fails with the
   `Option<Option<String>>` type, migrate it `Some(s)` → `Some(Some(s))`
   and note the file in the task report.
3. Run `cargo xtask lint-non-exhaustive`, `cargo xtask lint-unwrap`,
   `cargo xtask lint-no-deprecated`.
4. Run the declared integration lane (AGENTS.md `## COMPONENT LANES`) for
   EVERY crate actually changed by this change and by any Step-2 fixup —
   camel-dsl is certain (`cargo test -p camel-dsl`); conditionally
   `cargo test -p camel-api` / `cargo test -p camel-lsp` if those crates
   end up touched. State which lanes ran and why.
5. Changelog note for the merge commit (do not edit changelog files): the
   final squash-merge commit subject MUST carry the breaking marker `!`
   (e.g. `fix(dsl)!: ...`) because `LogMessageExpr.value` is a public Rust
   field with a constructor-migration break — ruling 745 §3. Record
   `BREAKING: LogMessageExpr.value Option<String> -> Option<Option<String>>`
   in the task report. PR BODY must also disclose (ruling 745 §5): the
   generated schema stays permissive (`LogMessageExpr.value` remains
   `type: ["string","null"]`); route loading owns the null rejection.

Acceptance:
- `cargo check --workspace --all-targets` exits 0.
- All three xtask lints exit 0.
- camel-dsl lane exits 0; conditional lanes (if run) exit 0.
- Task report lists: construction sites found (expected zero outside
  camel-dsl), lanes run, and the BREAKING line.

- [x] 2
