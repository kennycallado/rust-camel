# Design: docs-on-exception-mock-rows

## Approach

Two verified docs edits. All probe conclusions below were re-read from the
worktree at `d0e303158` before authoring; the implementer must re-read them.

### Deliverable 1 — `code` row (rc-duu46)

`docs/src/yaml-dsl/route-level-config.md`, "OnException clause" table
(lines 33-42). Insert one row as the FIRST row, matching struct field order
(`code` is declared first at `route_ast.rs:418`):

```
| `code` | string | no | Restricts the clause to a business error whose `code` equals this value |
```

Probe conclusions (all verified):

- Struct: `RouteDslOnException`, `crates/camel-dsl/src/route_ast.rs:415-439`,
  `#[serde(deny_unknown_fields)]`. Fields in order: `code`, `kind`,
  `message_contains`, `status_range`, `retry`, `steps`, `handled`,
  `continued`, `handled_by`. The docs table currently lists all of these
  except `code` (`status_range` is already documented at table line 37 —
  no other drift). Nine fields, one missing row.
- Semantics source: struct doc comment route_ast.rs:416 "Restricts the
  clause to a business error whose `code` equals this value"; compile
  matcher compile.rs:1083
  `matches!(primary, CamelError::Business { code, .. } if code == expected)`
  — exact equality, `Business` variant only, on the primary error. The row
  text reuses the struct doc phrasing verbatim; no additional caveats are
  documented at the code level, so the row adds none.
