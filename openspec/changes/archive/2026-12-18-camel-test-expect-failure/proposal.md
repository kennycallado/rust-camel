# Proposal: camel-test-expect-failure

## Why

The `camel test` document vocabulary can assert mock counts, bodies, headers,
arrival sequence, and producer replies — but it cannot assert that a route
*fails*. The declarative `fail` bean (`beans: {gate: {kind: fail}}`) exists
precisely to force a route failure, yet the run reports it as a document
error on stderr and exits 2 (`docs/src/testing/camel-test.md:55`): the
author cannot write the natural negative test "this route must fail with
this error". User feedback item 8c (bd: rc-ewvms) asks for an
`expectFailure` assertion plus docs.

## What Changes

- **Included:** an optional top-level `expectFailure` key on unit-tier
  test documents, carrying an optional `message` matcher under the existing
  body-matcher grammar (bare string = `equals`; single recognized matcher
  key = that matcher; regex compile-checked at parse). A document declaring
  `expectFailure` asserts that the run ends in a route failure surfaced
  through `direct:` input delivery whose rendered error matches; a matching
  failure prints one `PASS <doc>#<failure>` row and exits 0; a non-matching
  failure or a run where every input delivers cleanly prints a `FAIL`
  `<failure>` row and exits 1. Harness and authoring delivery faults
  (endpoint creation failure, no registered `direct:` consumer, producer
  creation failure, unregistered component, invalid URI, config error,
  shutdown signaling) stay document errors, exit 2 — the assertion can
  never turn them into passing verdicts. Parse-time rules: `expectFailure` is mutually
  exclusive with `expects`, `sequence`, and any input-level `expectReply`
  (clear rejection messages); `expectFailure` requires at least one input.
  Documents without `expectFailure` keep today's behavior byte-identical
  (delivery failure = document error, exit 2). Docs update in
  `docs/src/testing/camel-test.md`. Delta in the mock-testkit canon: one
  ADDED requirement plus MODIFIED carve-outs (document parsing, exit
  codes/reporting, JUnit report), preserving every existing scenario
  header.
- **Excluded:** failure observability outside input delivery (timer-driven
  or seda-consumer failures stay outside the assertion's reach — documented);
  typed `CamelError` access through the runner result (the rendered error
  text is the assertion surface; no error-class enum is exposed); scenario-
  tier support (the `scenario:` vocabulary is unchanged); new engine or
  mock-component features; classifier machinery for error taxonomy.

## Acceptance criteria

- Valid `expectFailure` documents (bare `{}` and with `message` matchers,
  `equals` and `regex`) parse; conflicting declarations (`expects`,
  `sequence`, `expectReply`, zero inputs, unknown keys) are rejected at
  parse with clear messages, exit 2, existing parse-error protocol.
- Runner: fail-bean route + matching `expectFailure` → PASS row, exit 0;
  route succeeds → FAIL `<failure>` row, exit 1; mismatched message → FAIL
  `<failure>` row, exit 1; a document without `expectFailure` still turns a
  delivery failure into a document error, exit 2.
- JUnit reports carry the `<failure>` testcase; declared-cases accounting
  counts it.
- `docs/src/testing/camel-test.md` documents the key, the matcher surface,
  the interaction rules, and the exit codes.

## Risk budget

Low. The feature is additive behind a new optional key with
`deny_unknown_fields`; the no-key path is untouched. Acceptable risk: the
matcher applies to the rendered `CamelError` display (formatting could
evolve); mitigated by documenting the fail-bean render and offering
`contains`/`regex` in docs. Out of bounds: changes to exit-code precedence,
the settle state machine, or the scenario tier.

Affected crates: `camel-cli` (test command document model, runner, driver
accounting), docs. bd: rc-ewvms.
