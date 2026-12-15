# Design: http-bundle-sse-registration

## Approach

### Evidence ruling — the bundle is right, the test is stale

- **Blessed intent.** The archived `sse-consumer` change (Bd rc-q48en, blessed and
  reviewed per its `.bless.json` / `.review.json`) explicitly planned the registration:
  its `tasks.md` task 2 says `HttpBundle::register_all` (bundle.rs:25-28) "additionally
  registers `Arc::new(SseComponent::new(self.config.clone()))` alongside the existing
  http/https registrations", and its `design.md:18` documents the same. Commit
  `c8ee43b23` ("feat(http): sse: consumer scheme", 2026-11-21) implemented it — the
  shipped line (`bundle.rs:29`) is `SseComponent::new(self.config)`, consuming the
  config without the archive's `.clone()`; that detail differs from the task wording
  but the registration itself is exactly the planned, blessed behavior.
- **The in-crate test was updated; the lane test was missed.** `c8ee43b23` updated
  `bundle.rs`'s own unit test `http_bundle_registers_expected_schemes` to assert
  `vec!["http", "https", "sse"]` (bundle.rs:134) but touched zero `camel-test` files
  (`git show c8ee43b23 --stat | grep -c camel-test` → 0). The lane test predates `sse`:
  `git log -S "http_bundle_registers_http_and_https_schemes"` points to `250c735ed`
  (static file serving), which predates `c8ee43b23`.
- **The scheme string exists.** `SseComponent::scheme()` returns `"sse"`
  (`crates/components/camel-http/src/sse.rs:496`).
- **Canon gap.** `grep -rn -i bundle openspec/specs/camel-http/spec.md
  openspec/specs/sse-consumer/spec.md` matches only "bundled" TLS certificate text;
  no requirement in any capability states which schemes `HttpBundle` registers —
  its scheme membership (and uniqueness) is unwritten.

Verdict: registering `SseComponent` in `HttpBundle` is intended; the camel-test
assertion is stale. Fix the test, not the bundle (a bundle change would be a behavior
change and is out of scope per the mission order).

### Test change (crates/camel-test/tests/http_test.rs, Test 4 only)

- Rename `http_bundle_registers_http_and_https_schemes` →
  `http_bundle_registers_http_https_and_sse_schemes` (the current name names two
  schemes and would be wrong after the fix).
- Cover both spec scenarios in Test 4: drive `register_all` twice — once on a bundle
  built from an empty TOML table (spec scenario 1) and once on a bundle built from a
  TOML table carrying a concrete non-default value, e.g. `connect_timeout_ms = 1000`
  (spec scenario 2). In both runs record the schemes, sort the recording, and compare
  against sorted `["http", "https", "sse"]`: equality asserts exact membership AND
  uniqueness (a duplicate registration fails), while order cannot fail the test.
- Rationale for the sorted comparison: registration order is observable — a recording
  registrar sees it — but no contract fixes it. The schemes are distinct (no
  duplicate-claim arbitration at stake) and the spec delta states membership, not
  order, so the test encodes exactly that. The in-crate `bundle.rs` unit test keeps
  its ordered `vec!` equality; it is stricter than canon and stays untouched.
- Update the Test 4 section comment (line 197) to match.

### Spec disposition — add to camel-http

No requirement states `HttpBundle`'s scheme membership (see canon gap above), so the
delta adds `### Requirement: HTTP bundle registration surface` to the owning capability
`camel-http` (the `HttpBundle` type lives in `camel-component-http`, whose capability
spec is `openspec/specs/camel-http/spec.md`; the `sse-consumer` capability covers
`sse:` URI semantics, not bundle composition). Two scenarios: the empty-config set is
exactly `{http, https, sse}`, and the set is identical for a config carrying values
(registration is unconditional in `register_all`). The requirement states
registration order is not part of the contract, which is the normative backing for
the set comparison.

### Audit of the same file for other stale scheme assertions

Read in full; checked against current code:

- Test 5 `http_bundle_empty_config_uses_defaults` — asserts `from_toml` ok; correct.
- Test 6 `http_bundle_invalid_config_returns_error` — asserts Config error; correct.
- Test 17 `https_component_scheme_is_https` / `http_component_scheme_is_http` —
  single-component scheme strings; verified `https` / `http` still returned; correct.
- Tests 18-20 (endpoint/server config parsing) — no scheme-registry assertions.
- No other `registrar` / `schemes` assertions exist in the file (`grep -n schemes`
  → Test 4 only). `sse` coverage lives in camel-http itself
  (`src/sse_tests.rs`, `tests/sse_consumer_route.rs`); no lane-side gap.

## Affected crates

- `camel-test`: one test renamed + assertion updated (`tests/http_test.rs`).
- `camel-component-http`: no code change; referenced by the test and by the spec delta.

## Architecture boundaries

Test-harness lane and spec canon only. No runtime, DSL, component API, or language
surface changes; no cross-crate dependency changes.

## Alternatives considered

- **Stop the bundle registering `sse`** — rejected: contradicts the blessed
  sse-consumer change; a behavior change that must not ride this test fix.
- **Ordered `vec!` equality mirroring `bundle.rs`'s unit test** — viable, but it
  over-constrains an order no contract states; the set comparison encodes exactly the
  requirement added to canon.
- **Delete the lane test** — rejected: it is precisely the drift detector that caught
  this class of bug (mission 698).
