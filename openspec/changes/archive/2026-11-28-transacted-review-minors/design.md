# Design: transacted-review-minors

Single-phase change: no delivery phases, `tasks.md` has no `## Phase N`
headings.

## Evidence and current state

All three findings come from the mission-626 holistic review of bd `rc-ggo3d`
and are recorded in `rc-ncnix`. They were re-read on the worktree at
`737a4ab8c` before planning; the line numbers below are from that base.

## Finding 1 — double inventory and parameterisation

The transacted area has five `TransactionSession` implementations in
camel-core tests. Only two session/manager pairs are near-identical:

| Suite | Doubles | Behaviour | Disposition |
|---|---|---|---|
| `lifecycle/adapters/route_controller_tests.rs:6812/6854` | `BlockSessionDouble` + `BlockManagerDouble` | Active; `rollback_only` is a live `AtomicBool`; commit → Committed; rollback → RolledBack; manager pins one session Arc, datasource "pg", 5 s deadline | fold |
| `lifecycle/application/commands_tests.rs:1320/1356` | `PinSession` + `PinManager` | Active; `set_rollback_only` is a no-op, `is_rollback_only` is always `false`; same commit/rollback; manager identical to `BlockManagerDouble` | fold |
| `lifecycle/adapters/join_scope_baked.rs:356` | `StubTxSession` | Same fixed Active/committed shape, no manager | leave (not named by the finding) |
| `transacted_segment.rs:616` | `FakeSession` | Scripted state, commit/rollback results, commit gate, call recording | leave (distinct script) |
| `transacted_segment.rs:1807` | `LeaseSession` | Stateful checkout, asserts body-dropped before rollback, lease counting | leave (distinct script) |

`StubTxSession` is byte-identical in behaviour to `PinSession`, but the
finding names the two camel-core pairs and this mission is internal tidying
with no scope creep. It is recorded here so the inventory is complete; a
future change may fold it if it wants a fourth caller.

**Parameterisation decision.** The only call-site-specific knob in the folded
pairs is the rollback flag:

- `BlockSessionDouble` stores it (`AtomicBool`); `PinSession` ignores writes
  and reports `false`.
- A settable `AtomicBool` that is never written is observationally identical
  to `PinSession`: the commands test never calls `set_rollback_only` (the
  block finalizes through the commit path), so `is_rollback_only` stays
  `false` there.
- Therefore one struct with the live flag is a strict superset, not a
  behaviour compromise. No `bool` constructor knob is needed; the flag is
  set only through the trait.

Datasource is the same hardcoded "pg" in both pairs. The session takes it as
a constructor parameter (the shared double lives in a common module, so a
hardcoded datasource would be a hidden constraint; `FakeTransactionManager`
already parameterises its datasource the same way). The manager is built FROM
the session — `FixedSessionManager::new(session)` copies
`session.datasource()` — so a session/manager datasource mismatch is not
constructible.

**Placement.** `crate::test_support` is the `#[cfg(test)] pub(crate) mod`
inside `crates/camel-core/src/registry.rs`, re-exported at
`crates/camel-core/src/lib.rs:81`. Both call sites are `#[cfg(test)]` modules
in the same crate, so they reach it as `crate::test_support::…`.

**Existing double is not modified.** `FakeTransactionManager::open_session`
panics by design (the dark registry/walk slice never opens a session). The new
manager is a separate type, so that deliberate panic and its suites' contract
stay untouched.

**Names.** `FakeTransactionSession` and `FixedSessionManager`. The latter's
doc states the assertion it exists for: it always opens the same Arc, so
`Arc::ptr_eq` is meaningful at the call site.

## Finding 2 — `&mut ***slot`

`begin_locked` receives `slot: &mut MutexGuard<'_, Box<dyn TxIo>>`. The
deref chain is:

```
slot        : &mut MutexGuard<'_, Box<dyn TxIo>>
*slot       : MutexGuard<'_, Box<dyn TxIo>>        (reference layer)
**slot      : Box<dyn TxIo>                        (guard deref)
***slot     : dyn TxIo                             (box deref)
&mut ***slot: &mut dyn TxIo                        (run_statement parameter)
```

`commit_inner` and `detach_slot` hold the guard by value, so they use
`&mut **slot`; `begin_locked` has one extra reference layer. The star count
is correct, not accidental. The fix is a typed local:

```rust
let io: &mut dyn TxIo = &mut ***slot;
match run_statement(io, SQL_BEGIN, deadline, self.timer.as_ref()).await {
```

The type annotation is the point of the change: the target type is visible,
and the deref chain is confined to one line whose meaning is stated. No
signature change, no timing change, no phase-machine change.

## Finding 3 — joined-batch lend-before-validate asymmetry

Current order in the joined branch (`producer.rs:1142–1153`):

1. `session.lend()` — admission (`try_lock` → `Busy`; rollback_only →
   `SessionAborted`; begin phase machine; `TxIo::lend` check) and hands out
   `LendGuard`.
2. `execute_batch_borrowed` validates the body: JSON type (`:797`), array
   shape (`:807`), one array per item (`:822`), template parse (`:815`).
