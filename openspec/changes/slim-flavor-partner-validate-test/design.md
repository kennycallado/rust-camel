# Design: slim-flavor-partner-validate-test

## Approach

Two attributes: gate the two slim-blocked driver tests with the cfg
expressions matching the build capabilities they require —
`validate_only_partner_proxies_varying_query` needs the http harness
partner (`#[cfg(feature = "integration-http")]`, matching the sibling
harness-suite gating), `scenario_doc_error_counts_as_parse_error` needs a
full-boot scheme (`#[cfg(any(feature = "integration-http",
feature = "integration-sql", feature = "integration-surreal",
feature = "integration-redis"))]`, exactly the cfg arms under which
`scenario.rs` compiles BOOT_SCHEMES containing `direct`). Test-only
change; no runtime code, no spec deltas (`skip_specs: true` in
`.openspec.yaml`).

## Audit (bd rc-93ln2)

### Reproduction (base `7733380e6`, unmodified worktree)

```
cargo test -p camel-cli --no-default-features --features flavor-slim --lib \
  commands::test::driver_tests::validate_only_partner_proxies_varying_query
# CARGO_TARGET_DIR=/home/shared/tmp/slim-flavor-partner-validate-test/target
```

Result: deterministic FAIL (not flaky — the slim build categorically lacks the
adapters):

```
assertion `left == right` failed: the validate-only partner run must pass —
 out: .../a.test.yaml [full]
0 passed, 0 failed, 2 not run, 1 parse-error doc (skipped) — 2 cases in 1 docs
 | err: .../a.test.yaml: infra-unavailable: endpoint direct:start needs the
 direct partner adapter; this build provides only the `fake:` in-memory adapter
 left: 2
 right: 0
test result: FAILED. 0 passed; 1 failed; ... 695 filtered out
```

Exit 2 instead of the asserted 0; the doc is skipped as infra-unavailable, so
no `PASS` row exists either.

### Root cause

- The test boots a `validate.target.partner` (`provisioning: harness`,
  `bindVar: UPSTREAM`) with an http harness partner and a `direct:start`
  stimulus, asserting exit 0 + `PASS` for `scenario[1] validate`.
- camel-cli feature map (`Cargo.toml`): `flavor-slim = ["mqtt", "mqtt-tls",
  "http-static", "sql", "lang-jsonpath", "lang-rhai"]` — **no
  `integration-http`**; `flavor-regular` (default) includes it.
  `integration-http = ["camel-integration-test/http", ...]` — the harness
  http-partner adapter and `direct` boot scheme live behind it (ADR-0069
  section 8).
- Runtime degradation is **intentional canon**, not a defect:
  `scenario.rs` `BOOT_SCHEMES` docs — "no `http` partner, so an `http`
  endpoint falls back to the smoke path's `infra-unavailable` instead of a
  runtime failure" — and `provided_adapters()` ("Without `integration-http`
  the string is the historical one verbatim"). In slim (no integration-*),
  only the `fake:` in-memory adapter exists, exactly what the error names.
- Gating precedent: the whole sibling harness suite is included under
  `scenario.rs:878` `#[cfg(all(test, feature = "integration-http"))] #[path =
  "scenario_tests.rs"] mod tests;`, and `scenario_tests.rs` additionally gates
  per-feature tests (`security`, `integration-redis`). `driver_tests.rs` is
  included via plain `#[cfg(test)] mod driver_tests;` — always compiles —
  and contains **zero** `cfg(feature)` gates.

### Sibling-gap scan (whole `commands/test/` tree)

`provisioning: harness` appears in test fixtures only in `driver_tests.rs`
(one test, line 2720) and `scenario_tests.rs` (module-gated). `partners:` in
test fixtures only in the same two files. No other test in the tree shares
the gap. The test's imports are file-local helpers (`temp_dir`, `run_tests`,
`CleanupPaths`) via `use super::*` — no import gating needed.

### Post-fix discovery: second sibling gap (full slim `--lib` evidence)

