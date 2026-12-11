# Design: idempotent-repository-contract

Implements mission 1 (repository contract) of ADR-0105. Mission 2
(processor) is out of scope and must not start before this lands.

## Approach

### Trait surface (`camel-api`, `idempotent.rs`)

New types: `ReservationToken` (newtype over `String`; `new()` rejects the
empty token with `CamelError::Config`; `generate()` returns a random
128-bit v4 UUID string per ADR-0105 Decision 1), and outcome enums
`ClaimOutcome`, `TakeOverOutcome`, `CommitOutcome`, `ReleaseOutcome`
(all `#[non_exhaustive]`, carrying `ReservationToken` where a holder must
be named).

Required methods (no defaults — a backend that cannot fence does not
compile):

- `claim(key, token, ttl) -> ClaimOutcome::{Claimed, Committed, HeldBy(token)}`
- `take_over(key, old, new, ttl) -> TakeOverOutcome::{TakenOver, Committed, HeldBy(token), Absent}`
- `commit(key, token) -> CommitOutcome::{Committed, LostLease}`
- `release(key, token) -> ReleaseOutcome::{Released, NotHeld}`

Semantics (ADR-0105 Decision 2): every transition is conditional on the
record carrying the caller's token. An expired claim is treated as
`Absent` by every operation (uniform rule; Redis gets it from server-side
`PX` expiry, memory/redb from their clocks). `contains` reports
`Committed` only. `add` writes `Committed` only into an absent or
expired-claim slot and returns `Ok(false)` over a live claim or a
committed record. `remove`/`clear` keep their unconditional legacy
semantics. TTL validation is shared: `validate_reservation_ttl` rejects
any TTL below 1 ms (`ttl.as_millis() == 0`, subsuming `Duration::ZERO`
and sub-millisecond TTLs that would truncate to a 0 ms `PX` on Redis
and an already-expired Unix-ms stamp on redb) and TTLs whose
millisecond value exceeds `i64::MAX` with `CamelError::Config`, reused
by all implementations and doubles.

### Backends

- **memory** (`camel-core`): `DashMap<String, Entry>` where `Entry` gains
  `state: Committed | Claimed { token, expiry: Instant }`. Clock is
  injected: `new_with_clock(name, max, Arc<dyn Fn() -> Instant>)`, default
  `Instant::now` (precedent: `OffloadRepository::with_clock`). All
  mutating operations run under the existing `write_guard` (no `.await`
  inside). Eviction at cap picks, in order: oldest expired claim, oldest
  committed, oldest live claim — a live claim is never evicted before a
  committed record (ADR-0105 backend obligation).
- **redb** (`camel-core`): new table `idempotent_reservations`
  (`&str -> &[u8]`; encoding: `0` = Committed, `1 || expiry_ms u64 BE ||
  token bytes` = Claimed; malformed values are `Err(CamelError::Io)`).
  Clock injected via `new_with_clock(.., Arc<dyn Fn() -> SystemTime>)`,
  default `SystemTime::now`; expiry stored as Unix milliseconds
  (pre-epoch reads saturate to 0). Every operation decides inside one
  write transaction, so detached writes stay atomic. Migration on open,
  in the same single write transaction that creates the new table: if
  `list_tables` shows `idempotent_keys`, copy every row into the new
  table as `Committed` (never overwriting an existing new-table row) and
  `delete_table` the old one. One-way; no downgrade path.
- **redis** (`camel-redis-repo`): `Committed` stays value `1` with no TTL
  (unchanged). `Claimed` is `claimed:{token}` set with `NX PX ttl`.
  `claim`/`take_over`/`commit`/`release` are single-attempt `EVAL`
  compare-and-set scripts (one round trip, atomic server-side) over the
  existing `RepoCommandExecutor` seam. They are never re-issued: a
  transient error surfaces as `Err` and refreshes the connection for the
  next call, mirroring `add`'s Contract C1 rule (a re-issued `commit`
  would misreport its own success as `LostLease`). `contains` becomes
  `GET`: `1` → true, `claimed:` prefix or nil → false, any other value →
  `Err(Io)`. `connect()` probes script capability (`EVAL return 1`)
  after connecting and fails startup loudly when scripts are denied —
  no unfenced fallback (ADR-0105 Decision 2, ADR-0090).

### Doubles and conformance

`StubRepo` (camel-api tests), `MockRepo` (camel-processor tests),
`TestRepo` (camel-mail tests) become small stateful fenced maps
(committed + claimed-with-token, no expiry; TTL validated then ignored,
documented as test-only). Only test code changes in `camel-processor`;
`camel-dsl` is untouched. The shared suite lives in `camel-core`
behind the existing `test-support` feature
(`idempotent/conformance.rs`): a function taking
`Arc<dyn IdempotentRepository>` plus an `expire_claim(key)` future
(memory/redb: advance the injected clock past the TTL; Redis: forced
`remove`). It proves both orderings (late claim, late commit, late
release after takeover; ops after commit) and a concurrent-claim case
(exactly one winner). Per-backend atomicity is one critical section per
operation, so sequential both-orderings cases plus the concurrent case
cover every observable interleaving; no sleeps anywhere. Memory/redb
run it in `camel-core` lanes; Redis runs it in
`camel-test/tests/redis_repositories_test.rs` (existing docker lane row).

## Affected crates

- `camel-api`: trait operations, token/outcome types, TTL validation, stub.
- `camel-core`: memory + redb backends, migration, conformance suite.
- `camel-redis-repo`: scripts, `contains`, connect-time capability check.
- `camel-processor`, `camel-mail`: test doubles only.
- `camel-test`: Redis conformance lane test.

## Architecture boundaries

Runtime/data plane only: `camel-api` (contract) and `camel-core`
(components) gain the state model; `camel-redis-repo` (services) keeps
the encoding inside its transport seam. No DSL, processor, or component
production code changes; mission 2 consumes this contract.

## Alternatives considered

- Default trait methods built on `contains`/`add`/`remove`: rejected by
  the mission order and ADR-0105 — read-modify-write defaults cannot
  fence against detached writes and would let a backend opt out.
- Client-side `GET`-then-write for Redis CAS: rejected; the ADR mandates
  server-side scripts because only they are atomic.
- Plain bool returns (`commit -> bool`): rejected; named outcome
  enums keep `Committed`/`HeldBy`/`Absent` distinguishable for mission 2
  without an extra read.
- Expired claim still visible to `take_over`: rejected; the uniform
  "expired = Absent" rule matches Redis server expiry exactly.
