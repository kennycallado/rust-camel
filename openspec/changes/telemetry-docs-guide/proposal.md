# Proposal: telemetry-docs-guide

## Why

Users ask four questions about telemetry and find no single answer. The
declarative `metric` step landed in mission 650 and the reference text exists
in `docs/src/services/metrics.md`. The rest is scattered over ADRs, bd text,
and source comments. bd `rc-0eev8` (epic `rc-e6324`) asks for one guide.

The guide must answer:

1. How to get a span per use case without writing telemetry code.
2. How Rust code records spans and metrics, and why the Prometheus endpoint
   does not show those instruments.
3. How a route declares `inc` and `record` instruments.
4. Which limits exist today.

## What Changes

- New page `docs/src/user-telemetry.md`, linked from `docs/src/SUMMARY.md`
  under "Services & observability".
- Four sections: span per use case, metrics from Rust code, declarative
  instruments, known limits.
- One worked YAML route with a `metric` step, one Rust bean snippet, one
  caller/callee route pair for the `direct:` model.
- Every factual statement maps to a source file and line, or to a command
  result. The table lives in `design.md` and in the park.

Explicitly excluded:

- No source change. Any statement that needs a code change parks
  `blocked: behaviour`.
- No edit to the metric section of `docs/src/services/metrics.md`. Mission
  651 owns the histogram-bucket part of that page.
- No new telemetry option. Mission 651 owns configurable buckets
  (`rc-rwhld`).
- No spec delta. `skip_specs: true` because no requirement, scenario, API, or
  runtime behaviour changes.

## Acceptance criteria

- `mdbook build docs` exits 0 and the built book contains the page.
- `mdbook test docs` exits 0. Every Rust block is marked `rust,ignore` or
  compiles. Every non-Rust block carries a language tag.
- Every internal link resolves. The build configuration is checked for link
  validation, and the result is reported in the park.
- The page states the exact span names (`<route id>` and
  `<route id>:<label>` or `<route id>:step-<index>`), the route label per
  backend (`route` in Prometheus, `route.id` in OTel), and the closed label
  set behaviour of the `metric` step.
- The page states that `opentelemetry::global` instruments work only with the
  OTel service active (`--otel` on the CLI) and that the Prometheus endpoint
  does not read the OTel meter.
- Known limits carry bd ids where one exists: `rc-uob0o` (10 s OTLP export
  wait) and `rc-rwhld` (histogram buckets).

## Risk budget

Docs only. The page can state a fact incorrectly, which is the only real
risk. Mitigation: the claim to evidence table, one `mdbook` build, one
`mdbook` test, and one proof run of the existing trace-tree test. No new
dependency, no public API, no runtime path.
