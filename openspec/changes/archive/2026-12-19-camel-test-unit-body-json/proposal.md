# Proposal: camel-test-unit-body-json

## Why

bd rc-90k8i (camel-112, p3 bug): `camel test` unit-tier documents reportedly
deliver `inputs[].body` declared as a YAML map or array as an **empty text body
silently**. The mission audit disproves the delivery defect: the unit tier maps
`InputBody::Json` → `camel_api::Body::Json` since the tier's inception
(`runner.rs:251-258`, `e73cd13d7`), and a live repro (variant-tagged `equals`
matchers, `assert.rs:715-719`) proves map and array bodies arrive as typed
`Body::Json` at the mock. The real, live defect is in **failure reporting**:
`equals` carries string payloads as `Body::Text` (`document.rs:447-452`), so a
string `equals` never matches a delivered `Body::Json`, and the `Equals` arm of
`mismatch_note` returns no shape note (`matcher.rs:176`) — the FAIL renders
`expected equals {"a":1}, got {"a":1}` with both sides visually identical and no
variant named. That diagnosability hole explains the report's shape and is the
behaviour this change fixes.

## What Changes

- **Typed delivery stays unchanged.** Map/array input bodies keep delivering as
  typed `Body::Json`; string bodies as `Body::Text`; absent bodies as
  `Body::Empty`. No serialization change, no parse rejection, no routes/mocks
  semantics change.
- **One diagnostic change, `Equals` variant mismatch only** (owner:
  `camel-component-mock`, the shared matcher algebra's host per ADR-0072 §3):
  `BodyMatcher::mismatch_note` gains an `Equals` arm producing a shape note when
  the expected and received body variants differ — `body is JSON, expected
  text` / `body is text, expected JSON`. Equal-variant value mismatches keep
  rendering through `Display` with no note. Matcher semantics unchanged:
  a variant mismatch stays a non-match; `matches()` is evaluated before the
  note renders (ordered bodies `assert.rs:523-534`, replies
  `runner.rs:626-645`), so verdicts and exit codes are unchanged. `anyOrder`
  rendering is untouched (it only adds detail for `jsonSchema`,
  `assert.rs:488-505,679-685`). This is an explicit, scoped exception to the
  byte-identical diagnostics rule of the canon "shared matcher algebra
  consumption" requirement.
- **Regression tests** (executable) pinning the delivered form — map →
  `Body::Json`, array → `Body::Json`, `"x"` → `Body::Text`, omitted →
  `Body::Empty` — and pinning the new diagnostic: text-equals against a JSON
  body (ordered path and `expectReply`) exits 1 naming the shape; equal-variant
  `{a: 1}` vs `{a: 2}` exits 1 with no shape note. Unit tests in
  `camel-component-mock` pin the note contract itself.
- **Spec**: ADD-only delta (delivery semantics + the scoped diagnostic
  exception). **Docs**: one accurate statement in `docs/src/testing/camel-test.md`.

Affected crates: `camel-component-mock` (diagnostic), `camel-cli` (tests only),
docs, openspec canon.

## Acceptance criteria

- Map body `{a: 1}` and array body `[1, 2]` deliver as JSON; scalar `"x"` as
  text; absent body as empty — pinned by named regression tests (exit 0 for the
  matching three, exit 1 for the `exists`-on-empty proof).
- `equals: '{"a":1}'` against a delivered `Body::Json` fails with a message
  containing `body is JSON, expected text` (ordered assertion and `expectReply`
  rows); the same-shape value mismatch carries no shape note.
- `camel-component-mock` unit tests pin both note directions, the
  equal-variant no-note case, and the cross-variant static fallback
  (`body variant differs from expected`).
- Verification lanes (AGENTS.md registry, both required): `cargo test -p
  camel-component-mock` · `cargo test -p camel-cli --no-default-features
  --features flavor-regular,exec --no-fail-fast`. Supplemental mission gate:
  `cargo test -p camel-cli --lib` (`commands::test` suites pass; the 26
  pre-existing `commands::job` environmental failures recorded if they
  manifest). Remaining gates: `cargo clippy -p camel-cli --all-targets -- -D
  warnings` · `cargo fmt --check --all` · `cargo xtask lint-unwrap` ·
  `bash scripts/gates-local.sh` · `openspec validate
  camel-test-unit-body-json --type change --json`.

## Risk budget

- Delivery behaviour frozen: zero changes to `deliver_input`, `Body` mapping, or
  matcher `matches()` — only `mismatch_note` rendering for `Equals`.
- The diagnostic exception is scoped: ordered mock assertions and `expectReply`
  only; `anyOrder` untouched; all other matchers byte-identical.
- Out of bounds: ADRs, `.github/`, `.opencode/`, `flake.nix`, equality untagging,
  content-type synthesis, scenario-tier changes.
