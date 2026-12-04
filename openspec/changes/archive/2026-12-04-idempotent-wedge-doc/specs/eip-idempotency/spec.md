## ADDED Requirements

### Requirement: Dropped delivery leaves the in-flight marker wedged until restart

The in-flight marker of the `idempotent_consumer` step SHALL be process-local
state shared by clones of the segment. A delivery future dropped between the
ownership take (`pending` → `in_flight`) and the resolution of the key's
reservation step wedges the key. Dropping the future SHALL leave the key in
`in_flight`. While the marker remains, later deliveries of that key through
the same segment or its clones SHALL fail with the pending-rollback-recovery
error, without a repository operation or child execution. Retrying through
those clones does not clear the marker. A process restart SHALL discard the
marker, not change repository state; subsequent deliveries SHALL follow normal
repository rules. The loud failure is deliberate (ADR-0090): returning the key
to `pending` on drop could let a recovery retry race a repository write that
outlived the dropped future and acknowledge a false duplicate. Only
`eager: true` is affected: `pending` is seeded only on the eager
failed-rollback path, and the default mode is lazy.

#### Scenario: dropped delivery future wedges the key with a loud failure

- **GIVEN** an `idempotent_consumer` step with `eager: true` and a
  pending-rollback key whose recovery owner has taken ownership and is parked
  inside the repository removal, and no other delivery of the key has already
  passed the recovery check
- **WHEN** the owner's delivery future is dropped before the reservation step
  resolves, and a later delivery of the same key arrives through a clone
  sharing the marker
- **THEN** the key is still in the `in_flight` marker set, the later delivery
  fails with the pending-rollback-recovery error, and that delivery performs
  no repository operation of its own and does not run the child

#### Scenario: restart discards the in-flight marker without changing the repository

- **GIVEN** Scenario 1 left the key wedged and the healthy repository has no
  reservation for it
- **WHEN** the process restarts and the step receives the same key against the
  unchanged repository
- **THEN** the step reserves the key and runs the child exactly once
