# Proposal: idempotent-wedge-doc

## Why

A delivery future of the `idempotent_consumer` step can be dropped between the
ownership take (`pending` → `in_flight`) and the resolution of the key's
reservation step (Tower timeout, route shutdown, cancel token). The drop leaves
the key in the `in_flight` marker set. While the marker remains, later
deliveries of that key through the same segment or its clones fail loudly with
the pending-rollback-recovery error, and retrying through those clones does
not clear it. A process restart discards the marker without changing
repository state, because the state is process-local.

Returning the key to `pending` on drop (an RAII guard) is unsound: repositories
whose write can outlive the dropped future exist today — redb wraps `add` and
`remove` in `spawn_blocking`
(`crates/camel-core/src/idempotent/redb_repository.rs:139-199`), and Redis can
apply a `SET NX` whose response was lost (ADR-0063, Contract C1: never
re-issued). A successor's recovery retry could then race the corpse write and
ack a delivery as a false duplicate — silent loss. ADR-0090 refuses silent loss
in favour of the current loud wedge. An e_gpt round-2 finding, confirmed by
e_opus on 2026-12-04, re-scoped bd `rc-0hpww` to "document the wedge"; the
predecessor mission 671 (`idempotent-inflight-guard`) and its healing design
are dead. A lease/epoch alternative is a separate owner ticket (`rc-bp4l6`)
and is out of scope.

While the marker remains, later deliveries of the wedged key through the same
segment or its clones fail loudly with the pending-rollback-recovery error,
and retrying through those clones does not clear the marker. A process restart
discards the marker without changing repository state.

## What Changes

Four edits, no production code change, no new dependency:

1. Spec delta against `openspec/specs/eip-idempotency/spec.md`: one new
   requirement stating the cancellation contract (process-local marker, wedge
   on drop, loud failure for later deliveries through the same segment or its
   clones until restart, restart discards the marker without changing
   repository state, loudness is deliberate per ADR-0090).
2. Module doc in `crates/camel-processor/src/idempotent_consumer.rs` near the
   `pending`/`in_flight` fields of `PendingRollbacks`: the same contract in one
   paragraph, naming `eager: true` as the only mode whose reservation window is
   affected (the default is lazy).
3. User docs in `docs/src/eip/idempotent-consumer.md`: one short subsection
   "Cancellation and the in-flight marker" with the operational consequence:
   restart the process; do not expect a retry to clear the marker.
4. One characterization pin test
   `dropped_future_leaves_the_key_wedged_until_restart` in
   `crates/camel-processor/src/idempotent_consumer_tests.rs`, using the
   existing `MockRepo` gate plumbing. Green on arrival; must stay green.

Affected crates: `camel-processor` (doc comment + test only).

## Acceptance criteria

- The spec delta parses (`openspec validate`) and states the cancellation
  contract with the scoped retry/restart wording.
- The pin test passes and asserts: marker set after abort, loud second
  delivery through a clone sharing the marker, fresh segment sharing only the
  same repository (restart simulation) reserves and runs the child exactly
  once.
- No `pending`/`in_flight` semantics change, no repository trait change, no
  `eager` default change; observable behaviour is unchanged.

## Risk budget

Documentation and characterization only. The only executable artifact is one
`#[cfg(test)]` test; it cannot drift into behaviour change because it asserts
the current wedge, not a fix. Out of bounds: guards, drop restore, epoch/lease
design, ADR amendments, repository changes.
