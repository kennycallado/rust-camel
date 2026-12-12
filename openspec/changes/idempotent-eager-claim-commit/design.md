# Design: idempotent-eager-claim-commit

## Approach

Replace the eager `add`/reservation window in `IdempotentConsumerSegment`
with the fenced claim/commit lifecycle of ADR-0105, add the abandoned-token
registry and drop guard, wire `reservation_ttl`, and delete
`PendingRollbacks`. The repository contract (mission 1, landed) is consumed,
not changed.

### Eager flow (claim → child → commit/release)

```
extract key (missing-key policy unchanged) → compose namespace (unchanged)
if eager:
  token = ReservationToken::generate()
  guard = AbandonGuard::arm(registry, token, ttl)        // local only
  match repo.claim(key, token, ttl):
    Claimed            -> run child; on terminal outcome commit/release (below)
    Committed          -> disarm guard; duplicate skip (property + counter)
    HeldBy(t)          -> takeover decision (see matrix); guard disarmed on
                          every branch that does not proceed
    Err(e)             -> disarm guard; Failed(e). NO abandoned marking
                          (ADR-0105 D3 is normative: the retry fails loudly
                          until the claim heals — never skips)
  child terminal:
    Completed | Stopped          -> commit(key, token): Committed -> return
                                    child outcome; LostLease -> error log +
                                    counter camel.idempotent.commit_lost_leases,
                                    return child outcome (the child ran)
    Failed(e), remove_on_failure  -> release(key, token): Released | NotHeld ->
                                    Failed(e); Err(release_err) -> mark token
                                    abandoned, Failed(e) (child error stays the
                                    primary error; error-level log carries both)
    Failed(e), !remove_on_failure -> commit(key, token) (as above)
else (lazy): contains -> child -> add, byte-for-byte unchanged
```

No `contains` call on the eager path: `claim` is the atomic check-and-reserve
(`Committed` answers the contains question for this delivery). The lazy path
keeps `contains`.

### `HeldBy(t)` takeover matrix (bounded, one extra round max)

| condition on `t` | action |
| --- | --- |
| abandoned in this process | retarget the guard's token to `token2` **before** awaiting `take_over(key, t, token2, ttl)`, then: `TakenOver` → run child under token2; `Committed` → duplicate skip; `Absent` → retarget the guard to a freshly minted `token3` **before** awaiting one fresh `claim(key, token3, ttl)` (token2 never entered the repository; token3 is minted fresh — a token is never reused across attempts); that claim's outcomes: `Claimed` → run child, `Committed` → duplicate skip, `HeldBy` → loud failure, `Err` → fail the delivery; `HeldBy(other)` from the take_over itself → loud failure |
| otherwise (own live or foreign live) | loud failure naming step, repository, and the reservation-held reason; no duplicate property, no child |

The `Absent` → fresh-claim branch can itself return `HeldBy` (another process
claimed in between) → loud failure. No loop: at most one takeover round plus
one fresh claim per delivery; anything else fails loudly (fail-safe).

### Abandoned-token registry

- Structure: `AbandonedTokenRegistry { entries: HashMap<ReservationToken,
  Instant /* deadline */> }` behind `Arc<std::sync::Mutex<..>>` on the
  segment, shared by all clones (replaces the `rollback_state` Arc; poison
  recovered via `into_inner`). Lock is taken, mutated,
  dropped — never held across an `.await`.
- Marking triggers — exactly two, per ADR-0105 Decision 4: (1) the drop guard
  firing (future dropped between token generation and terminal resolution),
  (2) a failed `release`. Marking writes a local flag only; no repository
  operation. A `claim` that returns `Err` does NOT mark: ADR-0105 Decision 3
  specifies the retry "fails loudly until the claim heals", so the landed
  claim must stay live-in-registry (unmarked) and heal at expiry.
- Deadline: `mark-time + ttl`. After the deadline the claim is provably dead
  (claims are never renewed; `HeldBy` is only reported for a live claim), so
  the entry can no longer influence any decision; a `HeldBy` for such a token
  is impossible, and treating it as live-foreign (loud failure) is the safe
  direction.
- Bound: capacity 1024 entries. Purge expired entries opportunistically on
  every registry access; if still at capacity, evict the earliest-deadline
  entries until under capacity. Overflow direction: losing an abandoned mark
  converts a would-be takeover into a loud failure until expiry — availability
  only, never a silent skip (ADR-0105 Decision 6).
- Clock: `std::time::Instant` (monotonic, process-local — the registry is
  process-local state; claim expiry itself stays the repository's business,
  injected-clock tested in camel-core M1 conformance).

### Drop guard

