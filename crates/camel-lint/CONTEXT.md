# Lint

Runtime-free route diagnostics engine. Parses a route source and runs six lint rules
against a `ComponentMetadataCatalog`. Produces a flat list of `Diagnostic` values.
Strictly outside the runtime and DSL — depends on `camel-api` (contract types + catalog
trait), never on `camel-core`, `camel-dsl`, or `camel-cli`.

Dependencies: `camel-api`, `noyalib`, `jsonschema`, `ariadne`, `serde`, `thiserror`, `regex`.

## Architecture

**LintEngine** is stateless — a `Vec<Box<dyn Rule>>` plus an `Arc<dyn ComponentMetadataCatalog>`.
`lint(source: &str) -> Vec<Diagnostic>` parses the source and runs every rule, concatenating each
rule's output in rule-list (registration) order — no span sort. `lint_with_path(source: &str,
path: Option<&Path>) -> Vec<Diagnostic>` is the path-aware entry point: a reserved-suffix path
(`*.test.yaml` / `*.job.yaml`, ADR-0062) yields a single R-RESERVED Info diagnostic and skips
every rule; plain `lint()` delegates with `None`, behavior unchanged. R-SCHEMA leaf order follows
jsonschema `iter_errors` traversal, deterministic per serde_json map configuration (dual-config
hazard documented in rschema.rs).

**Editor support**: the same engine powers `complete_at` / `hover_at` for camel-lsp and the
lint CLI. Completion covers scheme position, query-string option keys, and `parameters:`
entry keys (catalog options minus query-declared keys, because the DSL lowering rejects
the overlap) and values (enum variants, bool literals, or the default value). Hover
resolves an option key in either the query string or a `parameters:` entry to its catalog
metadata (description, deprecation, secret flag).

**Rules** implement the `Rule` trait: `analyze(doc: &Document, catalog: &dyn ComponentMetadataCatalog) -> Vec<Diagnostic>`.
The engine ships with 6 rules:

| Code | Rule | Severity | Description |
|------|------|----------|-------------|
| R-SYN | Syntax | Error | YAML/JSON parse failure; `RSynRule` reads the `parse_failure` field of `Document` (set by `Document::parse`) and emits one diagnostic |
| R-SCHEMA | JSON Schema | Error / Info | Validates the parsed document against the embedded route-schema.json, with per-keyword error anchoring |
| R-URI-known | URI known | Error / Info | Validates endpoint schemes and options against the catalog; unknown scheme → Info, unknown option / kind mismatch / missing required / duplicate key across query/parameters → Error |
| R-SECRET | Secret | Warning | Detects literal credentials (passwords, tokens, API keys) in route source |
| R-DEPRECATED | Deprecated | Warning | Flags deprecated component options |
| R-MOCK-IN-PRODUCTION | Mock in production | Warning | Flags an intercept-replaceable inline `mock:` send in a route file; origin scope `to`/`endpoints`; exempt under `tests/fixtures/` paths and `*.test.yaml`; escalates to Error per ADR-0064 §5 |

**R-SCHEMA interpolation (rc-93wct, rc-jq775)**: R-SCHEMA validates an interpolated
copy of the source, not the raw text — `${env:NAME:-default}` tokens resolve
to their default before schema validation (`$${env:...}`/`$$` escapes
apply), and the rule replicates the boot tree-walk TYPING: a value leaf
whose authored scalar is exactly one substituted `${env:X:-d}` token
(whole-scalar; quotes/whitespace trimmed) validates as the STRING `"d"`, and
the leaf is recorded as an integer/boolean carve-out candidate when `d` is
a clean integer or an exact-lowercase `true`/`false`. String-typed and
polymorphic positions validate cleanly and emit one Info note per
substituted default, span-anchored on the authored placeholder — but ONLY
when no Error-severity diagnostic's span covers the leaf: a covering Error
suppresses the note (it would contradict the Error), and an ancestor-anchored
anyOf Error also suppresses the notes of individually-valid sibling leaves
under the same branch node (collateral suppression is bounded to Info output;
Errors are never removed, downgraded, or relocated). Integer- and
number-typed positions take the integer carve-out: a default that passes
the clean-integer rule is ALSO validated as a NUMBER copy, and when the
STRING copy errors at the leaf's chain while the NUMBER copy is clean, the
NUMBER copy wins — no diagnostic and no Info note (boot parity: the
loader's typed probe coerces such a leaf, including the f64 parse of an
integer at a `number` position). Boolean-typed positions take the boolean
carve-out: a default that is exactly lowercase `true`/`false` is validated
as the BOOL copy under the same conditions. Accepted divergences
(opposite-direction, boot-fails-while-lint-silent): (a) lint applies the
carve-out to every candidate with no cap, while the boot probe stops at
eight candidates — a document with more than eight integer-position
placeholders fails to load (first-pass error) yet lints clean; (b) the
embedded schema does not enforce Rust integer bounds (jsonschema built
without the `format` feature; schemars emits `format: uint`, not
`maximum`), so an out-of-range default at a bounded field (e.g. u32
`failure_threshold: ${env:FT:-5000000000}`) carves clean in lint while
the boot typed parse rejects it (design-accepted). Any other outcome keeps the
STRING copy: float defaults (boot coerces only clean integers and
exact-lowercase booleans — a float default at any numeric position fails
at boot too), empty or otherwise non-clean defaults, and no-default
tokens stay schema type Errors whose span covers the authored placeholder
(anchored at the leaf, or collapsed at an enclosing anyOf node). Known
ceiling — structure-changing defaults: an unquoted flow-style default (for
example `:-[a,b]`) splices into a non-scalar node in the validation copy,
and a default containing `}` breaks the token match entirely; the typing
mirror restores boot string typing for the spliced node, so both shapes
stay silent (Info at most), never a false-positive type Error. A
whole-scalar no-default token (`${env:X}`) is an Error at
any value position — boot hard-fails on the unresolved variable, so lint
must not stay silent even where the literal placeholder is a valid string.
Comment tokens produce no diagnostics (comments have no value leaf in the
instance; tokens without a resolvable value-leaf span are skipped).

**R-SCHEMA permission value sources (rc-gddb2, rc-lkbqi)**: the schema
requires exactly one non-null `literal`/`header`/`property` source per
`security_policy.permission` `resource`/`action` value spec (explicit null
siblings count as absent, mirroring serde). Failures render as ONE
targeted Error per value spec — message matches the runtime error wording
(`yaml_source_to_value_source`) — via a recursive walk of collapsed
Option-wrapper `anyOf` error contexts (walker lives in
`rules/rschema/permission.rs`); non-permission oneOf failures keep
their generic collapsed diagnostics.

**R-SCHEMA pattern de-collapse (rc-n3t73)**: the MCP TLS `cert_path`/`key_path` fields carry a
`pattern \S` regex (blank and whitespace-only values are rejected at lint time, mirroring the
runtime trim-and-reject). A collapsed `anyOf` burying pattern violations de-collapses into one
diagnostic per strictly-deeper pattern leaf, replacing the collapsed diagnostic when a leaf
surfaces; duplicates dedup by `(path, pattern)`. A non-pattern defect co-located in the same failed
`anyOf` also surfaces as its own sibling leaf (the null-branch whole-node type mismatch is excluded
as branch noise); unit pin: `rschema_mcp_tls_blank_both_paths_two_leaves_rejected` (both TLS paths
blank -> two leaf errors).

Per-token semantics: a whole-document error fallback is forbidden. The
interpolator lives in `src/env_interpolation.rs` — a SYNC mirror of the
whole-text splice arm of `camel-dsl::env_interpolation`, because crate
purity forbids depending on camel-dsl; update both together (rc-ayke
CROSS-DEP). The integer carve-out's `fn clean_integer` (`rschema.rs`)
is the third SYNC copy of the clean-integer rule: it mirrors camel-dsl
`env_int_probe::clean_integer` (i64-or-u64 magnitude) and camel-config
`clean_i64` (i64-only); update all three together. The ambient-env
hermeticity witness lives in
`tests/env_hermeticity.rs` (poisoning the process environment requires
`std::env`, banned under `src/`).

**Document** wraps `noyalib` parse output with `parse_failure`, the route view (`LintRoute` /
`Endpoint` / `LintOption`), and an `apply_fix` hook.

**Endpoint options come from three sources** — query string, `parameters:` maps, and (for
object-form `enrich`/`poll_enrich`) the inner config map. Each captured option carries its
source origin (`Query` / `StepParameters` / `ConfigParameters` on `LintOption.origin`),
distinguishable by rules; every option is still attached to the same endpoint and validated
identically by the per-occurrence rules. `parameters:` entries are captured with byte-exact
key/value spans. Step-level `parameters:` inherit into object-form URI keys and are
CONCATENATED with the inner map (never either/or — dropping a side would hide entries from
rules and false-flag `MissingRequiredOption`). A same key declared in more than one source
(query string, step parameters, or config parameters) fails the DSL lowering
(fail-closed, `EndpointUriError::DuplicateKey`); R-URI-known flags it pre-lowering with
`R-URI-known:duplicate-key` on the redundant occurrence. Repeated keys within the raw
query string alone stay legal.

## Catalog injection

`LintEngine` takes `Arc<dyn ComponentMetadataCatalog>` at construction. The production catalog
is built by `register_builtin_components_for_lint` in the `camel lint` CLI subcommand
(camel-cli). This function creates a handle-free catalog: it registers component metadata
without starting any runtime, so the lint tool stays runtime-free.

## Zero-false-positives gate

A corpus integration test at `crates/camel-cli/tests/lint_corpus.rs` runs the engine over
a set of route fixtures and compares the output against a checked-in baseline in RON format.
The assertion is set-equality: every diagnostic in the baseline must be produced, and every
produced diagnostic must be in the baseline. One-to-one positional matching is too fragile
for diagnostics that may shift spans.

## Language

**LintEngine**:
Stateless engine that owns a rule list and a catalog reference. `lint(source)` returns
`Vec<Diagnostic>`. No mutable state, no caching.
_Avoid_: linter, analyser, checker

**Rule**:
Trait with one method: `analyze(doc, catalog) -> Vec<Diagnostic>`. Each rule is a struct
that implements this trait. Rules are composable and order-independent.
_Avoid_: lint rule, check, validator (use Rule for the trait)

**Document**:
Parsed route source with `parse_failure: Option<ParseError>`, route view, and `apply_fix`
hook. R-SYN failures produce a document with `parse_failure` set; other rules skip
documents that failed to parse (R-SYN owns the syntax error).
_Avoid_: source file, input

**Diagnostic**:
A single lint finding: `code` (the `DiagnosticCode`), `severity` (Error / Warning / Info),
`span` (source range), `message`, and an optional `fix`.
_Avoid_: issue, warning, finding

**DiagnosticCode**:
Enum of all possible lint codes: `RSyn`, `RSchema`, `RUriKnown(UriKnownSubCode)`, `RSecret`, `RDeprecated`, `RMock`. Each variant names the rule
that produced it. `R-URI-known:<sub>` stable strings: `unverified-scheme`, `unknown-option`,
`kind-mismatch`, `missing-required-option`, `duplicate-key`.
_Avoid_: error code, lint code (use DiagnosticCode for the enum)

**Severity**:
Error (R-SYN, R-SCHEMA, R-URI-known errors), Warning (R-SECRET, R-DEPRECATED, R-MOCK-IN-PRODUCTION),
Info (`UnverifiedScheme`, R-SCHEMA substituted-default notes).

**Fix**:
Optional suggested edit with a replacement string and the span to replace. `Document::apply_fix(&fix)`
applies a single `Fix`: it substitutes the replacement into the span, re-parses, and on a
syntax-breaking edit returns `Err(LintError::Internal(..))` and leaves the document unchanged.

**LintRoute / Endpoint / LintOption**:
The route view extracted from the parsed document. `LintRoute` holds endpoint URIs;
`Endpoint` holds a parsed URI + option list; `LintOption` holds a key-value pair with
source spans. Used by R-URI-known, R-SECRET, and R-DEPRECATED to walk route structure.
The walk is schema-context scoped (bd rc-ni8qu): each mapping key is interpreted
against the candidate subschemas describing its node. A declared key dispatches on
its own subschema. Free-form maps (REST `response.headers`, `security_policy.config`,
`parameters:` maps) are opaque leaves — their entries are user data, never endpoint
URIs. An undeclared key the schema permits is dispatched on the FIRST
container-typed `additionalProperties` schema among the candidates when one exists
(first-container-wins, pinned by `typed_ap_dispatch_first_container_wins`) and is
opaque otherwise; today every container-typed AP owner in `ROUTE_SCHEMA` is
free-form (`CounterSpec.labels`, `HistogramSpec.labels`), so the dispatch is a
guarded no-op — see `container_typed_ap_owners_are_free_form`. Only a key every candidate
rejects falls back to the legacy global-name interpretation (`URI_KEYS`/`CONTAINER_KEYS`).
_Avoid_: route AST, parsed route (use route_view or LintRoute for the struct)

**ComponentMetadataCatalog**:
Trait from `camel-api` that provides component metadata by scheme. The lint engine
queries it through `Arc<dyn ComponentMetadataCatalog>`. R-URI-known is the primary
consumer; R-DEPRECATED also checks it for deprecation notices.
_Avoid_: metadata store, registry (use ComponentMetadataCatalog for the trait)

**unverified-scheme**:
An informational `UnverifiedScheme` diagnostic emitted when a route uses a scheme not
registered in the catalog. Not an error: the file might be valid but the catalog
is incomplete. Does not suppress other diagnostics for the same endpoint.
_Avoid_: unknown scheme, missing component

**Zero-false-positives gate**:
The corpus integration test + RON baseline assertion. Every diagnostic the engine
produces must match the baseline, and the baseline must not contain diagnostics the
engine does not produce. Set-equality, not positional. The baseline is checked in;
any change to rule behaviour must update it.
_Avoid_: snapshot test, golden file (the baseline is RON, not a snapshot of raw output)

## `resolve_option` semantics (open namespace)

The shared helper `resolve_option` matches a URI query key against a scheme's
`UriOption` list in two phases:

1. **Phase 1 — exact-name or alias match.** Considers only options whose
   `pattern` field is `None`. The first option whose `name` equals the key, or
   whose `aliases` contains the key, wins. Pattern options do not participate.
2. **Phase 2 — pattern match.** Considers only options whose `pattern` field is
   `Some(_)`. Options are ordered by **descending separator length** (longest
   prefix wins). The first option whose `Prefix.separator` the key starts with,
   AND whose remaining suffix is non-empty, wins. A bare `param.` key does NOT
   match a `Prefix { separator: "param." }` option.

If neither phase produces a match, the key is an `UnknownOption` diagnostic.

This two-phase order ensures that a discrete option named `param.foo` wins over
a pattern option with separator `param.` for the key `param.foo` (exact-name
match at Phase 1 before pattern match at Phase 2). Among overlapping patterns,
the longest separator wins (e.g. `param.foo.bar` matches `param.foo.` over
`param.`).

## Example dialogue

> "Does camel-lint need a running CamelContext?"
> "No. The engine takes a catalog trait object but does not start any runtime.
> The production catalog is built handle-free by `register_builtin_components_for_lint`."

> "How does R-URI-known validate option values?"
> "Every validated `OptionKind` gets a runtime-parity check (rc-68q6): Bool
> mirrors `parse_bool_param` (true/false/1/0/yes/no, any case), Int/Float use the
> Rust FromStr grammars (the kind carries no signedness/width — i64 OR u64
> accepts), Duration uses the shared humantime grammar (bare integers are
> Int-kind values, not durations), Enum is case-insensitive membership in the
> declared allowed values, List validates each comma-separated element against
> the element kind (best-effort — no production component parses a List today).
> String and unknown `#[non_exhaustive]` kinds stay non-erroring. Values with an
> interpolation marker (`${...}`/`{{...}}`) skip kind validation — the resolved
> type is unknowable at lint time (same reference treatment as R-SECRET) — with
> one carve-out (rc-w4otz): a value that is exactly one whole-scalar
> `${env:VAR:-default}` token has its default (the concrete boot-time fallback)
> validated against the kind; no-default, escaped, and mid-string tokens stay
> exempt."

> "How do I add a new lint rule?"
> "Implement the `Rule` trait and register it in `LintEngine::with_rule`. Add the
> corresponding `DiagnosticCode` variant and sub-code enum. Update the corpus baseline."
