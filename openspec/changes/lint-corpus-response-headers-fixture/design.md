# Design: lint-corpus-response-headers-fixture

## Approach

Test/fixture-only follow-up (rc-sy2zg) to the landed rc-ni8qu opacity fix
(2f5addfd). Three deliverables: (1) a corpus fixture exercising REST
`response.headers` opacity through the production-catalog corpus gate;
(2) two explicit lock tests in `lint_corpus.rs` mirroring the ws-plain-uri
precedent; (3) for the unreachable typed-AP container dispatch: a
strengthened branch comment plus two pinning tests (the note + test option —
see Decision below).

## Audit / probe findings (design-time, this worktree)

### 1. Corpus gate mechanics (`crates/camel-cli/tests/lint_corpus.rs`)

- Discovery globs `examples/**/*.{yaml,yml,json}` and
  `crates/**/tests/fixtures/**/*.{yaml,yml,json}`; a new file under
  `crates/camel-cli/tests/fixtures/lint-corpus/` is discovered automatically
  (same directory + extension as the ws fixture whose membership the existing
  `ws_plain_uri_fixture_is_discovered` test proves). No test-code change is
  needed for discovery — but an explicit membership test is added anyway so
  the new fixture's witness cannot be silently lost (rc-32bti precedent).
- Set-equality: emitted \ baseline = FALSE-POSITIVE; baseline \ emitted =
  MISSING-REGRESSION. A zero-diagnostic fixture needs no baseline entry.
- Flavor pin: the probe ran under the default feature set (`flavor-regular`).

### 2. The opacity class and its regression shape (rc-ni8qu, 2f5addfd)

`RouteDslRestResponse.headers` is `{"type": "object",
"additionalProperties": true}` — a FREE-FORM map (`is_free_form`,
`schema_context.rs:348`). The walk's free-form arm (`document.rs:377-382`)
treats it as an opaque leaf. Pre-rc-ni8qu, header entries named `uri`/`to`/
`endpoints` were walked: `uri: timer:...?frequency=1s` was misread as a timer
endpoint (`R-URI-known:unknown-option` on `frequency`),
plain `direct:`/`log:` values tripped `unverified-scheme` under an incomplete
catalog (evidence: `ruriknown_tests.rs:1543-1620`, `document.rs:1522-1547`).
Coverage split (exact, demonstrated): the EXISTING camel-lint unit pins
already detect endpoint LEAKAGE at the walker level —
`document.rs:1522-1539` asserts the FLATTENED ENDPOINT LIST, so a walk that
re-enters `response.headers` and emits a header value as an endpoint fails
it today; the RULE-level pin (`ruriknown_tests.rs:1574-1649`) asserts
diagnostics and SPANS, not endpoints, covering the diagnostic-producing
leak with byte-exact anchors. The corpus fixture + gate add the independent
fleet-level class "leaked endpoint that also produces a
diagnostic": R-URI-known validates every emitted endpoint, so a leaked
`timer:...?frequency=1s` emits `unknown-option` on `frequency` and trips
set-equality (`FALSE-POSITIVE: .../rest-response-headers.yaml emits ... not
in baseline`) plus the new lock test. Silent re-entry (walk enters the map
but emits nothing) produces no diagnostic and is witnessed by neither layer —
a harmless state (no emission ⇒ no misvalidation), recorded here as the
accepted residual.

### 3. Behavioral probe — PASSED

With the fixture present and no baseline change:
`cargo test -p camel-cli --test lint_corpus corpus_zero_false_positives`
passes (5m42s build, test 0.06s). The fixture contributes ZERO emitted
diagnostics through the production catalog — it is a proven zero-false-
positives witness requiring no baseline entry. Sibling-path membership is
guaranteed by the glob argument above and pinned by the new membership test.
Act B control verified: the SAME header URI `timer:foo?frequency=1s` placed
at the operation-level `to:` produces `R-URI-known:unknown-option` on
`frequency` — the production timer catalog knows only `period`, `delay`,
`repeatCount`, `fixedRate`, `includeMetadata`
(`crates/components/camel-timer/src/lib.rs:48-74`), so the lock test can
use the same URI for its non-vacuity control, proving the walk sees real
endpoints while Act A's zero is meaningful.

### 4. typed-AP container dispatch is dead — by free-form shadowing (finding 2)

