# Proposal: docs-on-exception-mock-rows

## Why

Two p3 documentation gaps where the rendered book drifted from shipped code
(both discovered during earlier missions' reviews, both explicitly deferred):

- **rc-duu46** — `docs/src/yaml-dsl/route-level-config.md` "OnException clause"
  field table lists `kind`, `message_contains`, `status_range`, `retry`,
  `steps`, `handled`, `continued`, `handled_by` but omits the existing `code`
  field. The field is load-bearing: `crates/camel-dsl/src/route_ast.rs:415-439`
  declares `code: Option<String>` first on `RouteDslOnException` and the
  compile matcher (`crates/camel-dsl/src/compile.rs:1083`) restricts the
  clause to `CamelError::Business` errors whose `code` payload equals the
  value. A YAML author reading the table cannot discover the field.
- **rc-uqgz3** — `docs/src/testing/camel-test.md` references the `anyOrder`
  diagnostic path (line 155, from rc-90k8i) without ever introducing the
  `mock:name?anyOrder=true|false` URI parameter. The parameter is real
  (`crates/components/camel-mock/src/lib.rs:140,194,350`) and changes how
  `bodies` expectations match. Worse, `docs/src/components/mock.md:63` still
  claims "The Mock has no query parameters", which is now false and directly
  contradicts the parameter the test page must introduce.

Docs-only change: every sentence added is verified against cited code lines
(probe conclusions in `design.md`). No code, no canon spec, no ADRs.

## What Changes

- `route-level-config.md`: one `code` row inserted as the first row of the
  OnException clause table (struct field order), semantics matching the
  struct doc comment and the compile matcher. Nothing else on the page.
- `camel-test.md`: one paragraph in `## Endpoint expectations` (after the
  `sequence` block) introducing `anyOrder=true|false` — under it, each
  expectation consumes the first unmatched received body that satisfies it
  (declaration order of expectations matters), the equal-body-count
  invariant applies when body expectations are registered, the
  `BodyNotFound` diagnostic carries no `equals` variant-mismatch note, and
  the URI override takes effect at first creation of the endpoint only.
- `mock.md`: minimal correction of the `## URI` section — the stale
  `mock:<name>` format block gains the real query-parameter suffix, and
  both stale claims on line 63 ("The Mock has no query parameters.",
  "Every behavior is controlled through the Rust API") are replaced with
  the accurate parameter list — omitted `retain`/`copy`/`failFast`/
  `anyOrder` fall back to the component config, omitted `expectedCount`
  has no component fallback — plus a pointer to the test page. No new
  table.

Explicitly excluded: no source changes, no `business_kind` clause row
(`business_kind` is not an OnException field: `throw` carries `kind`, and
`business_kind` is a `doTry` catch matcher distinct from the `on_when`
step grammar — verified in `route_ast.rs:702-708,1040-1047`), no
restructuring of other sections,
no documentation of `retain`/`copy`/`failFast`/`expectedCount` semantics on
the component page (out of scope; the URI format line names them without
explaining them).

## Acceptance criteria

- The OnException clause table lists exactly the nine `RouteDslOnException`
  fields, no more and no fewer.
- The `code` row's description is consistent with
  `crates/camel-dsl/src/route_ast.rs:416-418` and `compile.rs:1083`.
- `camel-test.md` introduces `anyOrder` before line 155 references the
  "anyOrder diagnostic path"; the diagnostic text in the new paragraph
  matches `assert.rs:307-321` byte-for-byte in its fixed parts.
- `mock.md` no longer claims the Mock has no query parameters.
- `mdbook test`, `cargo xtask lint-doc-links`, and `openspec validate` pass.

## Risk budget

Zero runtime risk (no code paths touched). Acceptable risk: wording drift
mitigated by requiring every cited line to be re-read by the implementer.
Out of bounds: touching any file under `crates/**`, `openspec/specs/**`,
`.github/`, `flake.nix`, or `.opencode/`.

Bd: rc-duu46, rc-uqgz3.
