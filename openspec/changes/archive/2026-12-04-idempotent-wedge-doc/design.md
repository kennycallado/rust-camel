# Design: idempotent-wedge-doc

## Approach

Characterization change. The wedge is a deliberate, documented trade: the
in-flight marker is process-local, a dropped delivery future leaves the key in
`in_flight`, and later deliveries of that key through the same segment or its
clones fail loudly with the pending-rollback-recovery error while the marker
remains; retrying through those clones does not clear it (ADR-0090 refuses the
silent-loss alternative; requeue-on-drop is unsound over repositories whose
write can outlive the future — redb `spawn_blocking`, Redis lost `SET NX`
response). A process restart discards the marker without changing repository
state.

The change states this contract in three places and pins it with one test:

1. **Spec delta** (`specs/eip-idempotency/spec.md`, ADDED): one requirement,
   "Dropped delivery leaves the in-flight marker wedged until restart", with
   two scenarios (wedge + loud failure through clones sharing the marker;
   restart discards the marker without changing the repository).
2. **Module doc** (`camel-processor/src/idempotent_consumer.rs`): one
   paragraph appended to the `PendingRollbacks` doc, next to the
   `pending`/`in_flight` field docs it describes. Names `eager: true` as the
   only mode whose reservation window is affected (the default is lazy —
   `camel-dsl/src/model.rs:629`), because `pending` is seeded only on the
   eager failed-rollback path, so `in_flight` can only be wedged under eager.
3. **User docs** (`docs/src/eip/idempotent-consumer.md`): subsection
   "Cancellation and the in-flight marker" after the recovery paragraph:
   restart the process; do not expect a retry to clear the marker.
4. **Pin test** (`idempotent_consumer_tests.rs`):
   `dropped_future_leaves_the_key_wedged_until_restart`. Arrange:
   `seed_pending_via_failed_rollback`, fresh `MockRepo`, `arm_remove_gate`.
   Act: run the consumer in a task; after the removal gate signals entry,
   abort the owner task and await its cancelled join before asserting.
   Assert: `in_flight` contains the key; a second delivery through a clone
   sharing the marker returns the loud recovery-in-progress `ProcessorError`
   with no repository operation and no child run; a fresh segment sharing only
   the same `MockRepo`, not rollback state, simulates the restart — the mock
   starts empty and its remove gate blocks before mutation, so the fresh
   segment reserves the key and runs the child exactly once.
   Handshake-driven (no wall-clock ordering), matching the existing
   raced-delivery tests at `idempotent_consumer_tests.rs:1643-1727`.

## Affected crates

- `camel-processor`: doc comment on `PendingRollbacks`; one test function.
  No non-test source change.

## Architecture boundaries

No boundary crossing. The doc comment describes existing camel-processor
segment state; the spec delta documents existing `eip-idempotency` behaviour;
the user doc describes operator consequences. Repository traits
(`camel-api`), repositories (`camel-core`, `camel-redis-repo`), DSL defaults
(`camel-dsl`), and ADR-0090/0099 are untouched.

## Alternatives considered

- **RAII guard moving `in_flight` → `pending` on drop** — rejected: unsound
  (e_gpt round-2 finding, e_opus ruling 2026-12-04). A repository write can
  outlive the dropped future; a successor's recovery retry can race the corpse
  write and ack a false duplicate (silent loss). Mission 671 built this and
  parked `blocked: blessing-loop`; the design is dead.
- **Narrow remove-phase guard** — rejected: a detached `remove` can still
  delete a successor's reservation; same unsoundness.
- **Epoch/lease recovery** — out of scope; owner probe ticket `rc-bp4l6`.
- **Do nothing (no docs)** — rejected: the wedge is loud but undocumented;
  operators would read the recovery-in-progress error as a bug and retries
  cannot clear it.
