# Evidence: idempotent-m2-proofs

Worktree: `/home/shared/rust-camel-worktrees/idempotent-m2-proofs`, branch
`feature/idempotent-m2-proofs`, HEAD `686b16570` (main `125c82467` + plan commit).

## Run evidence

### Gate A — camel-processor idempotent lib suite

Command (verbatim):

```
CARGO_TARGET_DIR=/home/shared/tmp/idempotent-m2-proofs/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-processor --lib idempotent
```

Exit code: `0`

`test result:` lines:

```
test result: ok. 43 passed; 0 failed; 0 ignored; 0 measured; 994 filtered out; finished in 0.07s
```

### Gate B — full camel-processor crate suite

Command (verbatim):

```
CARGO_TARGET_DIR=/home/shared/tmp/idempotent-m2-proofs/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-processor
```

Exit code: `0`

`test result:` lines:

```
test result: ok. 1037 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.03s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

The six lines above are, in order: lib unittests, `tests/content_enricher_tests.rs`,
`tests/fanout_drainclaim_tests.rs`, `tests/json_schema_validate.rs`,
`tests/transform_handler_owned_regression.rs`, doc-tests.

## Probe ok lines

Quoted verbatim from the Gate A output:

```
test idempotent_consumer::tests::eager_delivery_dropped_during_child_recovers_on_next_delivery ... ok
test idempotent_consumer::tests::claim_lost_response_fails_loudly_and_never_skips ... ok
test idempotent_consumer::tests::failed_release_then_restart_does_not_skip ... ok
```

## Disk

Free-space figure observed before the runs:

```
/dev/nvme0n1p10  201G  143G   58G  72% /home/shared
```

## Ticket → test → assertion mapping

All three proof tests live in
`crates/camel-processor/src/idempotent_consumer_tests.rs`. The green side is the Gate A run
recorded above. The red side is quoted from
`openspec/changes/archive/2026-12-12-idempotent-eager-claim-commit/tasks.md`; it was not
re-executed here.

| Ticket | Proof test (file + line) | Injection mechanism | Decisive assertion (fails on pre-M2) | EXPECTED RED quote (source + line) |
| --- | --- | --- | --- | --- |
| `rc-4tfro` | `eager_delivery_dropped_during_child_recovers_on_next_delivery` — `crates/camel-processor/src/idempotent_consumer_tests.rs:2247` | `ChildGate` parks the delivery future inside the child sub-pipeline; the spawned delivery is `abort()`ed there, then the gate is released. | `invoked.count() == 2` after the follow-up delivery, and `ex.property(CAMEL_IDEMPOTENT_DUPLICATE) == None` (`:2287-2296`). On pre-M2 the second delivery skips, so the count stays 1 and the property is set. | "EXPECTED RED on main: second delivery skips as a duplicate (child re-run count 0, property set)." — archive `tasks.md:20` |
| `rc-svsdw` | `claim_lost_response_fails_loudly_and_never_skips` — `crates/camel-processor/src/idempotent_consumer_tests.rs:2423` | `repo.fail_claim_lost_response()` arms a one-shot in `MockRepo::claim` (`:441-453`): the inner claim write executes and lands, then `claim` returns `Err(CamelError::Io("synthetic claim response loss"))`. | First delivery is `Failed` with `invoked.count() == 0`; the retry is `Failed` whose text contains `live reservation claim`, a `Completed` retry panics as the never-skip violation (`:2454-2464`); after `expire_claim` the third delivery runs the child exactly once (`:2481-2485`). On pre-M2 the first delivery returns `Completed`. | "EXPECTED RED on main: first delivery returns `Completed` (the armed claim mode never fires on main's `add` path)." — archive `tasks.md:23` |
| `rc-1lgfm` | `failed_release_then_restart_does_not_skip` — `crates/camel-processor/src/idempotent_consumer_tests.rs:2496` | `MockRepo::failing_remove_once()` plus `repo.failing_release_once()` arming on an eager segment with `remove_on_failure: true`; the child fails with `Io("redis down")` and the release failure leaves the claim in place. "Restart" is a second segment sharing only the repository, so the in-process abandonment registry does not carry over (`:2524-2531`). | The restarted delivery is `Failed` whose text contains `live reservation claim`; a `Completed` restarted delivery panics as the silent skip (`:2537-2547`); `restarted_invoked.count() == 0` while held (`:2548-2552`); after `expire_claim` the child runs exactly once (`:2564-2568`). On pre-M2 the restarted delivery returns `Completed` as a duplicate. | "EXPECTED RED on main: second delivery returns `Completed` as a duplicate (silent skip)." — archive `tasks.md:24` |

### Red-side provenance labels

The recorded claim, quoted verbatim from bd `rc-youft`'s close reason:

> Landed as de9bb62d1 (archive 2026-12-12) - ADR-0105 mission 2. ... Red on main then green
> with byte-identical probes: rc-4tfro, rc-svsdw, rc-1lgfm, the eager:true window and the
> cancellation wedge.

The `de9bb62d1` hash inside that quote is a **bd-recorded hash, unreachable from main's
history**. Recorded evidence beside it:

- `git merge-base --is-ancestor de9bb62d1 main` → false.
- `git log -S fail_claim_lost_response main` → `e1acfbb31`, main's parentless root commit
  on the rebuilt history, which carries the M2 content.
- `git rev-list --count main` → 15 (main's history was rebuilt on 2026-12-12).

So the M2 content is reachable in `e1acfbb31`. The bd hash is not presented as a verified
landing anywhere in this report; it is only quoted as the bd record.

## Redis fidelity statement

The `rc-svsdw` proof runs on `MockRepo`, a purpose-built double rather than the Redis
backend. The injection is faithful to the failure it models: `MockRepo::claim` performs the
inner claim write first, then discards the response and returns `Err`
(`crates/camel-processor/src/idempotent_consumer_tests.rs:441-453`, with the in-code comment
"The write landed; only the response was lost."). The processor-level proof therefore does
not fake the path — it exercises the real landed-write-plus-lost-response state the
processor must survive.

Live backend coverage of the reservation contract is carried by the M1 repository
conformance fixture
`camel_api::test_support::run_idempotent_reservation_conformance`
(`crates/camel-api/src/test_support/conformance.rs:38`), driven against live Redis by
`idempotent_reservation_conformance_live`
(`crates/camel-test/tests/redis_repositories_test.rs:480`); its expiry is simulated by
forced deletion of the claim key. That fixture — not the Docker lane rows as a whole —
proves fencing, encodings and expiry. It injects no transport-level lost response.

Of the lane rows quoted verbatim from AGENTS.md `## COMPONENT LANES`, only the
`camel-redis-repo` row runs the fixture (it is the `redis_repositories_test` suite). The
three `camel-component-redis` rows are related live-Redis coverage, not fixture runners:

