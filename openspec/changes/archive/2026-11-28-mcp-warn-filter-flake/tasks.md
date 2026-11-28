# Tasks: mcp-warn-filter-flake

## camel-component-mcp tests

### Task 1.1: De-flake `pre_2026_07_28_meta_rejected_with_32022` via peer+expected-version capture scoping

**Files:**
- `crates/components/camel-component-mcp/tests/server_protocol_test.rs` (modified)

**Steps:**
1. In `pre_2026_07_28_meta_rejected_with_32022`, change the rejected-version
   fixture from `"2025-11-25"` to `"2025-06-18"` in BOTH request-fixture
   places it appears for this test: the `tools_call_with_meta_version("2025-11-25")`
   argument and the `("MCP-Protocol-Version", "2025-11-25")` header pair —
   keep `_meta` and header consistent (the third occurrence, the assertion
   needle, moves in step 3). Do NOT touch the other tests' fixtures
   (`legacy_initialize_does_not_open_session`,
   `legacy_initialize_rejected_fail_closed`,
   `initialize_with_baseline_version_rejected` keep `2025-11-25` /
   `2026-07-28`).
2. Add a private helper in the same file (below the raw-POST helper band,
   above the first `#[tokio::test]` that uses it):
   `fn warn_capture_scoped_to_listener(captures: &common::WarnCapture, peer: &str, expected_version: &str) -> Vec<String>`
   that returns `captures.warn_messages_containing(peer)` filtered to messages
   that ALSO contain `expected_version`. Keep it private (no `pub`), do not
   move it into `tests/common/mod.rs`.
3. In `pre_2026_07_28_meta_rejected_with_32022`, replace
   `let warns = captures.warn_messages_containing(&peer);` with
   `let warns = warn_capture_scoped_to_listener(&captures, &peer, "2025-06-18");`
   Keep the exactly-one assertion and all three content assertions (peer
   named, "unsupported protocol version" present, rejected version named —
   now `"2025-06-18"`), and keep both JSON-RPC body assertions (`-32022`,
   `supported == ["2026-07-28"]`) untouched.
