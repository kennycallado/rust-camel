# idempotent Specification

## Purpose
TBD - created by archiving change idempotent-repository-contract. Update Purpose after archive.
## Requirements
### Requirement: Reservation state model and contains semantics

Every `IdempotentRepository` backend SHALL store, per key, one of
`Absent`, `Claimed(token, expiry)`, or `Committed`. `contains` SHALL
report `true` only for `Committed`; a live or expired claim SHALL report
`Ok(false)`. A backend failure SHALL surface as `Err` (Contract C1),
never as `Ok(false)`. An owner token SHALL be carried by the
`ReservationToken` type; constructing one from an empty string SHALL
fail with `CamelError::Config`, and `ReservationToken::generate()` SHALL
return a distinct random 128-bit token per call. No backend SHALL be
able to implement the trait without the fenced operations: `claim`,
`take_over`, `commit`, and `release` SHALL be required trait methods
with no default implementations.

#### Scenario: contains reports committed only

- **GIVEN** a key claimed by token A and a key committed by `add`
- **WHEN** `contains` is called on both keys
- **THEN** the claimed key returns `Ok(false)` and the committed key returns `Ok(true)`

#### Scenario: empty token rejected, generated tokens differ

- **GIVEN** the token constructor and generator
- **WHEN** a token is built from `""`, and `generate()` is called twice
- **THEN** construction returns `Err(CamelError::Config(..))` and the two generated tokens are non-empty and unequal

### Requirement: Fenced claim and take_over

`claim(key, token, ttl)` SHALL atomically write `Claimed(token, now+ttl)`
and report `Claimed` only when the key is `Absent` or its claim expiry
has elapsed; over `Committed` it SHALL report `Committed`; over a live
claim it SHALL report `HeldBy(holder_token)` and change nothing.
`take_over(key, old_token, new_token, ttl)` SHALL atomically replace
`Claimed(old_token)` with `Claimed(new_token, now+ttl)` and report
`TakenOver` only when the record currently carries `old_token` and has
not expired; otherwise it SHALL report the current state (`Absent`,
`Committed`, or `HeldBy(holder_token)`) and change nothing.

#### Scenario: claim on absent key succeeds, second claim is held

- **GIVEN** an absent key
- **WHEN** `claim` runs with token A, then with token B
- **THEN** the first reports `Claimed` and the second reports `HeldBy(A)` with the record unchanged

#### Scenario: claim over committed reports committed

- **GIVEN** a committed key
- **WHEN** `claim` runs with any token
- **THEN** it reports `Committed` and `contains` still returns `Ok(true)`

#### Scenario: late claim after takeover fails in both orderings

- **GIVEN** token A claimed the key, then token B took over from A
- **WHEN** A retries `claim` with its token
- **THEN** it reports `HeldBy(B)` — the successor's claim survives A's late write

#### Scenario: take_over requires the current token

- **GIVEN** token A holds a live claim
- **WHEN** `take_over` runs with a wrong old token, then with A as old token and B as new token
- **THEN** the wrong-token call reports `HeldBy(A)` and changes nothing; the A-to-B call reports `TakenOver`

#### Scenario: take_over on absent and committed keys reports state

- **GIVEN** one absent key and one committed key
- **WHEN** `take_over` runs on each
- **THEN** the absent key reports `Absent` and the committed key reports `Committed`, and neither record changes

### Requirement: Fenced commit and release

`commit(key, token)` SHALL atomically replace `Claimed(token)` with
`Committed` and report `Committed` only when the record carries
`token`; in every other state it SHALL report `LostLease` and change
nothing. `release(key, token)` SHALL atomically delete `Claimed(token)`
and report `Released` only when the record carries `token`; otherwise
it SHALL report `NotHeld`, succeed, and change nothing — in particular
it SHALL never delete a `Committed` record or another owner's claim.

#### Scenario: owner commit marks the key processed

