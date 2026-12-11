# Proposal: idempotent-repository-contract

## Why

ADR-0105 (accepted 2026-12-08) replaces the one-state "present" reservation
with a fenced model: `Absent | Claimed(token, expiry) | Committed`. Today
`IdempotentRepository::contains`/`add` cannot distinguish "claimed by a live
owner" from "processed", so a detached write from a dead owner can create a
false duplicate or delete a successor's claim (probe `rc-bp4l6`). Mission 1
of the ADR Migration is the repository contract only; the processor change
is mission 2 (`rc-6p4di`, after this lands). bd: `rc-6p4di`.

## What Changes

- `camel-api`: `IdempotentRepository` gains required `claim`, `take_over`,
  `commit`, `release` operations with token-fenced semantics (ADR-0105
  Decision 2). No default methods — a backend that cannot fence does not
  compile. `contains` reports `Committed` only. New `ReservationToken` type
  and claim/commit/take-over/release outcome types.
- `camel-core`: memory backend gains claimed state with an injected
  monotonic clock and claim-safe eviction priority; redb gains a new
  reservation table and a one-way, one-transaction migration of
  `idempotent_keys` rows to `Committed` on open.
- `camel-redis-repo`: fenced operations as server-side compare-and-set
  Lua scripts over the unchanged `Committed` encoding (`1`, no TTL);
  claims carry a `claimed:` prefix with `PX` expiry; script capability is
  verified at connect and fails startup loudly when denied.
- Test doubles (`camel-api` stub, `camel-processor` `MockRepo`,
  `camel-mail` `TestRepo`): conform to the fenced contract. Test-only
  edits in `camel-processor`/`camel-dsl` — no production behavior change.
- One shared conformance suite (in `camel-core` test-support) run against
  memory and redb locally and Redis in the existing docker lane
  (`camel-test` `redis_repositories_test`).

Excluded: the eager processor step, abandoned-token registry, drop guard,
`reservation_ttl`, `PendingRollbacks` deletion (mission 2); any Redis
`Committed` encoding change; compatibility shims (ADR-0090).

## Acceptance criteria

- Every backend and double compiles only with real fenced implementations;
  the conformance suite passes on memory and redb locally, and on Redis in
  the docker lane (CI-owned if Docker is unavailable here).
- Fencing is proven in both orderings (late claim/commit/release after a
  successor's claim or takeover); expiry uses injected clocks / forced
  deletion; no wall-clock sleeps.
- Old redb rows read as `Committed` after migration; the migration is one
  write transaction and the old table is gone.
- `openspec validate`, the mission gate list, and `gates-local.sh` pass
  (or are recorded with pre-existing-failure exemptions).

## Risk budget

Acceptable: trait churn breaking downstream implementors (intended —
loud compile failure beats silent unfenced fallback); one extra write per
eager delivery arrives only in mission 2. Not acceptable: a default method
that lets a backend skip fencing, a Redis encoding change for `Committed`,
a migration that reads old rows as anything but `Committed`, or touching
production code in `camel-processor`/`camel-dsl`.