The registry and guard use `Arc<std::sync::Mutex<AbandonedTokenRegistry>>`
(the old `rollback_state` lock pattern): `Drop` cannot await, so the guard's
`Drop` impl takes the synchronous mutex and recovers from poisoning with
`unwrap_or_else(|e| e.into_inner())` (a poisoned map of abandoned marks is
still a consistent map — the same recovery the old sets used). Lock is
taken, mutated, dropped — never held across an `.await`.

`AbandonGuard { registry: Arc<std::sync::Mutex<AbandonedTokenRegistry>>,
token: ReservationToken, ttl: Duration }` is a local of the `run()` async
block, so dropping the delivery future drops the guard (async-block locals
run their destructors on future drop). `Drop` marks the guard's CURRENT
token abandoned. Every terminal path (duplicate skip, claim Err, loud
failure, after commit, after release) disarms the guard explicitly before
returning. **Retarget timing is part of the contract:** the guard's token
is replaced with the takeover's `token2` BEFORE the `take_over` call is
awaited, and with the fresh `token3` BEFORE the post-`Absent` claim is
awaited — so a future dropped mid-`take_over` or mid-claim marks the token
whose write may land detached, never a token whose fate is already settled.
A take_over abort scenario pins this (probe: abort while parked inside a
gated `take_over`; the next delivery must recognize `token2` as abandoned
and heal). The guard NEVER issues a repository operation — that is the
exact property the rejected RAII guard of mission 671 lacked (ADR-0105
Context): healing happens only through the successor's fenced `take_over`,
so a detached write from the dead owner loses the token check.

Window analysis (why no silent loss is possible):
- drop during `claim`: claim may land detached (redb `spawn_blocking`, Redis
  `SET NX`) → record is `Claimed(dead token)`; next delivery sees
  `HeldBy(dead)` with the token marked abandoned → `take_over` wins the token
  check; the dead owner has no later write to race.
- drop during child: claim in place, never committed → never read as
  processed (`contains` reports Committed only) → successor takes over, child
  re-runs exactly once.
- drop during `commit`: only reachable after the child resolved, so the
  detached commit landing is the correct final state; if a successor took
  over first, the late commit loses the token check (`LostLease`) — no-op.
- drop during `release`: same fencing; whichever of (release lands, successor
  takes over) happens, the child re-runs or the claim is gone — never a skip.

### `reservation_ttl`

- DSL: `reservation_ttl: Option<String>` on `IdempotentConsumerBody`
  (duration string, humantime format — `camel-config` precedent).
- Single source: `pub fn parse_reservation_ttl(Option<&str>) ->
  Result<Duration, CamelError>` in `camel-processor` (the
  `OnMissingKey::parse` pattern; camel-core and camel-dsl both call it —
  lint-single-source clean). Absent → 300 s. Bounds: 1 s – 24 h; violations
  are `CamelError::Config` naming the field:
  `idempotent_consumer: invalid reservation_ttl '...'; must be a duration
  like "30s" or "5m" within 1s..=24h`.
- Default **300 s**: it must exceed the worst-case child run time
  (ADR-0105 Decision 4); five minutes covers slow children (long DB rounds,
  slow external calls) without stretching crash recovery past five minutes,
  and it is the same order as the old default redb durability expectations.
  Documented caveat: a child longer than the TTL can be processed twice;
  lease renewal is out of scope (ADR-0105).
- Plumbing (mechanical, precedent `on_missing_key`/`namespace`, bd
  `rc-xmqo2`): `BuilderStep::IdempotentConsumer` (camel-core
  `route_definition.rs`) gains `reservation_ttl: Option<String>`; the DSL
  compile passes it through; the camel-core step compiler resolves it via
  `parse_reservation_ttl` (compile-time rejection = the load-time validation
  the order asks for) and hands the resolved `Duration` to
  `IdempotentConsumerSegment::new`, which re-validates via
  `camel_api::validate_reservation_ttl` as the constructor backstop (the
  namespace pattern). **No camel-api edit; no backend edit.**
- Order-scope note: the order says "camel-processor and camel-dsl only" and
  forbids touching camel-api/the backends. The knob cannot reach the segment
  without the existing camel-core enum field (that is where
  `BuilderStep::IdempotentConsumer` lives — camel-builder only re-exports and
  name-maps it). This is the same mechanical path two prior ADR-0099 knobs
  took; it changes no camel-core behaviour. Flagged for the bless gates to
  rule on.

### `PendingRollbacks` deletion inventory

Code (camel-processor `idempotent_consumer.rs`): `PendingRollbacks`,
`rollback_state` field, `clear_in_flight`, `lock_rollback_state`, the
recovery-owner critical section, the recovery `remove` retry, the failed-
rollback `pending` seeding. The doc comment's "Cancellation contract"
paragraph (wedge rationale) is replaced by the claim/commit lifecycle.

