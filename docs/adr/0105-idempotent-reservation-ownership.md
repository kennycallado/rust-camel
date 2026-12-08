# ADR-0105: Idempotent reservation ownership (fenced claim, commit, expiry)

- Date: 2026-12-08
- Status: Accepted by the owner, 2026-12-08. Unblocks bd `rc-6p4di`; the
  implementation lands in the two missions listed under `## Migration`
  (repository contract first, processor only after it lands).
- Source: expert ruling `@experts/e_opus`, 2026-12-04 (recorded only as one
  sentence in bd `rc-6p4di`) and 2026-12-08 (this record); mission 671 park
  (`idempotent-inflight-guard`, spec gate round 2); mission 676 probe
  (`idempotent-drop-semantics`, bd `rc-bp4l6`, reference memo
  `probe-idempotent-drop-semantics-2026-12-05.md`)
- Amends: [ADR-0099](0099-idempotent-reservation-semantics.md) decisions 3, 4
  and 5 (see Decision 7)
- Cross-refs: [ADR-0023](0023-idempotent-repository-trait.md) (repository
  contract C1), [ADR-0090](0090-pre-1.0-compatibility-policy.md) (loud failure,
  no compatibility shims pre-1.0)

## Context

### The wedge (bd `rc-0hpww`)

ADR-0099 decision 4 keeps two process-local sets, `pending` and `in_flight`.
A delivery future that is dropped between the ownership take
(`pending` -> `in_flight`) and the resolution of the reservation step leaves
the key in `in_flight`. Every later delivery of the key fails loudly until the
process restarts. The behaviour is documented and pinned
(`dropped_future_leaves_the_key_wedged_until_restart`; canonical requirement
"Dropped delivery leaves the in-flight marker wedged until restart").

### Why the RAII guard was rejected (mission 671, 2026-12-04)

The ticket asked for a drop guard that moves the key from `in_flight` back to
`pending`. The spec gate rejected it twice. The terminal round-2 finding:
the guard protects the local marker, not the repository write. A repository
write can outlive the dropped future:

- redb runs every write in `tokio::task::spawn_blocking`
  (`redb_repository.rs`, `add`/`remove`/`clear`). Dropping the `JoinHandle`
  detaches the task. The begin-write, insert, commit sequence then runs to
  completion.
- Redis `add` sends one `SET NX` on a multiplexed connection. After the
  command is flushed, dropping the caller does not recall it. A lost response
  gives the same result without any drop: `add` returns `Err`, but the server
  may have applied the write (`idempotent_repo.rs`, doc comment on `add`).

Counterexample: owner A completes the recovery removal, starts the eager
`add`, and is dropped. The guard requeues the key. Owner B takes it, reads
`contains == false`, and A's detached write commits. B's `add` returns
`Ok(false)` and the step acknowledges a duplicate. The child never ran. That
is silent loss, which is worse than the loud wedge.

### The 2026-12-04 path

The `e_opus` ruling of 2026-12-04 had two parts. First, keep the loud wedge,
document it, and pin it (landed: `9434dda94`, `701160cf7`). Second, the only
shape that heals the eager window without silent loss is a reservation that
carries an owner identity and an expiry, so that a successor can tell a live
reservation from a dead one. That change touches the `IdempotentRepository`
trait, three implementations, and the processor, so it needs at least two
missions. It must not start before a probe defines what each backend
guarantees after a dropped future. The reasoning was not written down. This
ADR records it.

### The 2026-12-08 evidence (mission 676 probe)

The probe classified every operation when the awaiting future is dropped:

| Backend | `contains` | `add` | `remove` | `clear` |
| --- | --- | --- | --- | --- |
| memory | drop-safe | drop-safe | drop-safe | drop-safe |
| redb | detached read | detached write (probed) | detached write (probed) | detached write |
| redis | detached read | detached write | detached write | detached write |

The probe named two failure modes:

1. **False duplicate (window b, eager pre-child `add`).** A reservation that
   commits while its owner dies before the child runs is indistinguishable
   from a processed message. The successor skips it as a duplicate. This
   happens on **every** backend, memory included, because the reservation is
   atomic and complete. Drop-safety does not help.
2. **Deleted successor reservation (window a, recovery `remove`).** On redb
   and Redis a detached `remove` can land after the successor reserved the
   key. A third delivery is then admitted as new while the successor still
   processes the message (false parallelism).

### Further evidence found for this ruling (2026-12-08, by code reading)

The wedge is the visible corner of a wider gap. Three silent-loss paths exist
on `main` today, with no cancellation healing involved. The current state
machine covers none of them:

1. **Eager delivery dropped during the child.** The key is reserved before
   the child runs. A dropped future (route shutdown abort, an outer timeout)
   skips the rollback. No `pending` entry is written. The next delivery reads
   `contains == true` and skips the message.
2. **Redis lost response on the eager `add`.** `add` returns `Err`, the
   exchange fails, and no rollback runs because the step did not see a
   reservation. The write may have landed. The route retry reads
   `contains == true` and skips the message.
