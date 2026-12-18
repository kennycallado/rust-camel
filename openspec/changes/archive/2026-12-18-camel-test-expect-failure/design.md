# Design: camel-test-expect-failure

## Audit: how a route failure flows through `camel test` today

- **Route failure origin.** The declarative `fail` bean
  (`commands/test/beans.rs` `StubKind::Fail`) returns
  `CamelError::ProcessorError(message)` (message = configured `message`, or
  exactly `fail bean <name>`). The direct producer propagates the pipeline
  error verbatim (`camel-direct/src/lib.rs` dispatch arms return the
  pipeline's `CamelError`; Display renders `Processor error: <msg>`).
- **Runner surface.** `runner.rs` `deliver_input` maps a producer error to
  `Err("input to {to} failed: {e}")`; `run_phases` step (d) converts that
  into `TestDocResult { doc_error: Some(..), endpoint_results: [] }` and
  skips settle + evaluation. `TestDocResult.doc_error` is `Option<String>` —
  a rendered string, no typed error access.
- **Driver mapping** (`test.rs` `run_tests_full`). `doc_error: Some` ⇒
  stderr line, `parse_error_names.push`, JUnit `<error>` testcase, exit
  class 2 (misuse/parse/apparatus). Normal rows (`EndpointResult`) ⇒
  `PASS`/`FAIL` lines counted into passed/failed ⇒ exit 1 on any failure,
  0 otherwise; JUnit `<testcase>` per row.
- **Row conventions.** Sentinel rows already exist: `<settle>` (settle
  timeout, verdict class) and `<sequence>` (arrival order). `declared.rs`
  `declared_labels` lists declared case labels; `not_run_deficit` /
  `skipped_cases` reconcile declared vs produced rows (JUnit `skipped`).
- **Parse conventions** (`document.rs`). `deny_unknown_fields` +
  `camelCase`; strict validation in `parse_test_document` returning
  `TestDocError`; structured variants for per-field rules, stringly
  `Invalid*` variants (e.g. `InvalidBeans`) for block validation with
  verbatim messages; field-level deserializers communicate through
  sentinels (`MATCHER_SENTINEL` "invalid matcher: ") that
  `classify_yaml_error` reconstructs into `TestDocError::InvalidMatcher`.
- **Canon.** The document schema requirement is
  `openspec/specs/mock-testkit/spec.md` "Declarative test document parsing"
  (+ "Exit codes, reporting, and multi-document execution" and "JUnit XML
  report" for the exit/report contract). `openspec/specs/camel-cli-test-harness/`
  covers ArtifactScratch compile hygiene only — unrelated. Disposition:
  **ADDED** requirement "Failure expectation assertion" plus **MODIFIED**
  "Declarative test document parsing" (the mandatory-`expects` clause and
  its "empty expects rejected" scenario gain the `expectFailure` escape),
  **MODIFIED** "Exit codes, reporting, and multi-document execution" (the
  delivery-failure carve-out, the exit-2 class scoping, the parse-class
  enumeration, the declared-labels list gains `<failure>`, and the "input
  delivery failure exits 2" scenario scoped to documents without the key),
  and **MODIFIED** "JUnit XML report" (the label list gains `<failure>`;
  the `<error>` enumeration carves out eligible expected failures). Every
  existing scenario header is preserved verbatim; the typed-evaluation
  diagnostic visibility (language-value-boundary canon "camel test shows
  typed evaluation errors") is reconciled by carrying the rendered error
  text on the `PASS <failure>` line.

## Approach

**Schema.** Optional top-level key on the unit-tier `TestDocument`:

```yaml
expectFailure: {}                            # bare: any eligible route failure
expectFailure: {message: "boom"}             # bare string = equals
expectFailure: {message: {regex: "boom|kaputt"}}
```

`expectFailure` deserializes through a field-level deserializer into
`ExpectFailureDoc { message: Option<BodyMatcher> }`. The key MUST be a
mapping: `expectFailure: null` (explicit) and any non-mapping value are
document errors. Unknown keys inside the mapping are document errors
(`message` is the only field). `message` uses the **strict body-entry
grammar** (`parse_body_entry`, the `expects.bodies` grammar — NOT the
`expectReply.body` dual grammar): a bare string is exact `equals`; a mapping
with exactly one recognized body-matcher key is that matcher; zero, multiple,
or unknown keys, bare arrays/scalars, and explicit null are document errors
(field label `expectFailure.message`, so invalid regex and unknown keys
surface through the existing `MATCHER_SENTINEL` → `InvalidMatcher`
protocol). An empty mapping leaves `message` unset = match any eligible
failure.

**Interaction rules (parse-time, one choice, clear messages).**
`expectFailure` is a *replacement* for the positive expectations of a run,
not an addition: a failure-expecting document asserts exactly one thing.
Consequently `parse_test_document` rejects, with a new
`TestDocError::InvalidExpectFailure(String)` (InvalidBeans precedent):

1. `expectFailure` together with a non-empty `expects` map;
2. `expectFailure` together with `sequence`;
3. `expectFailure` together with any input-level `expectReply`;
4. `expectFailure` with zero inputs (no delivery ⇒ nothing can fail).

Check (b) (expects mandatory) gains one escape: an empty `expects` is
admitted when `expectFailure` is declared. `beans`, `repositories`,
`intercepts`, `env`, `settle`, and plain `inputs` remain allowed (they are
the mechanics that drive the route into failure). A scenario-tier document
declaring `expectFailure` is rejected by the scenario parser's
unknown-field rule (`doc-validation`, exit 2) — no new code, specified in
the delta.

**Eligibility: harness faults never pass the assertion.** `deliver_input`
surfaces three error origins: endpoint/producer creation failures, the
dispatch result, and the retry-path failure. The assertion target is only
*eligible route failures* — decided by error class, never by message
content. The predicate classifies `error.primary()` — per the
error-taxonomy canon, `primary()` skips every `WithCleanup` carry wrapper
and `classify()`/`variant_name()` delegate to it, so a harness fault
wrapped in a cleanup carry cannot be laundered into eligibility — against
a denylist of 8 harness/authoring classes: `EndpointCreationFailed` (covers
the producer-side "no consumer registered for direct:<name>"),
`EndpointCreationFailedWithSource`, `ComponentNotFound`, `InvalidUri`,
`Config`, `ConfigValidation` (the "config" classification pair),
`ConsumerStopping`, `ChannelClosed`. Every other primary class
(processor errors, route errors, typed evaluation failures, transport
failures) is an eligible route failure. An ineligible delivery error keeps
the document-error path (exit 2) even when the document declares
`expectFailure` — so `to: "direct:"` (empty name → `InvalidUri`) or an
unregistered target (`direct:missing` → `EndpointCreationFailed`) can
never turn into a PASS. Matching keeps applying to the full rendered
`Display` of the surfaced error. The predicate is a pure
`fn is_eligible_route_failure(&CamelError) -> bool` in `runner.rs`, with
unit tests per variant class including a `WithCleanup`-wrapped harness
fault.

**Runner semantics.** In `run_phases` step (d), when the document declares
`expectFailure`, a `deliver_input` error is the *assertion target*, not
automatically a document error. The assertion target text is the rendered
route-failure error — the `Display` of the surfaced `CamelError`, i.e.
exactly what today's stderr line carries after `input to <to> failed: `
(fail bean ⇒ `Processor error: <message>`; the default fail-bean message
renders `Processor error: fail bean <name>`). Matching wraps that text as
`Body::Text` and uses the shared mock matcher. Verdicts are decided **at
delivery time**; a document declaring `expectFailure` never enters the
settle phase, so no `<settle>` row can appear:

- delivery fails with an **eligible** error that matches ⇒ one `PASS` row
  labeled `<failure>` whose stdout line carries the actual rendered error
  (`PASS <doc>#<failure> — matched expected failure: <error>` — keeps the
  typed diagnostic visible, reconciling the language-value-boundary canon
  "camel test shows typed evaluation errors"); remaining inputs are not
  delivered; settle/evaluate skipped; `doc_error: None` (exit 0);
- delivery fails with an **eligible** error that does not match ⇒ one
  `FAIL` row `<failure>` naming the expected matcher and the actual error
  (exit 1);
- delivery fails with an **ineligible** (harness/authoring) error ⇒
  document error path, exit 2, no `<failure>` row;
- every input delivers cleanly ⇒ one `FAIL` row `<failure>` "expected the
  route to fail, but delivery succeeded", decided before settling (an
  ordinary settle timeout can never displace the promised `<failure>` row)
  (exit 1);
- the first eligible failure decides; earlier successful inputs are fine.

The `<failure>` row flows through the existing `EndpointResult` channel:
stdout `PASS`/`FAIL` lines, counts, and JUnit `<testcase>` need no new row
shape. The driver's PASS arm gains a detail suffix for the `<failure>`
sentinel row only (all other PASS rows print unchanged).
`declared_labels` appends `<failure>` when declared, so not-run /
skipped accounting stays honest on document errors. Boot and route-load
failures keep the document-error path (exit 2) — `expectFailure` observes
route failures surfaced through delivery only (documented scope).

**Documents without the key** take the untouched path byte-identically
(delivery failure ⇒ doc_error ⇒ exit 2).

## Affected crates

- `camel-cli` (`commands/test/`): `document.rs` (model + validation),
  `document_error.rs` (one variant), `runner.rs` (delivery branch +
  matcher evaluation), `declared.rs` (declared label), test modules;
  `docs/src/testing/camel-test.md`.

## Architecture boundaries

Single crate, CLI command layer. No engine, DSL, component, or API changes:
the runner consumes the existing `CamelError` render and the existing
`BodyMatcher` algebra from `camel-component-mock` (shared matcher algebra
per mock-testkit canon). Data/control plane untouched. ADR-0064 lean-tier
contract unchanged — the feature only reads a delivery error the lean tier
already produces.

## Alternatives considered

- **`expects` still checked under `expectFailure`** — rejected: after a
  mid-route failure the mock surface is partially driven, so count
  assertions would conflate "failed as expected" with unrelated verdicts;
  one document, one assertion keeps reports unambiguous.
- **Error-class enum expectation (`errorClass: ProcessorError`)** —
  rejected for now: requires exposing typed errors through
  `TestDocResult` (new runner API surface) and a class taxonomy; the
  rendered text with `contains`/`regex` covers the need. Eligibility uses
  a small harness-class denylist (8 `CamelError` variants —
  `EndpointCreationFailed`, `EndpointCreationFailedWithSource`,
  `ComponentNotFound`, `InvalidUri`, `Config`, `ConfigValidation`,
  `ConsumerStopping`, `ChannelClosed` — the `Config`/`ConfigValidation`
  pair classifies as "config" in the error taxonomy), not a
  matcher-facing classifier.
- **Matching the full stderr line incl. `input to <to> failed: `** —
  rejected: couples the assertion to the runner's phrasing; matching the
  surfaced error itself is stable and documented (`equals` targets the
  full `CamelError` render, e.g. `Processor error: boom`).
- **Async failure observation (settle-aware, timer routes)** — rejected:
  nondeterministic for self-firing routes; scope is delivery-surfaced
  failures, stated in docs and spec.
