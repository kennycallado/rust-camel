# Proposal: camel-test-unit-tier-templates

## Why

The `camel test` **unit tier** loads route files through
`camel_dsl::load_from_file_with_env` (`crates/camel-cli/src/commands/test/runner.rs:191-245`) —
a per-file parse that never runs discovery's two-pass template materialization. A unit-tier
route file carrying one template + `templated_routes` therefore boots **zero** routes: the
materialized `direct:` endpoints do not exist and every input send fails. The scenario tier is
already correct (it loads through `camel_dsl::discover_routes_with_threshold_security_and_env`,
`crates/camel-integration-test/src/boot_scenario.rs:258`; proof scenario
`templated_route_file_materializes_in_tier`). The unit tier silently diverges from the boot tier
on the same route file — the exact class of divergence the tier taxonomy exists to prevent.

bd: **rc-3cnvi** (p3 bug, e_opus-verified).

## What Changes

- Route the unit tier's two file route-source forms (`routeFiles`, `routeFilesFromRoot`)
  through the discovery two-pass (`discover_routes_with_threshold_security_and_env`) the way
  `camel run` and the scenario tier do, keeping the document-env seam (document `env:` map
  first, inline `:-default` second, ambient never) and the typed env probe parity.
- Map `DiscoveryError` variants into the existing document-error string shape (path-annotated,
  built from the structured error fields) so template-free supported YAML keeps unchanged
  executable routes and today's error classes/wording (pinned strings in design.md; explicit
  exceptions: `.json` now loads, unknown extensions and reserved suffixes fail loud, boot-tier
  error precedence for doubly-broken documents).
- Materialization failures (bad parameter, unknown template ref) surface as document errors
  (exit 2) naming the template/route, instead of a silent zero-route boot.
- Inline `routes:` form is unchanged (the test-document schema rejects `templates:` at the
  document level, so templates cannot arrive inline).
- ADD-only delta spec under `mock-testkit` (canon has no unit-tier materialization requirement
  today; the scenario-tier equivalent lives in `integration-tier`).
- No docs change: `docs/src/testing/camel-test.md` makes no claim about templates in route
  files (audit, deliverable 5).

## Acceptance criteria

- Unit-tier document whose route file holds one template + two `templated_routes`
  (`direct:t1`/`direct:t2`) boots and both materialized endpoints accept sends
  (mock-arrival proof, mirroring the scenario-tier test).
- Template materialization failure (bad parameter) exits 2 as a document error naming the
  template/route.
- Document `env:` fixtures resolve inside template parameters through declared-type coercion
  (numeric succeeds, non-numeric fails naming parameter/type/value); typed env probe parity
  holds for ordinary route positions; template-free supported YAML loads with unchanged
  executable routes and today's error classes and wording (pinned in design.md).
- `cargo test -p camel-cli --lib` `commands::test` suites stay green; gates per mission order.

## Risk budget

- Acceptable: literal-path-only behavior deltas for degenerate routeFiles entries
  (`.test.yaml` reserved-suffix fail-loud instead of a parse error; `.json` route files now go
  through discovery's JSON arm instead of the YAML loader; `.txt` gets a clean
  `UnsupportedExtension` error; metacharacter-bearing or non-UTF-8 declared paths are
  rejected naming the original spelling instead of being passed verbatim to the per-file
  loader) — all
  align the unit tier with the scenario tier's existing literal-path handling.
- Out of bounds: no inline-routes materialization, no new lint rule, no classifier machinery,
  no discovery API changes (camel-dsl is consumed as-is).

## Affected crates

- `camel-cli` (commands::test): `runner.rs` `load_routes` file-form arms + error mapping; new
  runner tests.
- `camel-dsl`: consumed, not modified (discovery API already provides everything needed).
