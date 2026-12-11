# Design: to-template-guard

## Approach

One pure classifier function in `camel-dsl`, called from the route-document
load paths, plus docs. No runtime, endpoint, or lifecycle change.

**Classifier** (`crates/camel-dsl/src/destination_template.rs`, new module):
`pub(crate) fn runtime_template_token(uri: &str) -> Option<TemplateToken>` —
scans the URI text it is given (always the POST-interpolation text; see
Interactions) and returns the first offending token:

- **Location boundary (spec-bless round 1 fix).** Runtime `${…}` namespaces are
  classified on the **URI location only**: the text before the first `?` of the
  URI. Query-parameter values are NOT guarded — components own their
  per-exchange parameter evaluation, and a blessed existing surface depends on
  it: the mission-359 wave fixture
  (`camel-integration-test/tests/fixtures/logs/simple-template.routes.yaml`)
  uses `to: "file:${env:OUT_DIR}?fileName=${header.id}-01.txt"` where the file
  producer resolves `fileName` as Simple per exchange. A whole-URI `${` ban
  would break `simple_template_wave_test` and an intentional pattern.
  `{{…}}` mustache tokens are rejected anywhere in the URI (no component
  evaluates mustache; the route-template materializer substitutes before
  validate, see Interactions).
- **Runtime-rejected `${…}` classes** (slot content trimmed of surrounding
  whitespace — the simple dialect trims slot content): namespace = text before
  the first `.`/`:` (or the whole token for a bare name). Rejected: `header`,
  `body`, `exchangeProperty`, `property` (alias that resolves exchange
  properties — reported with the same class name `exchangeProperty`), and
  `exception` (with `exception.message`, `exception.kind`, `exception.code`,
  `exception.business_kind`, `exception.data.*`). This is exactly the
  `is_lookup_word` set of `camel-language-simple/src/parser.rs:1214-1223`.
  An unterminated `${namespace…` (no closing `}`) classifies the same way, to
  the end of the URI location. The location scan cuts at the FIRST `?`
  character without slot-awareness, so a slot whose own text contains a `?`
  (e.g. a ternary `…/${header.id == 'a' ? 'b' : 'c'}`) becomes an unterminated
  slot in the location and is classified by its namespace prefix — rejected.
- **Legal namespaces:** `env:…` and `arg:…` (load-time, resolved by
  `env_interpolation` before the guard; escaped literals `$${env:X}` /
  `$${arg:X}` also classify legal). Everything else — language delegates
  (`${jsonpath:$.a}`), unknown namespaces, a bare `$`, a single `{` — is left
  alone: the guard classifies namespaces, it is not a `${` substring ban.
  Known limitation (recorded, not fixed here): language delegates are also
  runtime namespaces; the mission's token-class list plus the dialect's
  lookup-word set are authoritative.
- **Namespace table implementation note:** a const table in the classifier
  with a SYNC comment citing `parser.rs` `is_lookup_word` (the
  `camel-lint::env_interpolation` SYNC precedent — the hexagonal-boundary
  convention keeps camel-dsl free of language-crate dependencies, and no new
  dependency is added; the table is unit-tested in camel-dsl). Language
  delegates stay legal by design; that legality is pinned at unit-test level
  only — the spec intentionally does not bless it as a scenario, so a future
  narrowing does not need a MODIFIED requirement.

**Call sites — accurate load map (spec-bless round 1 fix).** Three document
surfaces exist; two are guarded here, one is recorded as out of scope:

1. `validate_step` (`compile.rs:2639`): the declarative walk runs first in
   `compile_declarative_route_body` (`validate_route(&route)`), so every YAML /
   JSON / materialized-template document passes through it. Guard the four
   static-destination arms: `To`, `WireTap`, `Enrich`, `PollEnrich`. **Fix the
   two dead nested positions:** `cache` `on_miss` currently falls into the
   no-op arm (lowered at `compile.rs:1862`) and `circuit_breaker.fallback`
   steps are threshold-checked only (`validate_route`) — both now recurse into
   `validate_step`, so nested templated destinations are guarded too.
   (`error_handler.on_exceptions[].steps` stays untouched: its inline `to` is
   dropped by the lowering, so no destination URI surfaces from there.) The
   recursion also applies the sibling load-time validations (empty-URI checks)
   to the two nested positions — the canonical contract already validates
   fallback steps the same way; no in-tree document violates them (spec-bless
   round-2 record, N1).
2. `compile_canonical_step_at` (`compile.rs:585` walk): guards
   `parse_canonical_json` — the canonical route-document parser. Its complete
   destination set is `To` and `WireTap`.
3. **Out of scope, recorded:** the camel-core canonical lowering for
   `RegisterRoute` (`handle_register` → `canonical_step_to_builder_step_at`)
   has no route-document load step; a backstop there (or at the camel-api
   `validate_steps` choke point) would also reach `camel-builder`'s canonical
   build — outside the "route-document load" mission surface. Recorded as a bd
   follow-up, together with the builder/`to_layered` surface and the
   route-level error-handler destinations (`dead_letter_channel`,
   `handled_by`) — equally broken under templates, but distinct requirement
   surfaces beyond this mission's step list.

