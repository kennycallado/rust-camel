# Proposal: http-bundle-sse-registration

## Why

The `camel-test` integration lane test `http_bundle_registers_http_and_https_schemes`
(`crates/camel-test/tests/http_test.rs:201`) asserts that `HttpBundle::register_all`
registers exactly `["http", "https"]`. The bundle actually registers three components —
`http`, `https`, and `sse` (`crates/components/camel-http/src/bundle.rs:27-29`) — since
the blessed `sse-consumer` change (Bd rc-q48en, commit `c8ee43b23`, 2026-11-21) made
`SseComponent` part of the bundle and updated the crate's own unit test accordingly.
The camel-test lane test predates `sse` (added by `250c735ed`) and was never updated:
`c8ee43b23` touched zero `camel-test` files. The drift surfaces as a lane failure under
`GATES_LANES=all` (found by mission 698). Evidence for the ruling is in design.md.

## What Changes

- `crates/camel-test/tests/http_test.rs` — Test 4: update the assertion to expect the
  three registered schemes as a sorted-set comparison, covering both spec scenarios
  (empty TOML table and a table carrying a non-default value), rename the test (its
  current name names only two schemes and would be wrong after the fix), and update
  the section comment. Test-only; sorted comparison instead of ordered `vec!`
  equality because registration order is observable but not contractual (design.md).
- `openspec/changes/http-bundle-sse-registration/specs/camel-http/spec.md` — new delta:
  an `HttpBundle` registration requirement on the owning `camel-http` capability. No
  requirement in any capability currently covers bundle registration, and the lane test
  asserts a contract, so the contract is written down.

Explicitly excluded: no production code change (the bundle is right, the test is stale);
no change to `bundle.rs`'s in-crate unit test (it already asserts the three schemes);
no `sse` behavior changes; no other capability or ADR edits.

## Acceptance criteria

- `cargo test -p camel-test --features integration-tests http_bundle` passes.
- The updated test's name matches what it asserts (three schemes, set comparison).
- `openspec validate http-bundle-sse-registration --type change` passes.
- All mission gates recorded green (clippy `-p camel-test`, fmt, xtask lints).

## Risk budget

Test-and-spec-only change: zero runtime, API, or config-schema risk. The only hazard is
writing the spec requirement stronger or weaker than the code's actual behavior; the
delta states the registration set, not an order, so a harmless registration reorder
cannot invalidate canon. Out of bounds: re-pointing the test at a changed bundle (that
would be a behavior change needing its own change, per the mission order).

Bd: rc-ashz5