- `business_kind`: NOT a `RouteDslOnException` field — the docs say only
  that. `throw` carries `code` and `kind` (kind defaults `failed`,
  `ThrowData` route_ast.rs:702-708); `business_kind` is a `doTry` /
  `CatchClauseData` catch matcher ("Match a `CamelError::Business` by its
  `kind` payload", route_ast.rs:1040-1047), distinct from the `on_when`
  step grammar. Per mission order: add nothing for it.
- Table style: 4 columns `Field | Type | Required | Description`, no
  Default column on this table. Row follows that shape; `no` for Required.

### Deliverable 2 — `anyOrder` paragraph (rc-uqgz3)

`docs/src/testing/camel-test.md`, `## Endpoint expectations` (lines 59-91):
insert one paragraph after the `sequence` paragraph (after line 90, before
`## JSON Schema assertions` at line 92). Content (each claim verified):

- Parameter: `mock:<name>?anyOrder=true|false`
  (`crates/components/camel-mock/src/lib.rs:194` URI format; parsed at
  lib.rs:350-352 via `parse_bool_param`; declared `#[uri_param(name =
  "anyOrder")]` at lib.rs:140). Default `false`
  (`MockConfig::default`, lib.rs:151). The URI parameter overrides the
  component-level `any_order` config and takes effect at FIRST creation of
  the endpoint only — the registry returns an existing entry unchanged, so
  later `create_endpoint` calls with different params do not reconfigure
  it (lib.rs:198-200, 362-365). Fallback scoping: among the mock URI
  params, omitted `retain`/`copy`/`failFast`/`anyOrder` fall back to the
  component config (lib.rs:340-354); omitted `expectedCount` has NO
  component fallback — absent resolves to none (lib.rs:355-360,
  `MockConfig` has no expected-count field).
- Semantics (assert.rs:436-461, 463-465, 481-508): the registered count
  bound is checked first and short-circuits (assert.rs:436-461). Body
  checks run only when body expectations are registered
  (`!expected_bodies.is_empty()`, assert.rs:463-465); then the body count
  must equal the expectation count (`BodyCountMismatch`,
  assert.rs:481-486). Under `anyOrder` each expectation — exact body or
  matcher, in declaration order — consumes the FIRST unmatched received
  body that satisfies it (removal-list match, assert.rs:492-499). Matching
  is not positional, but arrival order can change the result when
  matchers overlap: expectations `[exists, equals("x")]` fail against
  arrivals `["x", "y"]` (the `exists` consumes `"x"` first) and pass
  against `["y", "x"]` (assert.rs:488-508).
- Diagnostic (assert.rs:307-321, production at 500-506): `BodyNotFound`
  renders `MockEndpoint '<endpoint>': expected body <expected> not found in
  received exchanges (anyOrder mode) (received <n> exchanges)` where
  `<expected>` comes from `expectation_display` (assert.rs:503). The path
  carries no `equals` variant-mismatch note — but it is not note-free in
  general: the optional suffix `(candidate: <diagnostic>)` appears when a
  `jsonSchema` matcher fails under `anyOrder` (`json_schema_diagnostic`,
  assert.rs:505), and that candidate can itself include `body is not JSON`
  shape notes. The docs paragraph must say "no `equals` variant-mismatch
  note", not "note-free". The `body is JSON, expected text` notes
  (camel-test.md:155) belong to the ordered `BodyMatcherFailed` error —
  the matcher's `verdict_note` is appended to the received rendering as a
  ` (<note>)` suffix (assert.rs:523-535; struct doc assert.rs:176-178) —
  and to `expectReply` rows. The ordered exact-body branch (`BodyMismatch`,
  assert.rs:513-521) does NOT generate that note: it renders only the
  `{:?}` forms of expected and actual. This is exactly why line 155 says
  "not on the `anyOrder` diagnostic path". The
  paragraph gives the rendered shape and names the mock component package
  `camel-component-mock` (source path `crates/components/camel-mock/`)
  per mission order.
- Wiring (why the paragraph goes in the test page): the `camel test` runner
  sets `expects.bodies` via `expect_body_matcher`
  (`crates/camel-cli/src/commands/test/runner.rs:623-626`) and evaluates
  through `try_assert_satisfied`, whose body-matching mode is the
  endpoint's own `any_order` flag — so a route URI carrying
  `anyOrder=true` makes that endpoint's `bodies` match unordered ONLY
  when that URI is the one that first creates the named endpoint
  (first-creation-wins: an existing entry is returned unchanged and
  `any_order` binds only on the vacant-create path, lib.rs:365-389);
  later URIs with different params do not reconfigure it.

### Deliverable 2b — mock.md consistency fix

`docs/src/components/mock.md` `## URI` (lines 53-63) carries TWO stale
claims on line 63 — "The Mock has no query parameters." and "Every
behavior is controlled through the Rust API on `MockComponent` and
`MockEndpointInner`." — both false since the params exist and control
behavior (lib.rs:194, 350-389). The order's "check the mock component
docs page and cross-link if useful" surfaces this; leaving it would make
the two pages contradict each other (the holistic review checklist
explicitly covers docs alignment). Minimal fix, two edits:

- Update the URI format block from `mock:<name>` to
  `mock:<name>[?retain=N&copy=true|false&failFast=true|false&expectedCount=N&anyOrder=true|false]`
  (copied from lib.rs:194). The Segment table below it is unchanged.
- Replace line 63 with: the parameter list — omitted
  `retain`/`copy`/`failFast`/`anyOrder` fall back to the component-level
  `MockConfig` defaults, omitted `expectedCount` has no component
  fallback — the first-creation-only override rule, and a relative link
  to the test page's Endpoint expectations section.

No new parameter table, no semantics for `retain`/`copy`/`failFast`/
`expectedCount` (out of scope per proposal).

## Affected crates

None. Docs-only: `docs/src/yaml-dsl/route-level-config.md`,
`docs/src/testing/camel-test.md`, `docs/src/components/mock.md`.

## Architecture boundaries

No runtime, DSL, components, services, languages, or functions surface is
touched. All edits are inside `docs/src/**`. The change documents existing
behavior; it introduces none.

## Spec disposition

`skip_specs: true` in `.openspec.yaml`. Reason: no behaviour change — the
docs are brought back in line with shipped code; no requirement, scenario,
or capability surface changes (precedent: `2026-12-19-camel-test-failure-
expect-extract`). `openspec validate` must pass cleanly with skip_specs.

## Alternatives considered

- Full URI-parameter table on `mock.md`: rejected — out of mission scope,
  four extra parameters would need their own verified semantics; the format
  line names them without explaining them.
- Adding a `code` YAML example to route-level-config.md: rejected — the
  page documents config objects in tables with prose notes, not per-field
  examples; one accurate row is the ordered deliverable.
- Documenting `anyOrder` under `## Reply assertions` (next to the line-155
  reference): rejected — the parameter belongs to endpoint expectation
  matching, not reply assertions; introducing it in Endpoint expectations
  and letting line 155 reference it reads forward correctly.