Error: `CamelError::Config` (matches the sibling `validate_step` rejections),
one line naming the step kind, the URI, the offending token, the token class,
both alternatives, and a per-step qualifier for the non-send steps
(`routing_slip` is not a semantic replacement for a side copy or a reply
merge), e.g.:

```
step 'to' URI 'http://pbx/x/${header.id}' contains runtime template token
'${header.id}' (namespace 'header'): static destination URIs are sent
literally; use routing_slip for a single computed destination or
recipient_list for fan-out
```

For `wire_tap`: `…a wire tap sends a copy to a static URI; use recipient_list
for computed side sends or routing_slip for a single computed destination`.
For `enrich`/`poll_enrich`: `…enrichment merges the reply; use routing_slip
for a single computed destination or recipient_list for fan-out`.

**Step-scope decision** (mission item 1): guard `to`, `wire_tap`, `enrich`,
`poll_enrich` (+ `cache.on_miss`, `circuit_breaker.fallback` nested steps) and
canonical `to`/`wire_tap`. `LayeredTo`/`to_layered` is builder-only — there is
no `to_layered` route-document verb, and the Rust builder is not a route
document; guarding it would require a camel-core compile-to-endpoint change,
which is outside the "route-document load" scope. `from:` is a source URI, not
a destination — out of scope (candidate follow-up). The declarative steps
share the footgun exactly (static URI resolved at start, template sent
literally) and adding them costs one call per arm — no creep.

**Fail-closed at load, not a camel-lint warning** (bd asked to decide): the URI
is sent literally to an external system — a wrong destination is a correctness
and data-exfiltration hazard, so a separate warning tool that `camel run`
never consults is the wrong severity. Load rejection also matches the sibling
load-time validations (`throw` blank code, protobuf config, non-printable) and
runs at the only point where the classification is sound (after env
interpolation; see Interactions).

**Docs**: `docs/src/yaml-dsl/step-verbs/basic.md` gets a "Dynamic destination"
subsection under `## to`: the footgun, the guard, its location boundary
(query-parameter values are the component's business), and the recipe

```yaml
- routing_slip:
    simple: "http://pbx/api/calls/${header.callId}"
```

with the caveats: the expression is evaluated **once per exchange**; the
default `uri_delimiter` is `,` so a comma inside the URI splits the slip — set
`uri_delimiter`; resolved endpoints are cached (`cache_size`, default 1000).
`docs/src/eip/routing-slip.md` gets the same recipe as a "dynamic destination"
subsection and links back to the `to` docs.

## Affected crates

- `camel-dsl`: classifier module + call-site integrations + nested-position
  recursion + tests.
- Docs only: `docs/src/yaml-dsl/step-verbs/basic.md`, `docs/src/eip/routing-slip.md`.

## Architecture boundaries

DSL layer only (load-time validation of route documents). No Runtime change
(`resolve_send`, endpoint cache, route lifecycle untouched), no Components, no
Languages (the classifier reads token text; it does not link
`camel-language-simple` — the namespace table carries a SYNC comment and is
unit-tested in camel-dsl).

## Interactions (verified in recon and spec-bless round 1)

- **env_interpolation runs before parse+validate** (`parse_routes_with_env`
  → interpolate → parse → `validate_route`), so the guard sees
  post-interpolation text: substituted `${env:}/${arg:}` are already gone;
  escaped `$${env:X}` literals classify legal; a literal `${header.x}`
  (escaped or not) classifies runtime and is rejected.
- **Route templates substitute `{{param}}` before validate**
  (`materialize_and_compile_*` → `parse_json_to_declarative_*` → compile), so a
  materialized `to: "kafka:{{topic}}"` reaches the guard as
  `to: "kafka:orders"` and passes. An unresolved `{{…}}` in a plain
  (non-template) document is rejected as a mustache token. Consequence: the
  `\{{` escape of the template system does not survive the guard in destination
  URIs — a literal `{{` in a destination URI is always rejected (documented in
  the docs section; use percent-encoding for a literal brace).
- **Query-parameter values are component territory** (spec-bless round 1): the
  mission-359 wave fixture sends `fileName=${header.id}` to the file component
  and it resolves per exchange. The guard's location boundary preserves it;
  the wave test runs in the gate sweep.
- **Placement** (mission item 4): `dsl/spec.md` has no generic
  route-document-load-validation requirement among its requirements, so the
  delta ADDs a standalone requirement there — the "ADD the rejection there"
  reading when no owner exists; no existing requirement or scenario is
  modified.

## Phases

Single-phase: the classifier, both call sites, tests, and docs form one
coherent slice (guard is meaningless without its tests; docs describe the
guarded behaviour).