4. Rewrite the stale comment above the filter (the one claiming "the peer
   address is unique to this test") to state the real invariant, citing
   bd rc-abx6t (durable; design.md moves at archive): the warn sink is
   process-global and append-only, peer strings are reusable ephemeral
   ports, and the convention guarding this fix is that **no other test in
   this binary may send `2025-06-18`** — that uniqueness is what makes the
   (peer, expected-version) pair match exactly this test's single rejection
   regardless of port reuse.
5. Add two deterministic red-state probes inside
   `pre_2026_07_28_meta_rejected_with_32022`, emitted via `tracing::warn!`
   AFTER the raw POST (once `response.peer` is known) and BEFORE the warn
   assertions, with a comment explaining them:
   - a decoy shaped like a sibling's rejection naming THIS test's peer with
     a different version: `tracing::warn!("MCP request rejected:
     unsupported protocol version 2026-07-28 (peer {peer})")` — a peer-only
     filter would count it (2 matches), the peer+version filter must
     exclude it; this decoy alone is what makes the pre-fix code fail
     deterministically on every run;
   - a mirror decoy with the fixture version and a never-colliding peer,
     written with the version as a separate format argument so the
     `"2025-06-18"` literal is greppable (matching the acceptance count):
     `tracing::warn!("MCP request rejected: unsupported protocol version {}
     (peer 127.0.0.9:1111)", "2025-06-18")` — a version-only filter would
     count it, and `127.0.0.9` can never substring-match the real peer
     needle (the client peer is always `127.0.0.1:<port>` by loopback
     prefsrc). Together the two probes prove both needles are load-bearing:
     any single-needle filter counts 2 matches and fails.

**Tests:** (executable spec)
- `pre_2026_07_28_meta_rejected_with_32022`: server spawned on
  `127.0.0.3:0`, warn capture installed → raw POST of `tools/call` with
  `_meta` version `2025-06-18` and header `MCP-Protocol-Version: 2025-06-18`,
  then the two decoy warns (step 5) → assert body `error.code == -32022`,
  `error.data.supported == ["2026-07-28"]`; assert exactly ONE captured warn
  matches (contains peer) ∧ (contains `2025-06-18`); assert that warn
  contains "unsupported protocol version". Red-state proof: with the OLD
  peer-only filter the decoy makes exactly-one fail on every run (2 matches);
  with the new filter the test is green deterministically. Command:
  `cargo test -p camel-component-mcp --test server_protocol_test pre_2026_07_28_meta_rejected_with_32022`.
  Expected: passes after the edit (and fails deterministically under the
  pre-edit peer-only filter — the decoy removes the "no red state" gap the
  flake exploited).
- `initialize_with_baseline_version_rejected` (unchanged, regression guard):
  server on `127.0.0.10:0` → raw POST `initialize` with `2026-07-28` →
  assert `-32022` and `supported == ["2026-07-28"]`. Command:
  `cargo test -p camel-component-mcp --test server_protocol_test initialize_with_baseline_version_rejected`.
  Expected: passes before and after (no edits to it).
- Full binary sanity: `cargo test -p camel-component-mcp --test server_protocol_test`
  → all tests pass with default test threads.

**Acceptance:**
- `cargo test -p camel-component-mcp --test server_protocol_test` exits 0.
- `cargo fmt --check -p camel-component-mcp` exits 0.
- `cargo clippy -p camel-component-mcp --all-targets -- -D warnings` exits 0.
- `grep -c '"2025-06-18"' crates/components/camel-component-mcp/tests/server_protocol_test.rs` == 5
  (two fixture strings, the helper-call argument, the assertion needle, the
  mirror-decoy version) and
  `grep -c '"2025-11-25"' crates/components/camel-component-mcp/tests/server_protocol_test.rs` == 5
  (3 in `legacy_initialize_does_not_open_session`, 2 in
  `legacy_initialize_rejected_fail_closed`; the flaky test's three
  occurrences are the ones that moved).
- Test names unchanged: `pre_2026_07_28_meta_rejected_with_32022`,
  `initialize_with_baseline_version_rejected`.
- No `sleep`, no retry loop, no `#[ignore]`, no "at least one" weakening:
  `grep -nE "sleep|retry|#\[ignore\]" crates/components/camel-component-mcp/tests/server_protocol_test.rs`
  shows no new hits.

- [x] 1.1

### Task 1.2: Determinism sweep — 20× suite, 50× binary (empirical smoke check)

**Files:**
- none (verification only; evidence recorded in the mission park report)

**Steps:**
1. Run `cargo test -p camel-component-mcp` 20 consecutive times from the
   worktree with `CARGO_TARGET_DIR=/home/shared/tmp/mcp-warn-filter-flake/target`
   (this exercises all of the crate's test binaries — each binary is its own
   process with its own warn sink), default test threads; record each run's
   exit code and pass count. Role: empirical smoke check complementing the
   deterministic decoy proof of task 1.1 — the sweep cannot alone prove
   determinism (at a 1% per-run flake rate, 50 green runs still occur 61% of
   the time unfixed), but any red run is a mission-blocking defect.
2. Run `cargo test -p camel-component-mcp --test server_protocol_test` 50
   consecutive times in the same environment; record each run's exit code.
3. Record both tallies (X/20, Y/50) for the park report; abort the sweep and
   escalate on any failure (a failure is a mission-blocking defect, not a
   re-run candidate).

**Tests:** (executable spec)
- suite-20×: setup — task 1.1 applied, workspace builds → run
  `cargo test -p camel-component-mcp` 20× → every run exits 0 with all tests
  passing.
- binary-50×: setup — task 1.1 applied → run
  `cargo test -p camel-component-mcp --test server_protocol_test` 50× →
  every run exits 0.

**Acceptance:**
- 20/20 suite runs green, 50/50 binary runs green, tallies recorded.
- `cargo xtask lint-test-sleep` exits 0 and `cargo xtask lint-unbounded-wait`
  exits 0 after the change (no new sleeps/waits introduced).

- [x] 1.2
