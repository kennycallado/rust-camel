# Tasks: idempotent-m2-proofs

## Proof execution

### Task 1.1: Run the camel-processor idempotent lib suite on main

**Files:**
- `openspec/changes/idempotent-m2-proofs/evidence.md` (new)

**Steps:**
1. Check `df -h /home/shared`: require at least 55 G free. If short, wait and re-check
   between other tasks; if still short when a cargo gate must run, park
   `blocked: disk` with the `df` line instead of building.
2. From the worktree root (`/home/shared/rust-camel-worktrees/idempotent-m2-proofs`),
   run:
   `CARGO_TARGET_DIR=/home/shared/tmp/idempotent-m2-proofs/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-processor --lib idempotent`
   Record the exit code and the summary line (`test result: ...`) in `evidence.md`.
3. Confirm these three probe names appear in the passing set:
   `eager_delivery_dropped_during_child_recovers_on_next_delivery`,
   `claim_lost_response_fails_loudly_and_never_skips`,
   `failed_release_then_restart_does_not_skip`.

**Tests:**
- `gate-a-idempotent-lib-suite`: setup — clean worktree checkout of `main` (`125c82467`),
  M2 landed; action — run the gate command above; assert — exit code 0 and
  `test result: ok` with 0 failed, and the three probe names listed as `ok`;
  expected — pass (green side of the red-then-green claim).

**Acceptance:**
- Gate command exits 0.
- The three probe names appear as passing in the captured output, recorded verbatim in
  `evidence.md`.
- Exit code and `test result:` line are quoted in `evidence.md`.

- [x] 1.1

### Task 1.2: Run the full camel-processor crate suite

**Files:**
- `openspec/changes/idempotent-m2-proofs/evidence.md` (modified)

**Steps:**
1. From the worktree root, run:
   `CARGO_TARGET_DIR=/home/shared/tmp/idempotent-m2-proofs/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-processor`
   (lib suite plus the four `tests/` files: `content_enricher_tests.rs`,
   `fanout_drainclaim_tests.rs`, `json_schema_validate.rs`,
   `transform_handler_owned_regression.rs`). Record the exit code and each
   `test result:` line in `evidence.md`.

**Tests:**
- `gate-b-full-crate-suite`: setup — same worktree, target dir warm from Task 1.1;
  action — run the full crate suite; assert — exit code 0 and every `test result:` line
  reads `ok` with 0 failed; expected — pass.

**Acceptance:**
- Gate command exits 0.
- All `test result:` lines recorded in `evidence.md`.

- [x] 1.2

### Task 1.3: Extract per-probe evidence lines from the Gate A output

**Files:**
- `openspec/changes/idempotent-m2-proofs/evidence.md` (modified)

**Steps:**
1. From the captured Gate A output recorded in Task 1.1 (lib tests print one
   `test <module>::<name> ... ok` line per passing test), extract and quote verbatim in
   `evidence.md` the three probe lines (the test file is compiled as
   `idempotent_consumer::tests`, per the `#[path]` module in
   `idempotent_consumer.rs`):
   `test idempotent_consumer::tests::eager_delivery_dropped_during_child_recovers_on_next_delivery ... ok`,
   `test idempotent_consumer::tests::claim_lost_response_fails_loudly_and_never_skips ... ok`,
   `test idempotent_consumer::tests::failed_release_then_restart_does_not_skip ... ok`.