Full-JSON audit of `ROUTE_SCHEMA` ($ref-resolved), corrected: exactly 11
object-valued `additionalProperties` nodes exist — NINE scalar (`parameters`
maps `{"type":"string"}`, `security_policy.config`, `HttpErrorMappingTable`
codes/kinds) and TWO container-typed: `CounterSpec.labels` and
`HistogramSpec.labels`, whose AP is `{"$ref": "LabelExpr"}` — `LabelExpr` is
an anyOf containing the OBJECT variant `ProjectedLabel`, so
`is_container(LabelExpr, SCHEMA)` is TRUE (composition branch leading to an
object, `schema_context.rs:143-149`). The dispatch at `document.rs:398` is
still unreachable, but by SHADOWING, not nonexistence: the container-typed
APs sit on the declared `labels` properties, and each owner is FREE-FORM
(`{type: object, additionalProperties: $ref}` — no `properties`), so the
walk's free-form arm classifies `labels` as an opaque leaf and NEVER
descends; the AP schema therefore never enters any walk context
(`typed_ap_schemas(ctx)` only sees ctx candidates). Additionally the
`CounterSpec`/`HistogramSpec` nodes themselves carry node-level
`additionalProperties: false`, so undeclared keys there take the legacy
fallback, not the permitted-dispatch arm. No fixture can reach the branch:
a fixture only exercises shapes the schema already allows, and every path to
the AP is cut by the free-form classification of its owner.

### Decision (finding 2): note + test — the fixture option is impossible

- Strengthen the `document.rs:386-411` comment: state the shadowing invariant
  (the two container-typed APs live on free-form `labels` owners the walk
  never enters; all other typed APs are scalar) and keep the
  first-container-wins policy statement, now referencing its pinning test.
- Pin the POLICY through the actual walker — `document.rs` tests (module has
  `use super::*`, so private `walk`/`cst`/`Value` are callable):
  `typed_ap_dispatch_first_container_wins` — parse a small document, call
  `walk` directly on a mapping whose single UNDECLARED key holds a child
  mapping carrying BOTH `to: direct:winner` and `uri: direct:second`, with a
  synthetic ctx of TWO distinguishable mapping-capable candidates: the FIRST
  candidate's AP declares `to` (URI key), the SECOND's declares `uri`. Each
  AP emits a DISTINCT endpoint when selected alone: dispatch-via-first walks
  the child under the first AP's schema and emits `direct:winner` only
  (`uri` is undeclared there, permitted, opaque); dispatch-via-second emits
  `direct:second` only; a dispatch-ALL mutation emits both. Assert the
  endpoint list equals EXACTLY `["direct:winner"]` — this fails
  second-only selection, dispatch-all, and no-dispatch mutations alike.
- Pin the REACHABILITY guard in `schema_context.rs` tests:
  `container_typed_ap_owners_are_free_form` — recursive scan over the real
  `SCHEMA`; every node carrying a container-typed object-valued
  `additionalProperties` must be FREE-FORM (else the declared-property
  dispatch path becomes live and the first-container-wins policy + its
  walker test must be re-checked deliberately — the schema-sync hook).
  The scan pins the EXACT known owner paths (`/$defs/CounterSpec/
  properties/labels`, `/$defs/HistogramSpec/properties/labels`) so a moved,
  renamed, or new owner — including an `items`-position owner, which enters
  walk contexts through `items_ctx` — trips the assertion. This is a
  CURRENT-SCHEMA GUARD for the declared-property dispatch path, NOT a
  general reachability proof. NOT a blanket "no container-typed AP"
  invariant — that would fail on today's schema.

## Affected crates

- camel-cli: new corpus fixture + two tests in `tests/lint_corpus.rs` (no src).
- camel-lint: comment in `src/document.rs`, two unit tests + CONTEXT.md
  sentence in `src/schema_context.rs`/`CONTEXT.md` (no behaviour change).

## Architecture boundaries

None crossed. The lint engine stays runtime-free and span-exact; no
camel-core/DSL surface is touched. The change only adds witnesses for an
already-landed agreement (route-lint canon unchanged — skip_specs).

## Alternatives considered

- **Finding 2 via fixture**: rejected — impossible by construction (audit §4):
  the walk never descends into a free-form owner, so no YAML shape can put
  the container-typed AP into a dispatch context; reaching the arm needs a
  `ROUTE_SCHEMA` edit, which is a behaviour change out of scope.
- **Deleting the dead dispatch arm**: rejected — it is the documented safety
  net for a future container-typed AP on a non-free-form (walk-reachable)
  node (duplicate-endpoint prevention); removing it converts a guarded no-op
  into a future false-positive class.
- **Baseline entry for the fixture**: rejected — the probe proves zero
  diagnostics; a baseline tuple would mask regressions, not catch them.
- **"No container-typed AP anywhere" invariant test**: rejected — false on
  today's schema (`CounterSpec.labels`/`HistogramSpec.labels`); the correct
  invariant guards walk-reachability (owner free-form), not existence.

## Spec impact

`skip_specs: true` (`.openspec.yaml`): test/fixture/comment-only; no
requirement, scenario, or capability surface in `openspec/specs/` is created,
modified, or removed. The route-lint canon (schema-context walk, corpus gate
set-equality) already covers this behaviour; the change only adds corpus-level
coverage for the existing rc-ni8qu agreement. Docs: one sentence added to
`crates/camel-lint/CONTEXT.md` naming the typed-AP dispatch policy (the doc
already describes the schema-context walk).
