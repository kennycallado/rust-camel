# Proposal: idempotent-eager-claim-commit

## Why

ADR-0105 (bd `rc-youft`, mission 2 of the Migration section) proves three
silent-loss paths in the eager `idempotent_consumer` step that the current
process-local `pending`/`in_flight` state machine cannot cover, plus the two
probe windows from mission 676:

1. **Eager delivery dropped during the child** (bd `rc-4tfro`): the eager
   reservation is already written, the rollback never runs because the future
   is gone, and the next delivery skips the message as a duplicate. The child
   may not have completed — silent loss.
2. **Lost response on the eager reservation write** (bd `rc-svsdw`): the step
   reports `Err`, the write may have landed server-side, and the retry skips
   the message as a duplicate — silent loss.
3. **Restart after a failed rollback on a persistent backend** (bd `rc-1lgfm`):
   `pending` is process-local, the reservation is persistent, and a restart
   turns the loud wedge into a silent skip.

The root cause (ADR-0105): the repository stores one state "present" and
cannot distinguish "reserved by an owner that may still run the child" from
"processed". Mission 1 (repository contract, landed `6cec67565`) gave every
backend the fenced two-state record — `claim`/`take_over`/`commit`/`release`
with owner tokens and expiry. This mission switches the processor to it.

## What Changes

- **Eager step becomes claim then commit** (camel-processor): `claim(key,
  token, ttl)` before the child; `commit(key, token)` after `Completed`/
  `Stopped`; `release` on `Failed` with `remove_on_failure: true`; `commit`
  on `Failed` with `remove_on_failure: false`. `Committed` answers are
  duplicate skips; `HeldBy` a live token fails the delivery loudly with a
  reservation-held reason (raced deliveries still fail loudly — ADR-0105
  Decision 3, ADR-0099 Decision 4 as amended). A `claim` that returns `Err`
  fails the delivery and never heals into a silent skip.
- **Abandoned-token registry** (camel-processor): a bounded, process-local,
  clone-shared registry of issued tokens. Exactly two marking triggers
  (ADR-0105 Decision 4): the drop guard, and a failed `release`. A delivery
  that sees `HeldBy(t)` with `t` abandoned takes the claim over with
  `take_over` and runs the child exactly once. Expiry heals crashed and
  foreign-process claims. The registry bound and its safe overflow direction
  are fixed in design.md.
- **Drop guard** (camel-processor): a future dropped between token
  generation and the step's terminal resolution marks its token abandoned —
  it never commits, never releases, never deletes a successor's claim, and
  performs no repository operation at all.
- **`reservation_ttl` knob** (camel-dsl, camel-processor; mechanical field on
  the existing `BuilderStep::IdempotentConsumer` variant in camel-core):
  duration string on the step, validated at route compile like the sibling
  knobs, default 300 s, bounds 1 s–24 h, threaded to every `claim`/
  `take_over` the step performs.
- **Delete `PendingRollbacks`** (camel-processor): the `pending`/`in_flight`
  sets, the recovery-owner critical section, the recovery removal retry, and
  every test that exists only to pin them. Assertions that pin surviving
  behaviour move to the new shape (inventory in design.md).
- **Spec**: `eip-idempotency` gains the claim/commit lifecycle, the
  abandoned-token recovery, the drop guard and the `reservation_ttl` knob,
  with a scenario for each red case (`rc-4tfro`, `rc-svsdw`, `rc-1lgfm`,
  both probe windows). The requirement "Dropped delivery leaves the in-flight
  marker wedged until restart" is removed as ADR-0105 Decision 5 directs.
  Scenarios not tied to the deleted machine stay byte-identical; the few
  that name the deleted machine are rewritten with their assertions preserved
  (each listed in design.md).
- **ADR-0099 amendment** (one file, exactly Decision 7's wording): Decision 3
  sentence swap, Decision 4 replaced by ADR-0105 Decisions 3–5, Decision 5
  extended.
- **Docs**: the idempotent-consumer page gets the new lifecycle in one
  paragraph plus the child-longer-than-TTL caveat; the per-crate CONTEXT.md
  rows and the CONTEXT-MAP glossary line that describe the deleted
  pending-rollback machine are updated to the new vocabulary.

Red on `main` first: each of the three bd cases and both probe windows gets a
test that fails on the unmodified tree with the recorded failure text, then
passes after.

### Explicitly excluded

- No repository-contract change; no `camel-api` change; no backend (memory,
  redb, Redis) change; no Redis encoding change. The only camel-core edits
  are the mechanical `reservation_ttl` field on the existing
  `BuilderStep::IdempotentConsumer` variant and its compiler mapping — the
  exact path the `on_missing_key` and `namespace` knobs took (bd `rc-xmqo2`
  precedent); camel-core behaviour is otherwise untouched.
- No lease renewal, no compatibility shim, no mixed-version mode (ADR-0090).
- The lazy path, the missing-key policy, and the namespace rule are
  unchanged.

## Acceptance criteria

- `rc-4tfro`, `rc-svsdw`, `rc-1lgfm` and both probe windows: red on the
  unmodified tree (recorded failure text), green after.
- The M1 repository conformance stays green
  (`cargo test -p camel-core --lib --features test-support`).
- `PendingRollbacks` and its rollback path are gone; every deleted test that
  pinned surviving behaviour has a replacement in the new shape.
- The registry is bounded with a safe overflow direction (loud failure until
  expiry, never a skip).
- `openspec validate idempotent-eager-claim-commit --type change` passes;
  the order's gate table is green and recorded.

## Risk budget

- In bounds: the eager step's repository operation sequence changes (claim/
  commit/release replace contains/add/remove on the eager path); new counter
  `camel.idempotent.commit_lost_leases`; new load-time rejection for invalid
  `reservation_ttl`.
- Out of bounds: silent skips on `HeldBy`/`Committed`; a drop guard that
  commits, releases, or deletes a successor's claim; an unbounded registry;
  relaxing a red-case assertion to make it pass; touching the repository
  contract, `camel-api`, the backends, `.opencode/*`, `.github/*`,
  `flake.nix`, or any ADR other than the ADR-0099 amendment.