3. **Restart after a failed rollback on a persistent backend.** `pending` is
   process-local; the reservation is in redb or Redis. A restart discards
   `pending`. The next delivery reads `contains == true` and skips the
   message. The canonical restart scenario avoids this case by its GIVEN
   clause ("the healthy repository has no reservation"). A wedge whose
   detached `add` committed (window b) has the same result after restart: the
   restart converts a loud wedge into a silent loss.

The root cause is common to all of these and to both probe failure modes. The
repository stores one state, "present". It cannot distinguish "reserved by an
owner that may still run the child" from "processed". The process-local
`pending`/`in_flight` sets try to rebuild that distinction outside the
repository. That rebuild cannot survive a restart, cannot see other
processes, and cannot fence detached writes.

## Options considered

| | (a) Fenced lease on every backend | (b) Drop-class capability, heal drop-safe backends only | (c) Keep the wedge, accept the risk |
| --- | --- | --- | --- |
| Heals window b | yes, every backend | no backend | no |
| Heals window a | yes, every backend | memory only | no |
| Fixes the three further paths | yes | no | no |
| Trait churn | new required operations | one capability method | none |
| Schema | redb new table and migration; Redis value encoding | none | none |
| Per-reservation cost | eager: one extra write (commit); claim record carries token and expiry | none | none |
| Availability on redb/Redis | healed by expiry or in-process takeover | restart only | restart only |
| Migration of existing records | all read as committed | none | none |

Option (b) heals only memory, and a memory restart already clears both the
marker and the repository. Its value is close to zero, and it adds a trait
surface that classifies backends by a property that is not the real dividing
line. Rejected.

Option (c) is not "accept a loud wedge". It accepts the three silent-loss
paths above, and ADR-0099 hazard 1 forbids exactly that. Rejected as a final
state. It stays the interim state until the missions in Migration land.

## Decision

### 1. A reservation is a two-state record owned by a fencing token

The repository stores, per key, one of:

- **Absent.**
- **Claimed** by an owner token, with an expiry instant.
- **Committed.** This is the only state that means "processed".

An owner token is unique per claim attempt across processes (a random
128-bit value; the workspace already depends on `uuid` v4). A token is never
reused.

### 2. Every state transition is conditional on the token

The repository contract gains these operations. The names and Rust
signatures are the spec mission's choice; the semantics below are binding.

- **claim(key, token, ttl)**: atomically, if the key is Absent or Claimed with
  an elapsed expiry, write Claimed(token, now + ttl) and report `Claimed`.
  Otherwise report `Committed` or `HeldBy(other_token)`.
- **take_over(key, old_token, new_token, ttl)**: atomically replace
  Claimed(old_token) with Claimed(new_token). Otherwise report the current
  state. Only an owner that knows `old_token` is abandoned may call it.
- **commit(key, token)**: atomically replace Claimed(token) with Committed.
  Report a lost lease if the record does not hold `token`.
- **release(key, token)**: atomically delete Claimed(token). It is a no-op
  when the record does not hold `token`.
- `contains` reports **Committed only**. `add` stays an unconditional
  insert-if-absent that writes Committed (the lazy path and other callers,
  for example the mail consumer, keep their semantics).

A detached write from a dead owner carries that owner's token. After a
successor claims or takes over, every late `commit`/`release` from the dead
owner fails the token check. A late `claim` from the dead owner either lands
first, so the successor sees a live claim and fails loudly, or lands second
and fails its insert-if-absent condition. No ordering produces a false
duplicate or deletes a successor's claim.

Backend obligations:

- **memory**: the record is an enum under the existing write guard. Expiry
  uses a monotonic clock. Eviction under `max_entries` must not evict a live
  claim before committed records.
- **redb**: a new table (value = encoded state, token, expiry as Unix
  milliseconds). Every operation decides inside one write transaction, so the
  check and the write are atomic even when the task is detached. Expiry uses
  wall-clock time. A backward clock step extends a lease; a forward step
  shortens it.
- **Redis**: Committed stays the value `1` with no TTL, as today. Claimed is a
  distinct value prefix carrying the token, set with `NX PX ttl`, so the
  server expires dead claims natively. `take_over`, `commit` and `release`
  are server-side compare-and-set scripts. The repository checks at start
  that it can run them. When an ACL or the server denies scripts, start fails
  loudly (ADR-0090). It does not fall back to unfenced commands.

### 3. The eager step uses claim and commit

- The step claims with a fresh token. `Committed` is a duplicate skip
  (ADR-0099 decision 6 unchanged). `HeldBy` a live foreign token fails the
  delivery loudly with a reservation-held reason. This failure replaces the
  recovery-in-progress error.
- A child `Completed` or `Stopped` commits. A lost lease at commit keeps the
  exchange `Completed`, because the child ran. The step logs at error level
  and increments one counter (name fixed in the spec).
- A child `Failed` with `remove_on_failure: true` releases. A failed release
  fails the exchange with the child error unchanged (ADR-0099 decision 3).
  The claim stays and heals by Decision 4.
- A child `Failed` with `remove_on_failure: false` commits. This keeps the
  explicit at-most-once contract of ADR-0099 decision 2.
