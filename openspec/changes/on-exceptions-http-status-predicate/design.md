# Design: on-exceptions-http-status-predicate

## Audit (facts this design stands on)

1. **Clause AST** — `RouteDslOnException` (`crates/camel-dsl/src/route_ast.rs:415`): `code`, `kind`, `message_contains`, `retry`, `steps`, `handled`, `continued`, `handled_by`. `#[serde(deny_unknown_fields)]`; `schemars::JsonSchema` + `ts_rs::TS` derives under `feature = "schema"`.
2. **Model** — `DeclarativeOnException` (`crates/camel-dsl/src/model.rs:244`): same fields, plain struct.
3. **Conversion** — one site: `route_step_to_declarative_step` error-handler arm (`crates/camel-dsl/src/yaml.rs:544`); YAML and JSON both deserialize into the `RouteDsl` AST first.
4. **Lowering** — `compile_error_handler_with` (`crates/camel-dsl/src/compile.rs:1042-1150`): per-clause gate "must set `code`, `kind` or `message_contains`" (line 1044), `ensure_known_exception_kind` for `kind`, then one matcher closure over `e.primary()`: `code_ok && kind_ok && message_ok` (AND). `exception_kind_matches` (compile.rs:1377) already maps the `"HttpOperationFailed"` kind value to the variant.
5. **Runtime** — `crates/camel-processor/src/error_handler.rs:361`: first-match-wins over the ordered `policies`, each `ExceptionPolicy.matches` is the dsl-built closure (`Arc<dyn Fn(&CamelError) -> bool>`, `crates/camel-api/src/error_handler.rs:193`) called with `err.primary()`. The runtime adds no predicate logic: **camel-processor and camel-api need no change**.
6. **Error shape** — `CamelError::HttpOperationFailed { method: String, url: String, status_code: u16, status_text: String, response_body: Option<String> }` (`crates/camel-api/src/error.rs:343-352`), raised by the camel-http producer (crates/components/camel-http/src/lib.rs:3694) when the status is outside `okStatusCodeRange` (default 200-299). Exchange also carries `CamelHttpResponseCode`/`CamelHttpResponseText` headers; docs mandate reading the typed value, never the message.
7. **Canon** — `openspec/specs/error-handler/spec.md` holds the on_exceptions matcher requirements (`handled_by`, steps/handled_by conflict, `code` matching); `openspec/specs/dsl/spec.md` holds the wildcard/kind-vocabulary requirements. `docs/src/concepts/error-handling.md:283-310` is the classifier-route example to demote; `docs/src/yaml-dsl/route-level-config.md` "OnException clause" table lists the clause fields.
8. **Schema artifacts** — `schemas/dsl/route-schema.json` (`$defs.RouteDslOnException`), synced `crates/camel-lint/schema/route-schema.json`, `schemas/ts/RouteDslOnException.ts`; `cargo xtask schema` regenerates all, `--check` verifies.
9. **Test precedent** — `crates/camel-dsl/tests/on_exception_code_tests.rs`: YAML route → `parse_yaml` → `CamelContext` engine run with a failing `OpaqueProcessor` route; absorbed-vs-propagated assertions. compile.rs `#[cfg(test)]` drives `compile_error_handler` → `config.policies[i].matches(...)`.

Size check: camel-dsl only (dsl layer), no new runtime abstraction → one mission.

## Approach

Add `status_range: Option<String>` as one more conjunctive clause matcher, mirroring `code`/`message_contains` end to end:

- **Syntax**: `"LO-HI"` inclusive both ends (`"400-499"`, `"500-599"`) or single `"503"` (parsed as 503-503). Both bounds are ASCII decimal digits only (no sign), whitespace-trimmed per bound; each bound must be a valid HTTP status code, `100..=599`; `lo > hi` rejected.
- **Load rejection** (`RouteError`, message names `status_range` and shows the input): empty string, non-numeric or signed part, wrong arity (`"400-"`, `"400-499-500"`), reversed (`lo > hi`), out-of-bounds (< 100 or > 599). Parsed once in `compile_error_handler_with` before the closure is built — routes fail at load, never at match time; YAML and JSON share this lowering, so both formats reject the same invalid strings at load, each under its own DSL error format (field + rejected value reported).
- **Match semantics**: conjunct `status_ok` added to the closure: `status.as_ref().is_none_or(|(lo, hi)| matches!(primary, CamelError::HttpOperationFailed { status_code, .. } if lo <= *status_code && *status_code <= hi))`. The conjunct reads the primary only (`e.primary()`), so a cleanup-context carry is transparent exactly as for `code`/`kind`/`message_contains`; no other primary error kind satisfies it. ANDs with the existing conjuncts. The empty-clause gate extends to "`code`, `kind`, `message_contains` **or** `status_range`". Error identity and exchange headers untouched.
- **Precedence**: unchanged — first matching clause in declaration order wins; a `"*"`-catch-all after ranged clauses keeps working.

No runtime predicate abstraction: the closure-capture pattern used by `code`/`message_contains` carries the parsed `(u16, u16)` tuple.

## Affected crates

- **camel-dsl**: route_ast field, model field, yaml.rs conversion line, compile.rs parse + gate + conjunct, unit tests, new integration test file.
- **Schema/TS artifacts**: regenerated via `cargo xtask schema` (mechanical).
- **docs**: error-handling concept page + yaml-dsl route-level-config clause table.
- camel-api / camel-processor / camel-http: unchanged.

## Architecture boundaries

DSL-layer change only. The predicate is pure dsl-lowering code inspecting the error value; the runtime keeps calling the opaque closure. No port/adapter, no component behavior, no schema envelope change (`xtask schema` owns artifact sync).

## Phases

Single phase.
