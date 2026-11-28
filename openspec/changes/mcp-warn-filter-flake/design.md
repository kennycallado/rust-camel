# Design: mcp-warn-filter-flake

## Coupling analysis

### The capture path

`tests/common/mod.rs` installs ONE process-global tracing subscriber per test
binary (`set_global_default`, `OnceLock`). Every `warn!` in the binary lands
in one append-only `Vec<WarnRecord>` shared by all tests, including those
emitted from rmcp transport tasks on other threads. `warn_messages_containing`
filters this vector by message substring. Nothing is ever cleared.

### The warn under assertion

`src/adapter/server.rs::warn_protocol_rejections` emits exactly one warn per
`-32022` reply:

```
MCP request rejected: unsupported protocol version {requested} (peer {peer})
```

`peer` is the client's ephemeral source socket address (`127.0.0.1:<port>`,
from `ConnectInfo`); `requested` is the rejected protocol-version string
echoed from `error.data.requested`. Neither message ever names the listener.

### Who emits `-32022` warns in this binary

| Test | Requests | Warns emitted | `requested` values |
|---|---|---|---|
| `pre_2026_07_28_meta_rejected_with_32022` | 1 | 1 | `2025-11-25` |
| `legacy_initialize_does_not_open_session` | 2 | 2 | `2025-11-25`, `2025-11-25` |
| `legacy_initialize_rejected_fail_closed` | 1 | 1 | `2025-11-25` |
| `initialize_with_baseline_version_rejected` | 1 | 1 | `2026-07-28` |

All other tests in the file either use the discover lifecycle, get `-32601`,
or never produce `-32022`, so they never contribute collidable warns.

### The failure mode

The test asserts `warn_messages_containing(&peer).len() == 1`, where `peer`
is its own connection's source address. Ephemeral source ports come from the
shared kernel pool:

- Concurrently, two sockets to different destinations
  (`127.0.0.3:P3` vs `127.0.0.10:P10`) may legally share one source port.
- Sequentially, a closed tuple frees the port instantly for a different
  destination tuple.
- The sink is append-only for the whole binary run, so a sibling's warn from
  minutes earlier still counts.

Observed in 624: `initialize_with_baseline_version_rejected` reused the same
source port; two warns contained `127.0.0.1:<port>`; `len == 1` failed.
Re-runs passed because the pool handed out different ports — luck, not
determinism.

### Why the order's literal options are insufficient alone

1. **Scope capture to listener/bind** — the warn message does not name the
   listener; scoping by bind requires a production warn-format change
   (observable behaviour, violates the no-behaviour-change constraint).
2. **Filter by peer and the expected version, keeping `2025-11-25`** — kills
   the observed collider (`2026-07-28`) but NOT the two `2025-11-25` emitters
   (`legacy_initialize_does_not_open_session`,
   `legacy_initialize_rejected_fail_closed`). Same-source-port reuse from
   either still over-counts. Necessary but not sufficient.
3. **Serialize with a shared lock** — a lock alone cannot help because the
   sink is append-only (earlier warns persist); it needs mark-snapshot
   machinery plus a coordination contract on all four warn-emitting tests,
   forever. A future warn-emitting test that forgets the lock reintroduces
   the flake. Larger diff, weaker end-state.

## Chosen fix

**Peer + expected-version filter, with the fixture version made unique in
the binary.** In `pre_2026_07_28_meta_rejected_with_32022`:

- The rejected version fixture becomes `2025-06-18` (a real historical MCP
  revision, rmcp constant `V_2025_06_18`), applied consistently to the
  `tools/call` `_meta` and the `MCP-Protocol-Version` header.
- A private helper `warn_capture_scoped_to_listener(peer, expected_version)`
  (name mandated by the mission order) filters captured warns on BOTH
  needles and returns the messages.
- Two synthetic decoy warns emitted inside the test after the request make
  the proof mechanical: one names this test's peer with version
  `2026-07-28` (a peer-only filter would count it), one names a
  `127.0.0.9` peer with version `2025-06-18` (a version-only filter would
  count it; `127.0.0.9` can never substring-match the real peer needle,
  which is always `127.0.0.1:<port>` by loopback prefsrc). Only the
  (peer ∧ version) filter yields exactly one match, and the pre-fix code
  fails deterministically on every run.
- The test asserts exactly one match, and that it names the peer, the
  rejected version, and "unsupported protocol version".

Determinism argument (checkable by reading the file): the only producers of
a warn containing `2025-06-18` are this test's single request and the mirror
decoy — and the decoy names a `127.0.0.9` peer, so only the real warn
matches (peer ∧ version). The sink holds that match exactly once. Port
reuse, timing, and parallelism cannot add a second match. The listener's
rejection is uniquely identified by
(expected rejected version, peer) — this is the test-only realization of
"scope the capture to the listener".

What the test still proves (requirement 3): a pre-`2026-07-28` `_meta`
produces exactly one rejection warn, with JSON-RPC code `-32022`, `data.
supported == ["2026-07-28"]`, and the warn naming the rejected version. The
fixture swap does not weaken any assertion; the version-naming assertion
becomes stronger (it can no longer be satisfied by a sibling's warn).

Cost: ~25 lines in one test (helper, two decoys with explanatory comment,
reworded comment), no other test touched, no common/mod.rs change,
no locks, no sleeps, no retries.

## Alternatives rejected

- Production warn gains the listener address → observable log-behaviour
  change; forbidden by the order.
- Unique version WITHOUT peer in the needle → peer stays in the assertion
  (it must: the peer naming is part of the warn contract), so both needles
  stay.
- `--test-threads=1` → masks, does not remove, the coupling; forbidden
  unless the design argues for it (it does not need it).

## Verification design

- Deterministic: the decoy probes make the pre-fix (peer-only) filter fail
  every run and the post-fix filter pass every run — proof by execution,
  not statistics.
- Empirical smoke check: 20 consecutive full `camel-component-mcp` runs and
  50 consecutive `server_protocol_test` runs (default threads), tallied in
  the park report.
- No new sleeps (`lint-test-sleep`), no unbounded waits
  (`lint-unbounded-wait`).

## Phases

Single-phase: one implementation task, then the gate/determinism sweep.