- **GIVEN** token A holds a live claim
- **WHEN** `commit` runs with A
- **THEN** it reports `Committed` and `contains` returns `Ok(true)`

#### Scenario: late commit from a dead owner is a lost lease

- **GIVEN** token A claimed, then B took over A's claim
- **WHEN** A's late `commit` runs, in this order, and conversely B commits first and A's `commit` runs second
- **THEN** in both orderings A's commit reports `LostLease`, never creates a false duplicate, and B's commit reports `Committed`

#### Scenario: late release cannot delete a successor's claim

- **GIVEN** token A claimed, then B took over A's claim
- **WHEN** A's late `release` runs, then B commits
- **THEN** the release reports `NotHeld`, the claim survives, and B's commit reports `Committed`

#### Scenario: release never deletes a committed record

- **GIVEN** a committed key
- **WHEN** `release` runs with any token
- **THEN** it reports `NotHeld` and `contains` still returns `Ok(true)`

#### Scenario: release by the owner frees the key

- **GIVEN** token A holds a live claim
- **WHEN** `release` runs with A, then `claim` runs with token B
- **THEN** the release reports `Released` and B's claim reports `Claimed`

### Requirement: Legacy operations against claims

`add` SHALL keep its insert-if-absent contract and SHALL write
`Committed`: it returns `Ok(true)` only when the key was `Absent` or
held an expired claim, and `Ok(false)` over a live claim or a committed
record, changing nothing in those cases. `remove` SHALL delete any
state unconditionally and succeed when the key is absent. `clear` SHALL
remove every record including claims. Memory eviction at
`max_entries` SHALL NOT evict a live claim before any committed record:
victims are chosen oldest-expired-claim first, then oldest committed,
then oldest live claim.

#### Scenario: add over a live claim reports present and preserves the claim

- **GIVEN** token A holds a live claim
- **WHEN** `add` runs on the key, then A commits
- **THEN** `add` returns `Ok(false)`, and A's commit still reports `Committed`

#### Scenario: add over an expired claim inserts committed

- **GIVEN** token A holds a claim whose expiry has elapsed
- **WHEN** `add` runs on the key
- **THEN** it returns `Ok(true)` and `contains` returns `Ok(true)`

#### Scenario: remove deletes claims and clear deletes everything

- **GIVEN** one claimed key, one committed key
- **WHEN** `remove` runs on the claimed key and `clear` runs
- **THEN** the claimed key is gone after `remove`, and the committed key is gone after `clear`

#### Scenario: eviction prefers committed records over live claims

- **GIVEN** a memory repository at capacity holding one committed record (oldest) and one live claim (newer)
- **WHEN** a new key is added
- **THEN** the committed record is evicted, the live claim survives, and the new key is present

### Requirement: Expiry and TTL validation

`claim` and `take_over` SHALL reject any TTL below 1 ms
(`ttl.as_millis() == 0`, including `Duration::ZERO` and sub-millisecond
TTLs) and any TTL whose millisecond value exceeds `i64::MAX` with
`Err(CamelError::Config(..))` naming the TTL, changing no state. An expired claim SHALL be treated as
`Absent` by every operation: `claim` may replace it, `commit` by its
old owner reports `LostLease`, `release` reports `NotHeld`, and
`take_over` naming its token reports `Absent`. Memory expiry SHALL use
an injected monotonic clock and redb expiry an injected wall clock, so
tests advance time without sleeping; Redis expiry is enforced by the
server.

#### Scenario: zero and overflowing TTLs are rejected

- **GIVEN** an absent key
- **WHEN** `claim` runs with `Duration::ZERO`, then with a sub-millisecond TTL (`Duration::from_micros(500)`), then with a TTL above `i64::MAX` milliseconds
- **THEN** all three return `Err(CamelError::Config(..))` naming the TTL and the key remains absent

#### Scenario: expired claim heals through the injected clock