Tests — deleted (exist only to pin the deleted machine):
`failed_rollback_preserves_child_error_and_logs_context`,
`pending_removal_fails_again_fails_without_repo_or_child`,
`pending_rollback_retried_then_child_runs_exactly_once`,
`marker_cleared_on_eager_reservation_resolution`,
`marker_cleared_on_lazy_bookkeeping_resolution`,
`in_flight_failure_paths_clear_the_marker`,
`raced_delivery_during_removal_fails_loudly`,
`raced_delivery_after_removal_before_reservation_fails_loudly`,
`dropped_future_leaves_the_key_wedged_until_restart`,
`namespace_key_reaches_pending_and_in_flight`.

Tests — rewritten to the new shape (assertion preserved, mechanism updated):
- `failed_rollback_preserves_child_error_*` → failed **release** preserves
  the child error variant, logs both errors, marks the token abandoned
  (spec: "Failed release fails the exchange and the claim heals").
- `raced_delivery_during_removal_fails_loudly` → raced delivery against a
  **live claim** fails loudly with the reservation-held reason, no duplicate
  property, no child (the claim/commit replacement for the in-flight races).
- `namespace_key_reaches_pending_and_in_flight` → the composed key reaches
  `claim`/`take_over` (repository op log).
- `eager_race_duplicate_sets_property_and_counter` → claim reports
  `Committed` instead of add reporting `Ok(false)`.
- `eager_mode_removes_key_on_failure_when_configured` and
  `eager_rollback_then_retry_runs_child_again` → `release` replaces `remove`
  in the op-log assertions.
- `eager_without_rollback_keeps_at_most_once_with_observable_skip` → commit
  (not skip-the-write) on failed child with `remove_on_failure: false`; retry
  still skips observably.

Unchanged tests keep passing as-is (duplicate contains-hit, child outcome
propagation, contract C1 read failure, Stopped, async-id error, missing-key
matrix, empty-key, non-eager add-failure counter, namespace separation and
validation, `mock_repo_fenced_ops_roundtrip`).

### Red-on-main probes (written first, recorded failing, then green)

All five live in `crates/camel-processor/src/idempotent_consumer_tests.rs`
against `MockRepo` (which mission 1 already taught claim/commit/release —
`mock_repo_fenced_ops_roundtrip` — so the probes compile on the unmodified
tree and fail **behaviourally**). Sequencing, explicitly: the MockRepo
test-support extensions (lost-response-claim, forced-expiry hook,
release-failure, take_over gate) and the five probes land together in the
FIRST commit — "red on main" means red against main's processor logic; the
test doubles are inert test-support additions, not source changes, and the
probes exercise no new processor behaviour when they fail. Interleaving uses
the file's `OpGate` handshakes + `tokio::spawn`/`abort`; clock control uses
a `MockRepo::expire_claim(key)` test hook (the forced-expiry pattern of the
M1 redis conformance). No wall-clock sleeps anywhere (lint-test-sleep).

A sixth probe pins the blessed retarget timing (new behaviour, so green-only
— the mechanism does not exist on main): abort while parked inside a gated
`take_over`; the next delivery must recognize the takeover's `token2` as
abandoned and heal.

| probe | red failure shape on main |
| --- | --- |
| `rc-4tfro` — `eager_delivery_dropped_during_child_recovers_on_next_delivery` | drop mid-child (child gate + abort); next delivery must run the child exactly once; on main it sees `contains == true` and skips as a duplicate → "child ran 0 additional times, duplicate property set" |
| probe window b — `eager_true_reservation_window_never_reads_as_processed` | same drop; THEN `repo.contains(key)` must be `false` while the step is abandoned mid-flight (a live claim is never read as processed); on main the eager `add` wrote a processed marker → contains is `true` |
| cancellation wedge — `drop_during_reservation_call_does_not_wedge` | abort while parked inside the gated `claim` (main: gated `add`), release the gate so the detached write lands; next delivery must take over and run the child; on main it skips as a duplicate |
| `rc-svsdw` — `claim_lost_response_fails_loudly_and_never_skips` | arm MockRepo lost-response-claim (returns `Err`, write lands as `Claimed`); first delivery must fail, retry must fail loudly with the reservation-held reason (never a duplicate skip), and after `expire_claim` the child runs once; on main the processor never claims, so the first delivery succeeds via `add` → probe fails immediately ("expected the first delivery to fail") |
| `rc-1lgfm` — `failed_release_then_restart_does_not_skip` | arm `failing_remove_once` + `failing_release_once`; child fails → exchange fails with the child error; new segment (fresh registry, same repository) = restart: delivery before expiry must fail loudly (reservation-held), never skip; after `expire_claim` the child runs once; on main the fresh segment finds `contains == true` and silently skips → "second delivery completed as duplicate, child never re-ran" |

