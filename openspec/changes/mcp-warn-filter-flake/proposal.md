# Proposal: mcp-warn-filter-flake

## Why

`server_protocol_test::pre_2026_07_28_meta_rejected_with_32022` flaked once in
mission 624's gate sweep (bd rc-abx6t, p2): the exactly-one-warn assertion
captures through the process-global warn sink (tests/common/mod.rs
`warn_capture`) filtered by **client peer address only**. The peer is an
ephemeral source port from the shared kernel pool, so a sibling test in the
same binary can reuse the identical `127.0.0.1:<port>` string and over-count
the capture. The comment claiming "the peer address is unique to this test" is
false; the flake cost a real sweep re-run on 2026-11-27 and will recur.

Coupling analysis (full version in design.md): four tests in the binary emit
`-32022` warns into the shared, append-only sink — the test under fix
(`2025-11-25`), `legacy_initialize_does_not_open_session` (two `2025-11-25`
warns), `legacy_initialize_rejected_fail_closed` (one `2025-11-25` warn), and
`initialize_with_baseline_version_rejected` (one `2026-07-28` warn, the
observed collider). Any of the three `2025-11-25` emitters is a latent
collider for a peer+version filter that keeps `2025-11-25`.

## What Changes

- Test-only, one file: `crates/components/camel-component-mcp/tests/server_protocol_test.rs`.
- The flaky test's rejected-version fixture moves from `2025-11-25` to the
  equally-legacy `2025-06-18` (both the `_meta` value and the
  `MCP-Protocol-Version` header, kept consistent), making the
  (peer, expected-version) warn filter airtight: no sibling test in the binary
  sends `2025-06-18`, so port reuse can no longer over-count the capture.
- The peer-only filter becomes a private helper
  `warn_capture_scoped_to_listener` filtering captured warns by peer **and**
  the expected rejected version, with two in-test decoy warns that make the
  pre-fix filter fail deterministically (red-state proof).
- The stale "peer address is unique to this test" comment is rewritten to
  state the actual scoping invariant.
- Excluded: no production code, no other test, no sleeps/retries/`#[ignore]`,
  no loosened assertion, no new dependency, no `scripts/xtask/**`,
  no `crates/components/camel-sql/**`, no `crates/camel-core/src/**`.

Affected crates: `camel-component-mcp` (tests only).

Spec impact: none — behaviour unchanged, no requirement or scenario changes;
`skip_specs: true` is set in `.openspec.yaml`. No `openspec/specs/` delta is
authored, and archive must not modify the spec canon beyond filing the change.

## Acceptance criteria

- `pre_2026_07_28_meta_rejected_with_32022` and
  `initialize_with_baseline_version_rejected` keep their names, bodies'
  JSON-RPC assertions, and the exactly-one-warn strength.
- The warn capture in the flaky test matches on peer **and** expected
  rejected version; no assertion depends on ephemeral-port uniqueness.
- `cargo test -p camel-component-mcp` passes 20 consecutive runs;
  `cargo test -p camel-component-mcp --test server_protocol_test` passes 50
  consecutive runs (single binary, default test threads).
- All AGENTS.md quality gates green (`lint-test-sleep`,
  `lint-unbounded-wait` included).

## Risk budget

- Acceptable: fixture-version swap (`2025-06-18` is a real historical MCP
  revision, rmcp constant `V_2025_06_18`). Rejection path (locked rmcp 3.9.0,
  `handler/server.rs:91-101`): for any non-initialize request whose `_meta`
  carries a version, rmcp runs a plain set-membership check against
  `supported_protocol_versions()` and answers `unsupported_protocol_version`
  echoing the requested string — no date-ordering, no version allowlist.
  `2025-06-18` ∉ `["2026-07-28"]` → `-32022` with `data.requested ==
  "2025-06-18"`. (Versions sorting at/after `2026-07-28` would reach the
  SEP-2243 header checks first; `2025-06-18` sorts before that threshold, so
  the `_meta` path applies.) Empirically re-proven by the deterministic
  decoy probes (tasks.md task 1.1) and the 20×/50× sweep.
- Out of bounds: production warn-format changes, test-thread pinning as the
  fix, weakening the exactly-one assertion, infra-dependent gates.

Bd: rc-abx6t
