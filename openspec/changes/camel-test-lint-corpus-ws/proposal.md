# Proposal: camel-test-lint-corpus-ws

## Why

The `ws-subprotocols` bug (rc-zjdqk, mission 738) was a metadata-vs-lint disagreement:
the camel-ws `config` macro declared `subprotocols` without a default, so the inferred
metadata marked it required and `camel-lint`'s R-URI-known rule demanded it on every
plain `ws://` URI — while the runtime treated it as optional (default `""`). The fix
added `default = ""`, and two-sided unit locks exist (a camel-ws metadata assertion and
a camel-lint predicate test). But no lint-corpus example exercises a plain `ws://` URI
through the production catalog: `crates/camel-cli/tests/lint_corpus.rs` globs
`examples/**/*.{yaml,json}` and `crates/**/tests/fixtures/**/*.{yaml,json}`, and none of
those files contains `ws://`. The end-to-end composition — real component metadata
flowing through the real lint rule — is unlocked (bd rc-32bti).

A corpus example is the lock that fails if anyone reverts the metadata default: the
fixture would start emitting `R-URI-known:missing-required-option`, tripping both the
set-equality gate and the explicit ws assertion.

## What Changes

- Add one corpus fixture `crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml`:
  a route with a plain `ws://localhost:8080/path` endpoint (no query options) and a
  simple `log` step, in the style of the existing fixtures (English, cites rc-32bti /
  rc-zjdqk).
- Add an explicit assertion in `lint_corpus.rs` that the ws fixture emits no diagnostics
  at all (the probe confirmed zero), so reverting the metadata default fails the suite
  with a targeted message, not only via the generic gate.
- No baseline change: zero diagnostics means no baseline tuple (verified by probe).
- No runtime, lint-rule, metadata, or docs changes.

Explicitly excluded: any change to camel-ws metadata, camel-lint rules, `examples/**`,
ADR/context docs. Test-only lock.

## Acceptance criteria

- `cargo test -p camel-cli --test lint_corpus` passes with the fixture in the corpus.
- The new assertion test fails if `subprotocols` metadata becomes required again
  (reverting the rc-zjdqk default reintroduces the diagnostic).
- No baseline entry is added for the ws fixture (zero emitted diagnostics).
- Existing tests stay green; `cargo test -p camel-cli --lib commands::test` unaffected.

## Risk budget

Minimal: two test-tree files under `crates/camel-cli/tests/`. Risk is a fixture that
emits an unexpected diagnostic — the probe already ran the production engine over the
fixture and observed zero diagnostics, so this is closed. Out of bounds: production
code, spec canon, CI config, docs.

## Affected crates

- `camel-cli`: tests only (`tests/lint_corpus.rs`, `tests/fixtures/lint-corpus/`).

## References

- bd rc-32bti (this change), rc-zjdqk (parent fix, landed 6ed667938).
- CONTEXT-MAP.md domain language: `ws:` is a component scheme registered through
  component metadata; R-URI-known is the lint rule family over known-scheme URIs.