```
camel-redis-repo | docker | cargo test -p camel-test --features integration-tests --test redis_repositories_test
camel-component-redis | docker | cargo test -p camel-integration-test --features redis,redis-live --lib
camel-component-redis | docker | cargo test -p camel-integration-test --features redis --test redis_state_test
camel-component-redis | docker | cargo test -p camel-test --features integration-tests --test redis_test
```

These rows are the CI-carried live-Redis suites. None of the four injects a
transport-level lost response.

## Residuals and provenance gap

- **(a) No live lost-response injection.** No lane anywhere injects a transport-level lost
  response against live Redis. The closest artifact is the processor-level `MockRepo`
  one-shot at
  `crates/camel-processor/src/idempotent_consumer_tests.rs:441-453`; the live suite at
  `crates/camel-test/tests/redis_repositories_test.rs:480` does not reproduce a dropped
  response.
- **(b) No redb mid-claim reopen test.** No redb test reopens the store mid-claim to assert
  that a live `Claimed` record reads as HeldBy after reopen. The redb tests cover fencing,
  expiry and migration within one handle, or via legacy-row migration
  (`crates/camel-core/src/idempotent/redb_repository.rs`:
  `redb_reservation_fencing_roundtrip`, `redb_expiry_through_injected_clock`,
  `redb_migration_is_idempotent_on_reopen`).
- **(c) bd-hash/history discrepancy.** bd `rc-youft` records the landing hash `de9bb62d1`.
  That commit is unreachable from main (`git merge-base --is-ancestor de9bb62d1 main` →
  false). The M2 content carrier on main is `e1acfbb31`, main's parentless root commit on
  the rebuilt history (`git rev-list --count main` → 15). The bd record and the reachable
  history disagree; old commits are not rebuilt.

## close_sentences

- `rc-4tfro` — Covered by
  `eager_delivery_dropped_during_child_recovers_on_next_delivery`
  (`crates/camel-processor/src/idempotent_consumer_tests.rs:2247`), green in the Mission 2
  content on main at `e1acfbb31`: the delivery dropped inside the child recovers on the next
  delivery, with the child re-run and no duplicate property.
- `rc-svsdw` — Covered by `claim_lost_response_fails_loudly_and_never_skips`
  (`crates/camel-processor/src/idempotent_consumer_tests.rs:2423`), green in the Mission 2
  content on main at `e1acfbb31`: a claim write that lands without a response fails loudly,
  never skips, and heals after expiry.
- `rc-1lgfm` — Covered by `failed_release_then_restart_does_not_skip`
  (`crates/camel-processor/src/idempotent_consumer_tests.rs:2496`), green in the Mission 2
  content on main at `e1acfbb31`: a restart after a failed release fails loudly on the live
  claim, never skips, and re-runs the child after expiry.
