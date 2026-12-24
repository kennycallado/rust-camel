# Proof — watch-macos-startup-pass

## Task 1.2 probe evidence

Temporary in-test probes against the commits-witnessed fence in
`one_edit_runs_exactly_one_pass_over_65_folders`
(`crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`). All probe
fragments were reverted before any further work; the tree matches the Task 1.1
state byte-for-byte (`diff -q` against the pre-probe copy: identical).

Run command for every probe:

```
CARGO_TARGET_DIR=/home/shared/tmp/watch-macos-startup-pass/target TMPDIR=/home/shared/tmp cargo test -p camel-core --lib hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders
```

### Probe 1 — late delivery (expected FAIL, RED evidence for the loop detector)

Inserted after the baseline reads (after the drained gate, before the 2s
quiet-window sleep):

```rust
fs::write(&route_files[1], "routes: []\nlate: true").expect("late delivery probe write");
```

Failing output (verbatim):

```
thread 'hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders' (1712702) panicked at crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:5210:9:
assertion `left == right` failed: idle seq advanced in the post-drain window
  left: 3
 right: 2
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 1312 filtered out; finished in 2.13s
```

Probe line removed, re-run green (verbatim):

```
test hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1312 filtered out; finished in 2.70s
```

The named-counter assert that tripped is the first stability assert in the 2s
quiet window (`idle seq advanced in the post-drain window`); post-fence movement
is caught by the named counters.

### Probe 2 — sustained movement (expected FAIL, RED evidence for the loop detector)

Inserted `let probe_target = route_files[2].clone();` before the scaffold call
(`spawn_idle_watch_watcher_with_idle_tx(vec![root], ...)`), and after the
baseline reads:

```rust
let _probe = tokio::spawn({
    let probe_target = probe_target.clone();
    async move {
        for _ in 0..25 {
            tokio::time::sleep(Duration::from_millis(100)).await; // allow-test-sleep: temporary loop-detector proof, reverted before commit
            fs::write(&probe_target, "routes: []\nprobe: true").expect("sustained probe write");
        }
    }
});
```

Failing output (verbatim):

```
thread 'hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders' (1713019) panicked at crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:5219:9:
assertion `left == right` failed: idle seq advanced in the post-drain window
  left: 21
 right: 2
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 1312 filtered out; finished in 2.13s
```

Both probe fragments (the spawn block and the `probe_target` clone) removed,
re-run green (verbatim):

```
test hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1312 filtered out; finished in 2.70s
```

### Probe 3 — delayed observer (expected COMPLETE, A1 capture-ordering evidence)

Inserted between the witness gate (`wait_for_condition(|| target.commits > commits_pre_warmup)`)
and the drained gate match:

```rust
wait_for_condition(
    || witness_rx.borrow().0 > warmup_seq_cell.load(Ordering::SeqCst),
    Duration::from_secs(5),
)
.await; // delayed-observer probe: wait until the qualifying ack already fired
```

Green completion (verbatim):

```
test hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1312 filtered out; finished in 2.70s
```

The drained gate's `wait_for` re-evaluates the current watch value, so the
already-fired qualifying ack satisfies it. Inserted wait removed, re-run green
(verbatim):

```
test hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1312 filtered out; finished in 2.71s
```

### Evidence contract

- Probes 1 and 2 are expected FAILURES: they are RED evidence that the
  post-drain quiet-window stability asserts catch post-fence movement (late or
  sustained writes), i.e. the loop detector is sensitive.
- Probe 3 is expected COMPLETE (green): evidence for A1 capture ordering — a
  qualifying ack published before the drained gate is observed is not lost by
  the `wait_for` gate.

## Task 1.3 — targeted proof sweep (2026-12-24)

Before-count equality: `git diff main...HEAD` on reload_watcher.rs adds 0 and
removes 0 `#[test]`/`#[tokio::test]` attrs; pristine `#[test]`-attr count 25 ==
current 25 (filter total 69 both sides — rework adds/removes no tests).

5x `cargo test -p camel-core --lib hot_reload::adapters::reload_watcher`
(CARGO_TARGET_DIR=/home/shared/tmp/watch-macos-startup-pass/target, TMPDIR=/home/shared/tmp):

| run | result |
|-----|--------|
| 1 | ok. 69 passed; 0 failed (2.71s) |
| 2 | ok. 69 passed; 0 failed (2.71s) |
| 3 | ok. 69 passed; 0 failed (2.71s) |
| 4 | ok. 69 passed; 0 failed (2.71s) |
| 5 | ok. 69 passed; 0 failed (2.70s) |

Zero failures in 5/5 runs; count equal to the pristine count.

Lanes (exit codes from the same env):
- `cargo test -p camel-core --test hot_reload` → rc 0, 7 passed; 0 failed
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` → rc 0, 33 passed; 0 failed
- `cargo test -p camel-core --lib --features test-support` → rc 0, 1315 passed; 0 failed
- `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` → rc 0, 5 passed; 0 failed
  (AGENTS.md camel-core lane row; byte-identical command; the camel-test/camel-core/component-sql lane rows all run this same suite)
- `rg probe823 crates/` → zero matches

## Task 1.4 — workspace sweep

- `cargo build --workspace` → rc 0, 752s (manifest warnings pre-existing on main: unused workspace deps, redundant homepage, missing lints inheritance — unrelated to this change, present on main)
- `cargo test --workspace --lib` → rc 0, 679s, all suites "ok", 0 failed (largest: camel-core 1321, camel-dsl 1089, camel-api 446). No pre-existing-failure maincheck needed.
- `bash scripts/gates-local.sh` (transient systemd unit gates-watch-macos-startup-pass, polled in-turn, ExecMainStatus=0, 12m wall): passed 31, failed 0, skipped 4 (lint-commits, lint-bridge-releases, doc-guide-test, cargo-audit — CI-owned network/docs gates); component lanes 3 passed / 0 failed / 0 skipped / no-lane 0; required-infra: no docker lane for touched crates.
- `openspec validate watch-macos-startup-pass --type change --json` → valid: true.

## macOS CI verification (explicit)

macOS is NOT verified by this mission (Linux-only host). macOS is checked
only on the next macOS Build + Smoke run after merge (`cargo test -p
camel-core --lib` on macos-latest must include both idle-seam tests green).
If it still fails there: open a follow-up bd issue with the failing assert,
the counter that moved, and the phase (named-counter assert message); do not
revert, do not reopen this mission (ruling-eopus-828).

## Blessing & hashes

- Plan gate: RULE-CLOSED (ruling-eopus-828) on sha256:c8cc629b…0825;
  A1–A4 applied → sha256:d2177f97…cf55; artifact commits 48e339f92.
- Implementation: e7ac41543 (fence rework), 72bba2391 (payload-consistency
  witness + scaffold dedup, review r1 fix), 41873cf19 (payload published
  after seq capture, review r2 fix).
- Code review: r_gpt r1 REJECT → fixed; r2 REJECT (publication order) →
  fixed; r3 APPROVE (no findings).

Post-rule-close record: the shipped artifact hash at HEAD 4149b4543 is
sha256:ef7191ff9a41190557efb3d914645b8bf07d055179ccb574a6dd175fad63c6ed —
beyond d2177f97…cf55 it contains exactly the r_gpt r1/r2 review-fix
artifact hunks (payload-consistency witness, publication-order sentence,
named-counter asserts), sanctioned under ruling-eopus-828's STAGE-3 clause
with named-step bd notes on rc-dt6wl.
