# Proposal: http-redaction-test-flake

## Why

`camel-component-http::tests::error_context_redacts_query_sentinel`
(`crates/components/camel-http/src/lib_tests.rs:11134`) failed once inside a full
`cargo test --workspace --lib` run under heavy concurrent load (695 passed / 1 failed,
bd **rc-kevnm**, discovered-from rc-d4nyu) and passes deterministically in isolation and
full-crate reruns. The test pins the redact-by-construction contract for failed-auth
error paths (a sentinel query credential must not appear in the reply body nor in any
tracing record), so flakiness here erodes trust in the redaction guardrails without any
production signal. The audit (design.md) pins the interference class: the crate's 15
traced tests share one process-wide, append-only capture buffer (`tracing_test` 0.2.6
global buf, filter `trace` for all targets via workspace `no-env-filter`), run on
parallel test threads, and the whole-buffer readers in `lib_tests.rs` and
`tls_allowlist_tests.rs` assert across sibling windows — so the query test's positive
control can already be satisfied by a sibling's identical warn before this request's
record exists.

## What Changes

- Add one process-wide log-capture lock (`Mutex<()>`, poison-tolerant acquisition) in a
  `#[cfg(test)]` harness module. Each `#[traced_test]` in the crate (15 total:
  `lib_tests.rs` x6, `tls_allowlist_tests.rs` x2, `tls_tests.rs` x7) acquires the guard
  as its first body statement and holds it through the assertion window. The guard
  records the buffer length at acquisition; window-scoped readers assert against the
  slice appended during the test's own window — matching the tests' stated intent
  ("no tracing record during request handling may render the credential") and removing
  cross-window contamination in both directions (no interleaving of participating
  writers with the assert window, no prior-sibling residue). Untraced tests can still
  append to the buffer concurrently, but they never emit these sentinels or route-unique
  markers, so they cannot satisfy or violate these assertions. The buffer stays
  append-only; nothing is reset.
- Strengthen the query test's positive control to a per-request proof: a window line
  carrying both the `Authentication failed` message and the route-unique
  `path=/secure-query` field marker (new single-line conjunctive reader). Without this,
  a sibling test's identical warn (e.g. the cookie test, `/secure-cookie`) can satisfy
  the control before this request's record exists.
- Test-only. Production code paths, redaction behaviour, and the body assertions stay
  exactly as they are; the positive control becomes louder, not weaker. Every request
  window that presents a sentinel keeps its negative sentinel check.
- Explicitly excluded: production redaction logic, the per-iteration 10s deadline arms
  (deliberate lintwiden D4.2 pattern; residual stall risk documented in design.md),
  `.opencode/*`, `.github/*`, ADRs, spec canon.

## Acceptance criteria

- Every traced test in camel-http holds the shared capture lock across its assert
  window; whole-buffer sentinel reads become window-scoped (slice from window start);
  no sleeps or new timing assumptions introduced.
- The query test's positive control matches on message + `path=/secure-query` within
  the test's own window (this request's record).
- Determinism evidence: 20+ repeated `cargo test -p camel-component-http --lib` runs
  with default parallel threads, all green, including
  `error_context_redacts_query_sentinel` and its siblings every run; commands and
  results recorded in the park report.
- Gates: `cargo test -p camel-component-http`, `cargo clippy -p camel-component-http
  --all-targets -- -D warnings`, `cargo fmt --check --all`, `cargo xtask lint-unwrap`,
  `bash scripts/gates-local.sh` (exit 0), `openspec validate
  http-redaction-test-flake --type change --json`.

## Risk budget

- Acceptable: slightly longer wall-clock for the 15 serialized capture tests (they are
  small; mutual exclusion costs milliseconds-to-seconds, not minutes).
- Out of bounds: weakening any redaction assertion; changing production behaviour;
  sleeps/timing-based fixes; self-blessed gates.

Affected crates: `camel-component-http` (test modules only).