3. A caught validation error reaches `guard.acknowledge(false)`; the guard's
   `Drop` marks the session `rollback_only` (`session.rs:1007`).

The single-statement branch resolves the query (`resolve_single_prepared`)
BEFORE `session.lend()` (`:1156–1160`), so a caught malformed single body
never marks the flag.

**Why the lend is not reordered here.** The validation is not a separable
pure step: it is the head of `execute_batch_borrowed`, which takes
`&mut DbHandle` and continues into planning (`plan_batch_binds`) and
execution on the lent connection. Moving it ahead of the lend would require
extracting a new validation helper — a refactor, not a reorder — and it would
reverse error precedence at the exchange boundary: today an admission failure
(`Busy`, `SessionAborted` after a handled DB error) is surfaced before a
malformed body; after the move, a malformed body would win. It would also
turn a caught malformed batch body from "dooms the block" into "the block
commits", i.e. change commit-vs-rollback behaviour. That is observable
behaviour, which this mission is ordered not to change.

**Why the current order is fail-closed.** The LendGuard blanket
(`session.rs:758–767`, `:983–1013`) marks the session rollback-only on any
non-acknowledged lend, so a caught malformed batch body cannot be committed.
The consequence when a route CATCHES the error is stricter than
"outcome-equivalent": the segment finalizes `BodyEnd::Ok` with
`is_rollback_only()` true as `AbortedByHandledError` and rolls the whole block
back (`transacted_segment.rs:343`), while a caught malformed single body
leaves the flag unset and the block can commit its other joined work. On a
first joined step the batch path also sends the lazy BEGIN before it
validates; the single path does not. Both differences lean the same way: the
batch path is stricter (it dooms the block), the single path does no I/O.
This is what mission 626 accepted under the blessed blanket guard.

**Disposition.** Document the asymmetry at the batch branch in one sentence —
state the real difference (a caught malformed batch body dooms the block; a
caught malformed single body does not) — and close finding 3 as documented,
not changed (mission order, "Spec"/finding 3). If a future route needs the
distinction, that is a behaviour change with its own spec delta.

## No observable behaviour change

- Doubles: same datasource, state, finalize outcomes, session identity,
  deadline. The commands-test session's no-op rollback setter becomes a live
  flag that is never written on that path.
- `begin_locked`: same expression, named and typed.
- `producer.rs`: comment only.
- No public API, no dependency, no error text, no log line, no timing.

`skip_specs: true` in `.openspec.yaml`: no requirement, scenario or
capability changes. No documentation or example references the test doubles by
name.

## Gate table (mission 648)

Run from the worktree with `CARGO_TARGET_DIR=/home/shared/tmp/transacted-review-minors/target`
and `TMPDIR=/home/shared/tmp/transacted-review-minors`; record every exit code.

| # | Gate | Note |
|---|---|---|
| 1 | `cargo fmt --check --all` | |
| 2 | `cargo build --workspace` | conductor addition |
| 3 | `cargo clippy --workspace --all-features --exclude camel-cli --exclude camel-component-kafka --exclude security-keycloak --exclude security-wasm-policy --all-targets -- -D warnings` | leg 1 |
| 4 | `cargo clippy -p camel-component-kafka --all-targets -- -D warnings` | leg 2 |
| 5 | `cargo clippy -p camel-cli -- -D warnings` | leg 3 |
| 6 | `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings` | leg 4 |
| 7 | `cargo test -p camel-core --lib` | includes both folded-double tests |
| 8 | `cargo test -p camel-component-sql` | session + producer suites |
| 9 | `cargo test --workspace --lib` | conductor addition |
| 10 | `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` | camel-core lane |
| 11 | `bash scripts/gates-local.sh` | transient `systemd-run --user --unit=gates-transacted-review-minors --collect` unit, polled in-turn; runs the AGENTS.md registry plus the declared lanes |
| 12 | `openspec validate transacted-review-minors --type change --json` | |

`gates-local.sh` also runs the component-lane rows that AGENTS.md declares for
the touched crates: `camel-core` and `camel-component-sql` both trigger
`cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`,
and `camel-core` triggers the boundary suite. `lint-commits` is skipped (it
fetches `origin/main`); `doc-guide-test`, `cargo-audit` and `audit` are
network/docs-toolchain gates left to CI; Docker lanes are declared, CI-owned,
and recorded as `deferred-to-CI`.

## Verification strategy

No new tests. The existing tests already pin each folded double's contract:

- `transacted_block_lowers_to_running_segment` (route_controller_tests)
  asserts the body observes the manager's own session by `Arc::ptr_eq`, the
  datasource is "pg", and the baked scope id is stable across two runs.
- `registered_manager_and_catalog_url_pass_the_walk` (commands_tests) makes
  the same assertions through the canonical registration path.
- `camel-component-sql`'s session suite exercises the begin phase machine
  through `begin_locked`; the local binding changes no expression.

A test for a double's behaviour is added only if the consolidated double
turns out to have an untested contract; the inventory above shows none. The
gate table above is the evidence for the mechanical edits.