- A claim that returns `Err` (for example a Redis lost response) fails the
  exchange. A claim that landed anyway is Claimed, not Committed, so the
  retry fails loudly until the claim heals. It does not skip.
- The lazy path is unchanged: `contains`, child, `add`.

### 4. Healing: in-process takeover first, expiry as the backstop

- The step keeps a process-local registry of tokens that it issued. A drop
  guard and a failed release mark the token **abandoned**. Marking is a local
  flag write only. The guard performs no repository operation. This is the
  difference from the rejected guard: the successor heals through the fenced
  `take_over`, so a detached write from the dead owner cannot win.
- A delivery that sees `HeldBy(t)` with `t` abandoned in this process calls
  `take_over` and runs the child exactly once.
- A claim abandoned by a crashed process, or by another process, heals when
  its expiry elapses. The next claim succeeds.
- The eager step gains a `reservation_ttl` setting. The spec mission fixes
  its default and bounds. The value must exceed the worst-case child run
  time.

### 5. The process-local `pending`/`in_flight` state machine is deleted

The repository claim is now the single recovery owner, and it is visible
across processes and restarts. The process-local sets duplicate that
mechanism, so ADR-0090 deletes them. The requirement "Dropped delivery leaves
the in-flight marker wedged until restart" is removed. The wedge no longer
exists.

### 6. Loss is never traded for availability

When the step cannot prove that a key was processed, it fails loudly or
re-runs the child. It never skips. A lease that expires while its owner still
runs the child can cause duplicate processing (at-least-once). That is the
accepted failure direction (ADR-0099 decision 5).

### 7. Amendments to ADR-0099

- Decision 3: "the key enters the pending-rollback state" becomes "the claim
  stays and is marked abandoned in this process".
- Decision 4: replaced by Decisions 3 to 5 of this ADR. The single recovery
  owner is the holder of the repository claim. A raced delivery against a
  live claim still fails loudly.
- Decision 5: extended. A Claimed record is never read as a duplicate.

## Consequences

Easier:

- The eager step has no silent-loss path from cancellation, lost responses,
  or restart, on any backend.
- Recovery coordinates across processes that share a Redis repository. The
  process-local state could not do this.
- The wedge disappears. An abandoned claim heals at the next in-process
  delivery, or at expiry.

Harder:

- The `IdempotentRepository` trait gains required operations. Every
  implementation changes: memory, redb, Redis, and three test doubles
  (`camel-api` `StubRepo`, `camel-processor` `MockRepo`, `camel-mail`
  `TestRepo`).
- An eager delivery costs one extra repository write (commit) and, on Redis,
  one script round trip per transition.
- A child that runs longer than `reservation_ttl` can be processed twice.
  Lease renewal is not part of this ADR.
- A Redis deployment that denies scripts cannot host the idempotent
  repository. It fails at start, not at the first message.

## Migration

ADR-0090 applies. There is no compatibility shim and no mixed-version fleet.

- **Existing records are Committed.** Every key in the old redb table and
  every Redis value `1` reads as Committed. A reservation orphaned before the
  migration cannot be told apart from a processed message. It keeps today's
  behaviour. An operator removes it by hand when needed.
- **redb:** on open, the repository copies the old `idempotent_keys` rows into
  the new table as Committed and deletes the old table, in one write
  transaction. The migration is one-way. A downgrade is not supported.
- **Redis:** the Committed encoding does not change. Stop every consumer that
  runs the previous version before the first new-version process starts. An
  old process reads a claim as present (`EXISTS`) and skips the message.
- **Until both missions land,** the loud wedge and its pinned test stay as
  they are. No partial healing ships in between.

Mission order:

1. **Repository contract mission** (camel-api, camel-core memory and redb,
   camel-redis-repo, test doubles). Adds the operations and the migration. A
   shared conformance suite runs against every backend: memory and redb in
   the local lanes, Redis in the docker lane. It proves the fencing claims of
   Decision 2 with handshake gates (late `claim`, late `commit`, late
   `release` after a successor's claim or takeover, in both orderings) and
   proves expiry through an injected clock (memory, redb) or a forced key
   deletion (Redis). No wall-clock sleeps. The processor does not change.
2. **Processor mission** (camel-processor, camel-dsl). Switches the eager step
   to claim and commit, adds the abandoned-token registry, the drop guard,
   and `reservation_ttl`, and deletes `PendingRollbacks`. It must prove the
   three further silent-loss paths and both probe windows red on `main` and
   green after the change. It updates the spec and ADR-0099 as listed in
   Decision 7. It must not start before mission 1 lands.

## What this ADR does not claim

- It does not claim exactly-once. A child that outlives its lease can run
  twice. Side effects that the child started outside the step are not fenced.
- It does not repair reservations orphaned before the migration.
- It does not define lease renewal (heartbeat).
- It does not coordinate an eager step and a lazy step that share one
  composed key. `contains` reports Committed only, and a lazy `add` over a
  live claim reports the key as present.
- It does not make `clear` safe against concurrent claims. `clear` stays an
  operator operation.
- It does not cover a Redis topology that loses acknowledged writes on
  failover. Redis replication is asynchronous, and the fencing token cannot
  restore a write that the new primary never received.