The red probes are committed first (`test(idempotent-eager-claim-commit):
red probes ...`), their failing output recorded verbatim for the park, and
the implementation commits turn them green without touching their
assertions.

### Observability and errors

- New counter: `camel.idempotent.commit_lost_leases`, label `repository`
  (name fixed here per ADR-0105 Decision 3's "name fixed in the spec").
- New failure reason string:
  `idempotent_consumer: key is held by a live reservation claim (repository
  '<name>')` — replaces the recovery-in-progress error as the loud
  raced-delivery failure.
- `camel.idempotent.duplicate` / `camel.idempotent.duplicates`: unchanged,
  now also covering claim→`Committed`.
- Lazy `add_failures`: unchanged.

### Spec-delta deviation ledger (order: "keep every existing scenario byte-identical")

Scenarios kept byte-identical: every scenario of the three MODIFIED
requirements not listed below — eager-rollback-default, at-most-once opt-in,
duplicate-skip property/counter, non-eager add failure, namespaces separate,
absent namespace, invalid namespace, empty key before prefixing, exported
namespace schema. Requirements untouched by this change (missing-key policy,
DSL on_missing_key surface) are absent from the delta entirely.

Scenarios that cannot stay byte-identical because they name the deleted
machine; the assertion survives, the mechanism moves:

| canonical scenario | delta shape |
| --- | --- |
| "failed rollback fails the exchange and preserves the child error type" | ADDED "failed release preserves the child error and logs both errors" (same assertions: child error variant, both errors logged, claim stays) |
| "pending removal fails again", "pending rollback is retried before the reserve on re-entry" | die with the machine; their healing assertions are carried by the ADDED takeover/expiry scenarios |
| "raced delivery during removal / after removal / during in-flight recovery" (3) | replaced by ADDED "raced delivery against a live claim fails loudly" (same assertions: loud failure, no duplicate property, no child, winner proceeds) |
| both "dropped delivery wedges" scenarios | REMOVED requirement (ADR-0105 Decision 5 mandates removal); healing assertions carried by the two drop-recovery scenarios |
| "pending-rollback recovery uses the composed key" | renamed "claim and takeover use the composed key" — same assertion (composed key reaches the recovery operation, per op log); the name is normalized because it references the deleted pending-rollback state |
| "eager race duplicate is observable" | WHEN mechanism updated to claim-reports-Committed; THEN byte-identical |
| "eager rollback default" / "explicit at-most-once opt-in" | byte-identical; only the requirement text above them moves to claim/release vocabulary |

## Affected crates

- **camel-processor**: the whole behavioural change — eager lifecycle,
  registry, guard, ttl field + parse single-source, MockRepo probe modes,
  test rewrite. Cargo.toml gains `humantime` (workspace dep).
- **camel-dsl**: `reservation_ttl` field on `IdempotentConsumerBody` +
  programmatic def, compile-time validation via
  `parse_reservation_ttl`, schema/TS regeneration (`schema` feature parity,
  `cargo xtask schema --check`), compile tests.
- **camel-core** (mechanical only): `reservation_ttl` field on
  `BuilderStep::IdempotentConsumer`, pass-through in the idempotent step
  compiler. No behavioural change; the M1 conformance is untouched.
- **Docs**: `docs/src/eip/idempotent-consumer.md` (lifecycle paragraph +
  TTL caveat; the "Cancellation and the in-flight marker" section dies),
  `crates/camel-processor/CONTEXT.md` rows (segment description, stable
  surface, ADR-0099 section), `CONTEXT-MAP.md` namespace glossary line.
- **docs/adr/0099**: the Decision 7 amendment only.

## Architecture boundaries

Runtime (camel-processor segment) owns the lifecycle; DSL (camel-dsl) owns
the surface and load-time validation; the builder layer (camel-core enum +
compiler mapping) only transports the knob — no behaviour. camel-api and the
services/backends are read-only dependencies here. The repository remains the
single recovery owner across processes and restarts (ADR-0105 Decision 4);
the processor keeps only the in-process abandonment heuristic on top.

## Phases (optional)

Single coherent slice: the lifecycle, registry, guard, knob and deletion are
one behavioural unit (splitting them would ship a half-switched eager step,
which the ADR forbids: "No partial healing ships in between"). Implementation
order inside the slice: red probes → processor core → knob plumbing →
docs/spec alignment → gates.
