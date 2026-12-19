# Proposal: slim-flavor-partner-validate-test

## Why

`crates/camel-cli/src/commands/test/driver_tests.rs:2720`
`validate_only_partner_proxies_varying_query` boots a `validate.target.partner`
(`provisioning: harness`, `bindVar: UPSTREAM`) with an HTTP harness partner and
asserts `summary.exit_code == 0` plus a `PASS` row for `scenario[1] validate`.
It carries only `#[tokio::test(flavor = "multi_thread")]` — no feature gate —
while the http harness-partner path it exercises exists only behind the
camel-cli `integration-http` feature (ADR-0069 section 8). The slim flavor
(`--no-default-features --features flavor-slim`) does not enable
`integration-http`, so the runtime intentionally degrades http endpoints to the
`infra-unavailable` smoke path (`scenario.rs` `BOOT_SCHEMES` /
`provided_adapters()`), the test's assertions fail, and the slim `--lib` suite
reports a failure (bd rc-93ln2, first observed in mission 350 gates).

This is a test-gating gap, not a slim-flavor runtime defect: the canon states
the fallback is deliberate (`scenario.rs:35-38`: "no `http` partner, so an
`http` endpoint falls back to the smoke path's `infra-unavailable` instead of
a runtime failure"), and the sibling harness-suite module is already gated
(`scenario.rs:878` `#[cfg(all(test, feature = "integration-http"))]` for
`scenario_tests.rs`).

The post-fix full slim `--lib` run surfaced a second test of the same gap
class: `scenario_doc_error_counts_as_parse_error` asserts the
`full-boot-failure` diagnostic, which requires `direct` to be a boot scheme
— unavailable in slim, deterministic failure (see design.md audit).

## What Changes

- Add `#[cfg(feature = "integration-http")]` to
  `validate_only_partner_proxies_varying_query` in `driver_tests.rs`; no
  import changes (the test uses file-local helpers only).
- Add `#[cfg(any(feature = "integration-http", feature = "integration-sql",
  feature = "integration-surreal", feature = "integration-redis"))]` to
  `scenario_doc_error_counts_as_parse_error` in the same file (sibling gap,
  proven by the post-fix full slim `--lib` run: it asserts the
  `full-boot-failure` class, which only the full-boot path produces —
  `direct` must be a BOOT_SCHEME; slim compiles none of the four
  integration features, so the doc takes the smoke path and the diagnostic
  is `infra-unavailable` instead). The `any(...)` form (not
  `integration-http` alone) preserves the test's coverage in sql-only,
  surreal-only, and redis-only CI builds where it legitimately passes.
- No other sibling shares the gap: the post-fix full slim `--lib` run is
  694 passed + this one failure; with both gates it must be fully green.
- The tests stay active and unchanged under default features
  (`flavor-regular` includes `integration-http`).
- Excluded: no runtime code changes, no assertion weakening, no spec deltas
  (`skip_specs: true` — test-only fix).

## Acceptance criteria

- Slim flavor targeted run
  `cargo test -p camel-cli --no-default-features --features flavor-slim --lib
  commands::test::driver_tests::validate_only_partner_proxies_varying_query`
  compiles and reports 0 tests run (test gated out), exit 0.
- Full slim flavor `--lib` suite
  (`cargo test -p camel-cli --no-default-features --features flavor-slim
  --lib`) is green: 0 failed — proving no other slim-blocked test remains.
- Default-feature run `cargo test -p camel-cli --lib commands::test` is green
  and both gated tests execute (names appear in the run).
- `cargo clippy -p camel-cli --all-targets -- -D warnings` (default + slim
  flavor variants) and `cargo fmt --check --all` pass.
- `bash scripts/gates-local.sh` exits 0 (transient unit, polled in-turn).

## Risk budget

- Minimal: two attribute lines in one test file. Reversible by reverting the
  single file.
- Risk accepted: slim `--lib` compiles the rest of `driver_tests.rs`
  unchanged; the full slim `--lib` run is the acceptance proof that no other
  slim-blocked test remains (post-gate run found
  `scenario_doc_error_counts_as_parse_error`, now gated in this change; a
  further failure would be out of scope and filed separately).
- Out of bounds: making the slim flavor support harness http partners (canon
  says the fallback is intentional), touching `.opencode/*`, `.github/*`,
  `flake.nix`, ADRs.

## Affected crates

- `camel-cli`: two test-function gates in `src/commands/test/driver_tests.rs`.

## References

- bd rc-93ln2 (p3 bug)
- ADR-0069 section 8 (scheme provisioning per build flavor)
- `openspec/specs/mock-testkit/spec.md` (harness partner semantics)
