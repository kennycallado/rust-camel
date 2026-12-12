# Design: shared-fenced-double

## Home decision: `camel-api` under its own new `test-support` feature

The ticket's suggestion (`camel-component-api` `test_support`) **does not
hold**, for one decisive reason verified against `main`:

- `camel-api`'s `[dev-dependencies]` today are only criterion, tempfile,
  tokio (`crates/camel-api/Cargo.toml:54-58`). There is no dev-dep edge from
  camel-api to camel-component-api.
- `camel-component-api` normal-depends on `camel-api`
  (`crates/components/camel-component-api/Cargo.toml:16`). Adding
  `camel-api --dev--> camel-component-api` closes a publish-order SCC, which
  ADR-0055 forbids and `lint-publish-cycles` fails closed on
  (`scripts/xtask/src/main.rs:6210-6214`, `check_no_publish_cycles`).
- The order's first reachability requirement — the double must be usable
  from camel-api's own unit tests (the `StubRepo` site) — is therefore
  unachievable with a camel-component-api home.
- The drift-guard import (camel-component-api `--dev-->` camel-core, which
  normal-depends on camel-component-api) would close a second SCC for the
  same reason.

**camel-api home instead**: camel-api is the publish-order bottom; every
consumer already holds a downward normal edge to it. The double rides
feature activation on those existing edges — exactly the pattern ADR-0055
records as non-cyclic ("test-support feature dev-deps … never reach back to
the holder"):

| Consumer | Activation edge | Cycle risk |
|---|---|---|
| `camel-api` unit tests | in-crate `#[cfg(test)]` — no edge | none |
| `camel-core` | `[dev-dependencies] camel-api = { workspace = true, features = ["test-support"] }` (normal dep already at `camel-core/Cargo.toml:17`) | none — downward weak edge |
| `camel-processor` | same (normal dep at `:16`) | none |
| `camel-mail` (package `camel-component-mail`) | same (normal dep) | none |
| `camel-test` | same (normal dep at `:16`) | none; leaf sink per ADR-0055 |

Feature `test-support = ["tokio/macros"]` (the moved M1 suite uses
`tokio::join!` in case 14; camel-api's tokio dep is
`["io-util", "rt", "sync", "time"]` at `Cargo.toml:26`), `default` unchanged
(off). When the feature is disabled this adds nothing; when enabled it
activates a feature of an existing dependency — no new dependency, no new
edge. No production dependency grows; no `[dependencies]` section changes
anywhere.

## Crate layout

- `crates/camel-api/src/test_support.rs` — module root,
  `#[cfg(any(test, feature = "test-support"))] pub mod test_support;` in
  lib.rs (same pattern as camel-component-api's test_support). It re-exports
  `FencedMapRepository`, `ExpireClaim`, and
  `run_idempotent_reservation_conformance`, so consumer imports read
  `camel_api::test_support::{...}`.
- `test_support/fenced_map.rs` — the double.
- `test_support/conformance.rs` — `run_idempotent_reservation_conformance`,
  `ExpireClaim`, and the 15 case functions **moved verbatim** from
  `crates/camel-core/src/idempotent/conformance.rs` (only the `use` block
  and module docs change). A module doc records the move and the drift-guard
  obligation.
- `crates/camel-core/src/idempotent/conformance.rs` keeps ONLY its bottom
  `mod tests` (memory + redb cases), now importing the runner from
  `camel_api::test_support`; `mod.rs` gates it as a PRIVATE module
  (`#[cfg(test)] mod conformance;`) so camel-core does not export an empty
  public shell once the runner moves — the
  `cargo test -p camel-core --lib --features test-support` lane keeps
  running both backend cases. `crates/camel-test/tests/redis_repositories_test.rs`
  swaps its two import lines (`:55-56`) to `camel_api::test_support` and
  updates its two stale doc-comment references (`:16`, `:470`).

Assertions in the moved suite: byte-identical. Reviewer checks the case
bodies did not change, only their module path.

## The double: `FencedMapRepository`

State: `Mutex<HashMap<String, Entry>>` (`std::sync::Mutex`,
`unwrap_or_else(PoisonError::into_inner)`), `Entry = Committed |
Claimed { token: String, expires_at: Instant }`. Clock:
`Arc<dyn Fn() -> Instant + Send + Sync>`.

Surface:

- `new(name: &str)` — thin wrapper: `new_with_clock(name, Arc::new(Instant::now))`
- `new_with_clock(name, now)` — injected clock (M1 expiry pattern)
- `expire_claim(&self, key)` — sets the key's live-claim deadline to
  `(self.clock)()`, i.e. "already expired" **under any clock** (frozen,
  virtual, or real; no `Instant::now()` arithmetic, no `checked_sub`
  underflow). Per-key forced expiry, the Redis-conformance pattern.
- `name()` returns the constructor name (so `new("stub")` keeps camel-api's
  `stub_is_object_safe` assertion).
- `impl IdempotentRepository` — contract exactly as
  `openspec/specs/idempotent/spec.md` and the M1 suite define it:
  `validate_reservation_ttl` first; deadline `clock().checked_add(ttl)` with
  overflow mapped to `Err(CamelError::Config)` (mirrors
  `memory_repository.rs:165-171`); `claim` wins on Absent or expired
  (`clock() >= expires_at`), `HeldBy(holder)` on a live foreign claim,
  `Committed` on a committed record; `take_over` moves the token and renews
  the deadline only for the live holder; `commit`/`release` fenced by exact
  token match; `contains` true only for `Committed`; `add` inserts only over
  Absent/expired; expired claim reads as Absent in every operation.

Expiry-ignoring sites need no mode switch: `new()` gives a real clock and a
60 s TTL, so claims outlive any test run — observationally identical to
today's `StubRepo`/`TestRepo` that ignore expiry.

## Migrations (what moves, what stays)

1. **camel-api** — delete `StubRepo`/`StubState`; the four `stub_*` tests use
   `FencedMapRepository::new("stub")` directly (in-crate, no manifest
   change). Assertions unchanged.
2. **camel-mail** (`camel-component-mail`) — `TestRepo` becomes a thin
   wrapper over `inner: FencedMapRepository` keeping ONLY its extras:
   `fail_contains`, `fail_add`, `adds` log (push before delegation,
   unchanged). Fenced ops and `remove`/`clear` delegate. `TestState` dies.
   The one state-surgery site (`polling/tests.rs:213`
   `seen.insert(k, Committed)`) becomes the contract operation
   `repo.add(k).await` (that test never reads `added()`). Imports in
   `polling/tests.rs` updated; assertions unchanged.
3. **camel-processor** — `MockRepo` keeps ALL injections and observation
   (fail arms, `force_add_duplicate`, `claim_lost_response_armed`,
   `release_failure_armed`, `commit_lost_lease_armed`, `forced_committed`,
   `ops`/`keyed_ops`/`ttl_ops` logs, `reservation_gate`/`take_over_gate`
   detached-write gates). It holds `Arc<FencedMapRepository>` (required by
   the detached gates' `'static` `tokio::spawn`). Each trait method keeps
   its existing early-return ORDER verbatim — `validate_reservation_ttl`
   before injection checks, exactly as today — then delegates to `inner`
   where the body was the pure state machine. Armed-claim delegates then
   maps the outcome to `Err` (same observable: state landed, caller told
   Err). `expire_claim` delegates to `inner.expire_claim`. `MockState` dies;
   the tokio `Mutex` map is replaced by the double's std `Mutex` (the
   detached-gate write moves the mutation, not a lock hold, into the spawned
   task; observable interleavings unchanged). `MockRepo::pre_add` and
   `MockRepo::contains_key` (`idempotent_consumer_tests.rs:309-318`) are
   test-side state helpers, not trait methods: they delegate directly to
   `inner` and keep bypassing the op logs and failure arms, exactly as
   today.

## Contract drift guard

`test_support/conformance.rs` gains `#[cfg(test)]` tests that run the moved
suite against `FencedMapRepository` — an **in-crate import, zero copies**
(the strongest form of "documented import": the case list and the double
live in the same module tree, so the next contract change fails inside
camel-api). The guard adapts the double's per-key `expire_claim` into the
suite's `ExpireClaim`. camel-core's memory/redb cases and camel-test's Redis
case continue to run the same suite through the moved import path, so
backend drift protection is unchanged. Runs in `cargo test -p camel-api`.

## Architectural boundaries

All new/changed code sits behind `test-support` features or `#[cfg(test)]`;
Runtime/DSL/Components boundaries untouched; hexagonal lint suite stays
green. `lint-component-deps` unaffected (no `camel_core::` outside test
scopes; camel-api does not gain dependencies). `lint-publish-cycles`
unaffected (features create no edges; every new dev edge points downward to
camel-api).