2. If any of the three lines is missing or reads `FAILED`, stop and park the `blocked`
   report (Task 1.5's blocked shape) naming the missing/failing probe — do not run extra
   cargo commands beyond the three authorized gates.

**Tests:**
- `probe-rc-4tfro`: setup — Gate A output captured; action — search it for
  `eager_delivery_dropped_during_child_recovers_on_next_delivery`; assert — exactly one
  `... ok` line, quoted in `evidence.md`; expected — pass.
- `probe-rc-svsdw`: setup — same; action — search for
  `claim_lost_response_fails_loudly_and_never_skips`; assert — exactly one `... ok` line;
  expected — pass.
- `probe-rc-1lgfm`: setup — same; action — search for
  `failed_release_then_restart_does_not_skip`; assert — exactly one `... ok` line;
  expected — pass.

**Acceptance:**
- The three `ok` lines are quoted in `evidence.md`.
- No cargo invocation beyond the three authorized gates was used for this task.

- [x] 1.3

### Task 1.4: Author the mapping table, deferral statement and close sentences

**Files:**
- `openspec/changes/idempotent-m2-proofs/evidence.md` (modified)

**Steps:**
1. Write the ticket → test → assertion mapping table. Each row carries: ticket id, proof
   test (file + line), the injection mechanism, the decisive assertion, and the EXPECTED
   RED quote from `openspec/changes/archive/2026-12-12-idempotent-eager-claim-commit/tasks.md`
   (lines 20, 24, 23 for rc-4tfro, rc-1lgfm, rc-svsdw respectively), with the red-side
   claim provenance labeled: quote bd `rc-youft`'s close reason as the recorded claim;
   label the `de9bb62d1` message quote "bd-recorded hash, unreachable from main's
   history"; record the reachable-history evidence beside it
   (`git merge-base --is-ancestor de9bb62d1 main` → false;
   `git log -S fail_claim_lost_response main` → `e1acfbb31`, main's parentless root
   commit on the rebuilt history, which carries the M2 content). Do not present "landed
   as de9bb62d1" as a verified fact anywhere in the report.
2. Write the Redis fidelity statement for `rc-svsdw`: the mock injection lands the write
   then returns `Err` (`MockRepo::claim` one-shot, test file lines 441-453), so the
   processor-level proof does not fake the path; live backend coverage is the M1
   repository conformance fixture (`camel_api::test_support::run_idempotent_reservation_
   conformance`), driven against live Redis by `idempotent_reservation_conformance_live`
   (expiry simulated by forced deletion of the claim key); it is that fixture — not the
   lane rows as a whole — that proves fencing, encodings and expiry, and it injects no
   transport-level lost response. Of the lane rows quoted verbatim from AGENTS.md
   `## COMPONENT LANES`, only the `camel-redis-repo` row runs the fixture (it is the
   `redis_repositories_test` suite); the three `camel-component-redis` rows are related
   live-Redis coverage, not fixture runners:
   `camel-redis-repo | docker | cargo test -p camel-test --features integration-tests --test redis_repositories_test`;
   `camel-component-redis | docker | cargo test -p camel-integration-test --features redis,redis-live --lib`;
   `camel-component-redis | docker | cargo test -p camel-integration-test --features redis --test redis_state_test`;
   `camel-component-redis | docker | cargo test -p camel-test --features integration-tests --test redis_test`;
   these rows are the CI-carried live-Redis suites; none of the four injects a
   transport-level lost response.
3. Name the residuals and the provenance gap plainly: no lane anywhere injects a
   transport-level lost response against live Redis; no redb test reopens the store
   mid-claim to assert a live `Claimed` record reads as HeldBy after reopen; bd's
   recorded landing hash `de9bb62d1` is unreachable from main (content carrier:
   `e1acfbb31`).
4. Write the `close_sentences` block: one paste-ready sentence per ticket, citing the
   proof test and the reachable carrier commit (`e1acfbb31`), never the bare bd hash; a
   sentence that cannot be fully supported gets a `not-covered` verdict with the gap and
   its path.

**Tests:**
- `mapping-table-complete`: setup — evidence from Tasks 1.1-1.3 recorded; action — read
  the table; assert — one row per ticket (3 rows), each naming test, injection, decisive
  assertion, a quoted EXPECTED RED line with its source path, and the provenance labels
  (bd-recorded hash unreachable from main; reachable carrier `e1acfbb31`); expected —
  pass.
- `no-placeholder-scan`: setup — `evidence.md` drafted; action — grep for
  `TBD|TODO|FIXME|placeholder`; assert — zero hits; expected — pass.

**Acceptance:**
- The table names, for each ticket, an assertion that fails on pre-M2 code (backed by the
  quoted EXPECTED RED line).
- The deferral statement cites the exact lane rows verbatim.
- The bd-hash/history discrepancy (`de9bb62d1` unreachable from main, carrier
  `e1acfbb31`) appears as a named gap.
- `close_sentences` contains one sentence per ticket or an explicit `not-covered` verdict,
  and never presents "landed as de9bb62d1" as verified fact.

- [x] 1.4

### Task 1.5: Validate the change and assemble the park report

**Files:**
- `/home/kenny/dev/rust-camel/.opencode/fleet/inbox/idempotent-m2-proofs-parked.json` (new, outside the repo tree — park artifact). The mission order designates this exact path as the park destination; that designation is the explicit inbox exception to the order's "do not touch `.opencode/*`" constraint, and no other `.opencode` content is read, written or modified.

**Steps:**
1. From the worktree root, run `openspec validate idempotent-m2-proofs --type change`;
   require exit 0 (validates with `skip_specs: true`).
2. Assemble the park JSON at the absolute path above with `status: "complete"` and five
   required sections: `mapping_table`, `run_evidence`, `redis_deferral`, `gaps`,
   `close_sentences`. Validate it with a python3 check that asserts: the file parses, has
   `status`, contains all five section keys, `mapping_table` covers exactly the ids
   `rc-4tfro`, `rc-svsdw`, `rc-1lgfm`, and each of the three has either a close sentence
   or an explicit `not-covered` verdict. `python3 -m json.tool` alone is not sufficient
   acceptance.
3. If any gate fails before this step, park the `blocked` shape instead:
   `status: "blocked"`, `blocked_reason`, the failing command verbatim, its exit code, and
   the failing path or missing probe — with no claim about evidence the mission did not
   produce. The same shape applies to a disk-blocked park (`blocked_reason: disk`).
4. Delete the mission target directory
   `/home/shared/tmp/idempotent-m2-proofs/target` and confirm absence.

**Tests:**
- `gate-c-openspec-validate`: setup — change dir committed; action — run
  `openspec validate idempotent-m2-proofs --type change`; assert — exit 0, no
  delta-structure errors; expected — pass.
- `park-json-parses`: setup — park file written; action — run the python3 structural
  check from step 2; assert — exit 0: parses, `status` present, five section keys
  present, the three exact ticket ids covered, one close sentence or `not-covered`
  verdict per ticket; expected — pass.

**Acceptance:**
- `openspec validate` exits 0.
- The park JSON passes the structural check (not merely `json.tool`).
- Target directory deleted; `df -h /home/shared` re-checked and reported.

- [x] 1.5