- **GIVEN** token A claimed with a short TTL on memory or redb and the
  injected clock advanced past the expiry
- **WHEN** A's `commit` runs, then B `claim`s
- **THEN** A's commit reports `LostLease` and B's claim reports `Claimed`

### Requirement: Redb one-way migration

On open, the redb repository SHALL, in one write transaction, copy every
row of the legacy `idempotent_keys` table into the new
`idempotent_reservations` table as `Committed` and delete the legacy
table. The migration SHALL be one-way: there is no downgrade path and
no compatibility shim. Reopening an already-migrated database SHALL be
a no-op that preserves all records. Every redb operation SHALL decide
and write inside a single write transaction, so a detached write
carries its token check with it.

#### Scenario: legacy rows read as committed after migration

- **GIVEN** a redb file holding legacy `idempotent_keys` rows written by the previous version
- **WHEN** the repository opens it
- **THEN** `contains` returns `Ok(true)` for each migrated key, `claim` reports `Committed`, and `release` reports `NotHeld` without deleting the record

#### Scenario: migration is atomic, one-way, and idempotent

- **GIVEN** a legacy redb file migrated once and reopened
- **WHEN** the tables are listed and migrated keys are re-read
- **THEN** `idempotent_keys` no longer exists, `idempotent_reservations` holds the keys as `Committed`, and a second open preserves them unchanged

### Requirement: Redis fenced implementation

The Redis repository SHALL keep the `Committed` encoding unchanged
(value `1`, no TTL). A claim SHALL be stored as `claimed:{token}` with
a `PX` TTL. `claim`, `take_over`, `commit`, and `release` SHALL be
server-side compare-and-set scripts issued exactly once per call: a
transient failure SHALL surface as `Err` (never re-issued, per Contract
C1) and refresh the connection for the next call. `contains` SHALL
`GET` the value: `1` reports `true`, a `claimed:` value or a missing
key reports `false`, and any other value reports `Err(CamelError::Io)`.
`connect` SHALL verify script capability at start and SHALL fail
loudly when the server or ACL denies scripts; there SHALL be no
unfenced fallback.

#### Scenario: committed encoding is unchanged

- **GIVEN** a Redis repository after `add` and after a claim-then-commit
- **WHEN** the raw values are read
- **THEN** both values are exactly `1` with no TTL, readable by the previous version

#### Scenario: script denial fails startup

- **GIVEN** a Redis server whose ACL denies `EVAL`
- **WHEN** the repository connects
- **THEN** connection fails with an error naming the script capability check, and no repository is yielded

#### Scenario: transient script failure is never re-issued

- **GIVEN** a Redis repository whose executor loses the response to a `commit` script
- **WHEN** `commit` is awaited
- **THEN** it returns `Err`, the script was issued exactly once, and the next call uses a refreshed connection

### Requirement: Shared conformance suite

One conformance suite over the `IdempotentRepository` trait object
SHALL run against every backend: memory and redb in local lanes, Redis
in the docker lane. It SHALL prove both orderings — a dead owner's late
`claim`, `commit`, and `release` after a successor's claim or takeover
never create a false duplicate, never delete the successor's claim,
and never disturb a committed record — plus concurrent claims yielding
exactly one winner. Expiry SHALL be proven through the injected clock
(memory, redb) or forced key deletion (Redis). No conformance case
SHALL use a wall-clock sleep.

#### Scenario: suite passes on memory and redb locally

- **GIVEN** the conformance suite wired to the memory and redb repositories with injected clocks
- **WHEN** the local test lanes run
- **THEN** every case passes, including both fencing orderings and clock-advanced expiry, with no sleeps

#### Scenario: suite passes on Redis in the docker lane

- **GIVEN** the conformance suite wired to a live Redis repository with forced-deletion expiry
- **WHEN** the docker lane `redis_repositories_test` runs in CI
- **THEN** every case passes against the script-fenced implementation