After gating the harness-partner test, the FULL slim `--lib` suite
(`cargo test -p camel-cli --no-default-features --features flavor-slim
--lib`) still failed: 694 passed, **1 failed** —
`scenario_doc_error_counts_as_parse_error` (driver_tests.rs:1128). The
static sibling scan (grep for `provisioning: harness` / `partners:`) could
not see this one: it uses no partner at all. Its dependency is structural:

- It writes a scenario doc (`routeFiles: [missing.yaml]`,
  `send: direct:start`) and asserts the stderr diagnostic names the
  `full-boot-failure` class plus `missing.yaml`. Its own doc comment states
  the dependency: "`direct` is a boot scheme, so route discovery fails
  before any context start."
- `direct` is a BOOT_SCHEME only in the four full-boot cfg arms of
  `scenario.rs` (`integration-http`, `integration-sql`,
  `integration-surreal`, `integration-redis`). `flavor-slim` enables NONE
  of them, so the doc takes the smoke path and the diagnostic is the
  `infra-unavailable` class — assertion at driver_tests.rs:1168 fails.
  Deterministic, on base, not flaky.
- In sql-only / surreal-only / redis-only builds (all exercised by CI
  reduced flavors) the test legitimately passes, so the correct gate is
  `#[cfg(any(feature = "integration-http", feature = "integration-sql",
  feature = "integration-surreal", feature = "integration-redis"))]` —
  NOT `integration-http` alone, which would silently drop coverage from
  three CI build configurations.

The mission order's deliverable 2 covers this explicitly ("this test and
any sibling test with the same gap"). Same gap class: a test requiring a
build capability (full-boot schemes) that slim lacks. In scope.

### Verdict (amended)

Two test gates. The slim flavor is NOT expected to support the harness
http-partner path or the full-boot scheme classification (canon: the
`infra-unavailable` fallback is deliberate), so the fix is gates, not
runtime features. This also resolves the bd "possibly flaky" note fully:
TWO tests were failing deterministically in any build without full-boot
schemes; the later v350 verification pass did not exercise this slim
`--lib` filter.

## Affected crates

- `camel-cli`: `src/commands/test/driver_tests.rs` — add
  `#[cfg(feature = "integration-http")]` on
  `validate_only_partner_proxies_varying_query` (doc comment stays attached;
  attribute goes between doc and `#[tokio::test]`), and
  `#[cfg(any(feature = "integration-http", feature = "integration-sql",
  feature = "integration-surreal", feature = "integration-redis"))]` on
  `scenario_doc_error_counts_as_parse_error` (same placement). Assertions
  unchanged; both tests still run under default features.

## Architecture boundaries

Test-only, inside the existing `commands::test` module of `camel-cli`. No
Runtime/DSL/Components/Services/Languages/Functions boundary is crossed; no
public API, no manifests besides none (feature already exists), no spec
delta. Respects ADR-0069 section 8 (scheme provisioning per build flavor).

## Verification plan

1. Slim (exact filter — 0 tests selected proves the gate):
   `cargo test -p camel-cli --no-default-features --features flavor-slim
   --lib commands::test::driver_tests::validate_only_partner_proxies_varying_query`
   — compiles, target test gated out (0 matching), exit 0.
2. Full slim suite: `cargo test -p camel-cli --no-default-features
   --features flavor-slim --lib` — `test result: ok`, `0 failed` (both
   gated tests compiled out; proves no other slim-blocked test remains).
3. Default: `cargo test -p camel-cli --lib commands::test::` — green and
   BOTH gated test names appear as `ok` (`validate_only_partner_proxies_varying_query`,
   `scenario_doc_error_counts_as_parse_error` — they must actually run
   under default features).
4. `cargo clippy -p camel-cli --all-targets -- -D warnings` and the slim
   variant `cargo clippy -p camel-cli --no-default-features --features
   flavor-slim --all-targets -- -D warnings`, plus
   `cargo check -p camel-cli --no-default-features --features
   flavor-slim`.
5. `cargo fmt --check --all`, `cargo xtask lint-unwrap`.
6. `bash scripts/gates-local.sh` (transient unit, polled in-turn).
