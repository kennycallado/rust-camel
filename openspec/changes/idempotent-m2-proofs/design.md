# Design: idempotent-m2-proofs

## Approach

Prove three silent-loss tickets against the ADR-0105 mission 2 landing without touching
product code. The proof has two sides:

- **Green side (run here).** Current `main` (`125c82467`) contains M2. Run the
  camel-processor idempotent suite in the mission worktree and record exit codes plus the
  exact passing probe names. The three probes live in
  `crates/camel-processor/src/idempotent_consumer_tests.rs`.
- **Red side (quote, do not re-derive).** The M2 archive records the EXPECTED RED behavior
  per probe (`openspec/changes/archive/2026-12-12-idempotent-eager-claim-commit/tasks.md`
  lines 20-24), and bd `rc-youft`'s close reason states the red-then-green claim with
  byte-identical probe bodies, citing the landing hash `de9bb62d1`. That hash is the
  bd-recorded branch commit: it resolves in the local object store but is unreachable from
  `main`'s history (`git merge-base --is-ancestor de9bb62d1 main` is false); the M2
  content sits on `main` in `e1acfbb31`, its parentless root commit — main's history was
  rebuilt on 2026-12-12 (`git log -S fail_claim_lost_response main`;
  `git rev-list --count main` → 15). The report labels the quote accordingly
  and names the discrepancy; old commits are not rebuilt.

### Probe → ticket mapping (design-time analysis, verified by the runs)

- `rc-4tfro` → `eager_delivery_dropped_during_child_recovers_on_next_delivery` (line 2247).
  Arrange: eager segment with a child gate. Act: first delivery enters the child, then
  `task.abort()` drops the delivery future mid-child. Assert: the follow-up delivery
  completes with `invoked.count() == 2` (the child re-runs; takeover, not skip) and no
  `camel.idempotent.duplicate` property. Companion: `eager_true_reservation_window_never_
  reads_as_processed` (line 2302) asserts `contains` stays false while the claim is
  unresolved; `drop_during_reservation_call_does_not_wedge` (line 2363) covers a drop
  inside the reservation call itself. EXPECTED RED on pre-M2: the second delivery skips as
  a duplicate (`contains` true from the eager `add`).
- `rc-svsdw` → `claim_lost_response_fails_loudly_and_never_skips` (line 2423).
  Arrange: `repo.fail_claim_lost_response()` arms a one-shot in `MockRepo::claim`
  (lines 441-453): the inner claim write executes and lands, then the method returns
  `Err` — "The write landed; only the response was lost." Assert: first delivery `Failed`
  with the child never run; the retry must return `Failed` naming "live reservation
  claim" with the child not run — the probe rejects a `Completed` outcome outright (panic
  naming the never-skip rule); the duplicate property appears only in that panic message,
  it is not asserted on `Failed`. After `expire_claim`, the third delivery runs the child
  exactly once. The mock can lose a response by construction, so the processor-level
  proof does not fake the path. EXPECTED RED on pre-M2: the first delivery returns
  `Completed` (the armed claim mode never fires on main's `add` path).
- `rc-1lgfm` → `failed_release_then_restart_does_not_skip` (line 2496).
  Arrange: `MockRepo::failing_remove_once()` plus `failing_release_once()` armed on an
  eager segment with `remove_on_failure: true`; the child fails with
  `Io("redis down")` and the failed release leaves the caller's claim in place while the
  child's error surfaces verbatim. "Restart" is modeled by a new segment sharing only the
  repository — the in-process abandonment registry does not carry over, which is the
  property a real restart has. Assert: the restarted delivery must return `Failed`
  naming "live reservation claim" with the child not run — again rejecting `Completed`
  outright rather than inspecting a property on `Failed`. After `expire_claim`, the child
  re-runs exactly once. EXPECTED RED on pre-M2: the second delivery returns `Completed`
  as a duplicate (silent skip).

### Backend fidelity position (rc-svsdw / rc-1lgfm residuals)

- The processor-level probes run on `MockRepo`, a purpose-built double that can lose a
  response (`fail_claim_lost_response` lands the write, then errors) and can fail a
  release while keeping the claim.
- Live backend coverage of the reservation contract is carried by the M1 repository
  conformance fixture `camel_api::test_support::run_idempotent_reservation_conformance`,
  exercised against live Redis by `idempotent_reservation_conformance_live` in the docker
  lane (`crates/camel-test/tests/redis_repositories_test.rs::480`); its expiry simulation
  is forced deletion of the claim key (Redis expires claims with `PX` on its own clock),
  and the raw `claimed:{token}` / `1` encodings are asserted directly. Redb carries local
  persistence tests
  (`redb_reservation_fencing_roundtrip`, `redb_migration_is_idempotent_on_reopen`,
  `redb_expiry_through_injected_clock` in
  `crates/camel-core/src/idempotent/redb_repository.rs`).
- Named residual: no lane anywhere injects a transport-level lost response against live
  Redis, and no redb test reopens the store mid-claim to assert a live `Claimed` record
  survives the reopen and reads as HeldBy. The report states both residuals; it does not
  paper over them and does not write tests for them.

## Affected crates

- none (report-only change; the worktree exists only to run the gates on a clean checkout
  of `main`).

## Architecture boundaries

No Runtime / DSL / Component / Service / Language / Function code changes. The change
directory carries `skip_specs: true`; the normative spec text landed with M2
(`eip-idempotency`).

## Gates

Exactly three, per the mission order; no workspace build, no `gates-local.sh`:

1. `CARGO_TARGET_DIR=/home/shared/tmp/idempotent-m2-proofs/target cargo test -p
   camel-processor --lib idempotent`
2. `cargo test -p camel-processor` (same target dir)
3. `openspec validate idempotent-m2-proofs --type change`

Environment: `TMPDIR=/home/shared/tmp`, `SCCACHE_CACHE_SIZE=12G`. Disk check: 55 G free
on `/home/shared` before the cargo gates run; the target directory is deleted at park.

## Risks

- The mapping could name a test whose assertion does not actually fail on pre-M2 code.
  Mitigation: the archive's EXPECTED RED lines are quoted next to each assertion, and the
  final mapping gets a reviewer pass.
- Disk exhaustion while two other missions fly. Mitigation: the 55 G check waits before
  the build; the mission parks `blocked: disk` if the space never appears.
