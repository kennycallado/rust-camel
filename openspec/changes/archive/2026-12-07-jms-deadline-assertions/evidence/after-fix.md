# After-fix high-parallelism load evidence — `jms-deadline-assertions` Task 1.4

Scope: evidence only. **No source file, test, manifest, or config was changed
by this task.** The relaxed bounds under test are the task 1.3 commit
(`a42247145 test(jms): relax four timer-floor lower bounds`), present in the
tree at revision `4342ac279`:

| Site | Bound before | Bound after |
| ---- | ------------ | ----------- |
| `src/component.rs:5496` (`t3_monitor_times_out_after_configured_timeout`) | `elapsed >= 50 ms` | `elapsed >= 40 ms` |
| `src/component.rs:5561` (`t6_real_monitor_three_stale_periods_zero_restarts_and_stable_child`) | `elapsed >= 20 ms * 3` | `elapsed >= 20 ms * 3 - 10 ms` |
| `src/component.rs:5631` (`t6_real_monitor_verified_down_false_false_zero_restarts`) | `elapsed >= 20 ms * 3` | `elapsed >= 20 ms * 3 - 10 ms` |
| `src/consumer.rs:6149` (`slow_progressing_connector_has_fixed_budget_and_never_restarts_live_bridge`) | `elapsed >= 2 s` | `elapsed >= 1990 ms` |

Worktree: `/home/shared/rust-camel-worktrees/jms-deadline-assertions`.
Environment exported for every command:

```
CARGO_TARGET_DIR=/home/shared/tmp/jms-deadline-assertions/target
TMPDIR=/tmp
```

## Outcome

**57/57 recorded campaign runs PASS, 0 failures, 0 oracle misses.**

Warm-up (outside the 57-run campaign count): `--no-run` build + 1 idle t3
run — 1/1 PASS (its own run, not part of the table below).

| Batch | Runs | Pass | Fail | Oracle misses |
| ----- | ---- | ---- | ---- | ------------- |
| QUIET targeted (25) + QUIET suites (2) | 27 | 27 | 0 | 0 |
| LOAD targeted (25) + LOAD suites (3) | 28 | 28 | 0 | 0 |
| AGENTS.md lane `cargo test -p camel-component-jms` (2) | 2 | 2 | 0 | 0 |
| **Campaign total (50 targeted + 5 suite + 2 lane)** | **57** | **57** | **0** | **0** |

No non-zero exit and no zero-test run occurred; there is no flake to escalate.

## Before/after summary

`evidence/before-fix.md` (Task 1.1, revision `725e9be22`, unmodified code)
recorded the discriminating observation: **1 failure in 6 pre-load baseline
runs** of `t3_monitor_times_out_after_configured_timeout` at the 50 ms lower
bound, with measured `46.246955 ms` (mission 695 reproduction, no deliberate
load, deepest undershoot **3.753 ms**); mission 654 supplied the same class of
observation at `49.29969 ms` (bd `rc-tlhv3`). That campaign's 50 targeted +
2 suite runs **under** the 12-CPU-hog generator were 100 % green, i.e. CPU
saturation masks the defect because a late timer-driver wake and the
replacement install push the measured span back above the nominal deadline.

The relaxed bounds sit below every plausible observation:

| Bound | Nominal | New value | Slack | Relation to observations |
| ----- | ------- | --------- | ----- | ------------------------ |
| t3 | 50 ms | 40 ms | 10 ms | 6.246955 ms below the deepest observed 46.246955 ms; 10 ms slack = 2.7x the 3.753 ms deepest observed undershoot (mission 695) and 14.3x the 0.70031 ms mission-654 undershoot behind 49.29969 ms |
| t6 (both) | 60 ms | `20 ms * 3 - 10 ms` = 50 ms | 10 ms | same timer-floor class; 10 ms is 2.7x the deepest observed undershoot of 3.753 ms |
| connector | 2 s | 1990 ms | 10 ms | 10 ms is 2.7x the deepest observed undershoot; still proves the production deadline was not shortened by more than 10 ms |

The requested framing: **10 ms slack = 2.7x the deepest observed undershoot**
(3.753 ms). A failure at 40/50/1990 ms now means the probe did not wait the
configured deadline (or the wait was shaved by more than 10 ms), not timer
granularity.

The quiet batch below is the discriminating proof: the pre-fix code failed
1 in 6 quiet runs at the 50 ms bound, and the post-fix code is 25/25 + 2/2
quiet. The load batch is the regression guard: it must stay green, but on its
own it cannot distinguish a broken bound from a working one (see the
before-fix note above).

The 5 full-suite runs also exercise the other three relaxed bounds
(`t6_real_monitor_three_stale_periods_zero_restarts_and_stable_child`,
`t6_real_monitor_verified_down_false_false_zero_restarts`,
`slow_progressing_connector_has_fixed_budget_and_never_restarts_live_bridge`)
inside the 362-test lib suite; all 362 passed in every run.

## Machine context

- `nproc` = **12**.
- **Campaign start** (pre warm-up, no load generator of this campaign):
  `3.04 6.21 5.02 1/1222 1410193` (`cat /proc/loadavg`).
- Peer agent activity on the host at campaign start (`ps -eo pid,pcpu,comm
  --sort=-pcpu | head`): `compiled_artifa` 12.1 %, `camel` 4.3 %, `sccache`
  2.3 %, plus desktop/browser processes. The 5-minute load average was 5–6
  before this campaign started, so the "quiet" batch is quiet only in the
  sense that **this campaign added no load generator**; peer sessions were
  active on the host.
- **Campaign end** (after load-generator cleanup and the 2 lane runs):
  `10.14 8.01 5.84 2/1341 1417508`; peer CPU at that point: two `camel`
  processes at 18.1 % and 9.0 %, `sccache` 2.2 %. The elevated 1-minute
  average is the decay tail of the just-killed 12 hogs plus peer work.
- Peak load during the LOAD batch: `12.81 8.10 5.78 …` (≈1.07× the 12 cores
  on the 1-minute average; the instantaneous run queue and the 12 `yes` hogs
  saturate all 12 cores by construction).

## Step 1 — warm-up (no load generator)

```
cargo test -p camel-component-jms --lib --no-run
cargo test -p camel-component-jms --lib component::tests::t3_monitor_times_out_after_configured_timeout -- --exact
```

- `--no-run`: `Finished \`test\` profile ... in 1.12s` (build warm; nothing
  compiled under load).
- Idle t3 run: rc 0, `test result: ok. 1 passed; 0 failed; … 361 filtered
  out; finished in 0.12s`, oracle yes. Log:
  `/tmp/jms-after-fix/warmup-idle-run.log`.

## Step 2a — QUIET batch (the discriminating proof)

Loadavg before the batch: `2.96 6.04 4.99 2/1221 1410378`. No load generator.

### 25 targeted runs

```
for i in $(seq -w 1 25); do
  cargo test -p camel-component-jms --lib \
    component::tests::t3_monitor_times_out_after_configured_timeout -- --exact 2>&1 \
    | tee /tmp/jms-after-fix/quiet/t3-run-$i.log > /dev/null
  rc=${PIPESTATUS[0]}
  grep -q "1 passed" /tmp/jms-after-fix/quiet/t3-run-$i.log || echo "RUN $i NO-TEST-MATCH"
  [ "$rc" -eq 0 ] || echo "RUN $i EXIT $rc"
done
```

Loop harness output (verbatim per-run lines, one per run). The contracted
loop body above prints only failure lines (`RUN i EXIT rc` /
`RUN i NO-TEST-MATCH`); these success/timing lines come from a transcript
wrapper around that loop, which adds the oracle and finish-time fields:

```
if grep -q "1 passed" /tmp/jms-after-fix/quiet/t3-run-$i.log; then orc=yes; else orc=NO; fi
fin=$(grep -oE 'finished in [0-9.]+s' /tmp/jms-after-fix/quiet/t3-run-$i.log | tail -1)
echo "quiet-run-$i rc=$rc oracle=$orc $fin"
```

```
quiet-run-01 rc=0 oracle=yes finished in 0.12s
quiet-run-02 rc=0 oracle=yes finished in 0.12s
quiet-run-03 rc=0 oracle=yes finished in 0.12s
quiet-run-04 rc=0 oracle=yes finished in 0.12s
quiet-run-05 rc=0 oracle=yes finished in 0.12s
quiet-run-06 rc=0 oracle=yes finished in 0.12s
quiet-run-07 rc=0 oracle=yes finished in 0.12s
quiet-run-08 rc=0 oracle=yes finished in 0.12s
quiet-run-09 rc=0 oracle=yes finished in 0.12s
quiet-run-10 rc=0 oracle=yes finished in 0.12s
quiet-run-11 rc=0 oracle=yes finished in 0.12s
quiet-run-12 rc=0 oracle=yes finished in 0.12s
quiet-run-13 rc=0 oracle=yes finished in 0.12s
quiet-run-14 rc=0 oracle=yes finished in 0.12s
quiet-run-15 rc=0 oracle=yes finished in 0.12s
quiet-run-16 rc=0 oracle=yes finished in 0.12s
quiet-run-17 rc=0 oracle=yes finished in 0.12s
quiet-run-18 rc=0 oracle=yes finished in 0.12s
quiet-run-19 rc=0 oracle=yes finished in 0.12s
quiet-run-20 rc=0 oracle=yes finished in 0.12s
quiet-run-21 rc=0 oracle=yes finished in 0.16s
quiet-run-22 rc=0 oracle=yes finished in 0.12s
quiet-run-23 rc=0 oracle=yes finished in 0.12s
quiet-run-24 rc=0 oracle=yes finished in 0.14s
quiet-run-25 rc=0 oracle=yes finished in 0.12s
```

No `RUN i EXIT rc` and no `RUN i NO-TEST-MATCH` line was emitted.
**Result: 25/25 PASS.** Every log carries
`1 passed; 0 failed; … 361 filtered out` (23 × 0.12 s, 1 × 0.14 s, 1 × 0.16 s),
so the filter matched exactly the intended test each time.
Loadavg after: `2.88 5.92 4.96 1/1323 1411156`.

### 2 full-suite runs at `--test-threads=16`

```
cargo test -p camel-component-jms --lib -- --test-threads=16
```

| Run | rc | Result (verbatim `test result:` line) |
| --- | -- | ------------------------------------- |
| quiet-suite-run-1 | 0 | `test result: ok. 362 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.81s` |
| quiet-suite-run-2 | 0 | `test result: ok. 362 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.91s` |

Same 362-test count in both runs (no zero-test / zero-matched run).
**Result: 2/2 PASS.**

## Step 2b — LOAD batch (regression guard)

Load generator (one CPU hog per core, `setsid` so it outlives each shell
invocation between steps — deviation (c) below):

```
pids=""; for i in $(seq "$(nproc)"); do setsid yes > /dev/null 2>&1 & pids="$pids $!"; done
```

Recorded PIDs (12 hogs, `nproc` = 12), written to
`/tmp/jms-after-fix/pids.txt`:

```
1413258 1413259 1413260 1413261 1413262 1413263
1413264 1413265 1413266 1413267 1413268 1413269
```

Liveness before the batch (`ps -p … -o pid=,comm=`): 12 rows, all `yes`,
`alive=12`. Loadavg after hog start: `4.73 6.08 5.04 22/1254 1413301`.

### 25 targeted runs (same loop, load live)

```
for i in $(seq -w 1 25); do
  cargo test -p camel-component-jms --lib \
    component::tests::t3_monitor_times_out_after_configured_timeout -- --exact 2>&1 \
    | tee /tmp/jms-after-fix/load/t3-run-$i.log > /dev/null
  rc=${PIPESTATUS[0]}
  grep -q "1 passed" /tmp/jms-after-fix/load/t3-run-$i.log || echo "RUN $i NO-TEST-MATCH"
  [ "$rc" -eq 0 ] || echo "RUN $i EXIT $rc"
done
```

Per-run success/timing lines below come from the same transcript wrapper
around the contracted loop (the loop body prints only failure lines): `rc`
from `${PIPESTATUS[0]}`, oracle from `grep -q "1 passed"`, finish time from
`grep -oE 'finished in [0-9.]+s' … | tail -1`, then
`echo "load-run-$i rc=$rc oracle=$orc $fin"`.

```
load-run-01 rc=0 oracle=yes finished in 0.14s
load-run-02 rc=0 oracle=yes finished in 0.43s
load-run-03 rc=0 oracle=yes finished in 0.13s
load-run-04 rc=0 oracle=yes finished in 0.14s
load-run-05 rc=0 oracle=yes finished in 0.13s
load-run-06 rc=0 oracle=yes finished in 0.63s
load-run-07 rc=0 oracle=yes finished in 0.14s
load-run-08 rc=0 oracle=yes finished in 0.14s
load-run-09 rc=0 oracle=yes finished in 0.13s
load-run-10 rc=0 oracle=yes finished in 0.14s
load-run-11 rc=0 oracle=yes finished in 0.13s
load-run-12 rc=0 oracle=yes finished in 0.13s
load-run-13 rc=0 oracle=yes finished in 0.13s
load-run-14 rc=0 oracle=yes finished in 0.13s
load-run-15 rc=0 oracle=yes finished in 0.14s
load-run-16 rc=0 oracle=yes finished in 0.14s
load-run-17 rc=0 oracle=yes finished in 1.10s
load-run-18 rc=0 oracle=yes finished in 0.15s
load-run-19 rc=0 oracle=yes finished in 0.14s
load-run-20 rc=0 oracle=yes finished in 0.14s
load-run-21 rc=0 oracle=yes finished in 0.13s
load-run-22 rc=0 oracle=yes finished in 0.13s
load-run-23 rc=0 oracle=yes finished in 0.15s
load-run-24 rc=0 oracle=yes finished in 0.13s
load-run-25 rc=0 oracle=yes finished in 0.13s
```

No `RUN i EXIT rc` and no `RUN i NO-TEST-MATCH` line.
**Result: 25/25 PASS**; every log has `1 passed; 0 failed; … 361 filtered out`
(11 × 0.13 s, 9 × 0.14 s, 2 × 0.15 s, 1 each 0.43 s / 0.63 s / 1.10 s).
Loadavg at batch start: `5.80 6.27 5.11 14/1286 1413400`; after:
`10.70 7.39 5.51 18/1361 1414079`.

### 3 full-suite runs at `--test-threads=16` (load live)

| Run | rc | Result (verbatim `test result:` line) | Loadavg before → after |
| --- | -- | ------------------------------------- | ---------------------- |
| load-suite-run-1 | 0 | `test result: ok. 362 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.25s` | `10.70 7.39 5.51` → `11.81 7.74 5.64` |
| load-suite-run-2 | 0 | `test result: ok. 362 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.38s` | `11.81 7.74 5.64` → `12.71 8.00 5.73` |
| load-suite-run-3 | 0 | `test result: ok. 362 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.07s` | `12.71 8.00 5.73` → `12.81 8.10 5.78` |

**Result: 3/3 PASS.** Same 362-test count as the quiet runs.

## Step 2c — AGENTS.md lane, 2 quiet runs

Run after the hogs were killed and verified dead (no deliberate load
generator; the elevated 1-minute loadavg is the decay tail of the hogs plus
peer work).

```
cargo test -p camel-component-jms
```

| Run | rc | Result lines |
| --- | -- | ------------ |
| lane-run-1 | 0 | `362 passed; 0 failed` (6.30 s) + integration-surface targets: `6 passed`, `1 passed`, `0 passed` — all ok |
| lane-run-2 | 0 | `362 passed; 0 failed` (5.74 s) + `6 passed`, `1 passed`, `0 passed` — all ok |

**Result: 2/2 PASS**, exit 0 both times. Loadavg: `12.31` → `11.73` → `11.19`
(decay + peers).

## Load-generator cleanup

Every PID recorded in `pids.txt` was killed individually (`kill <pid>`), never
by `pkill`/`pgrep`. Post-kill verification, verbatim:

```
$ for p in $(cat pids.txt); do kill "$p" 2>/dev/null; done; sleep 1
$ dead=0; total=0; for p in $(cat pids.txt); do total=$((total+1)); if kill -0 "$p" 2>/dev/null; then echo "ALIVE $p"; else dead=$((dead+1)); fi; done; echo "dead=$dead/$total"
dead=12/12
$ ps -p "$(paste -sd, pids.clean)" -o pid=,comm= || echo "ps: no matching processes (clean)"
ps: no matching processes (clean)
$ for p in $(cat pids.clean); do kill -0 "$p" 2>/dev/null && echo "ALIVE $p" || echo "DEAD $p"; done
DEAD 1413258 ... DEAD 1413269   (12 × DEAD, one line per PID)
```

Every recorded PID is dead; no `ALIVE` line exists. `pids.clean` is
`pids.txt` with the leading space collapsed (`tr -s ' \n' '\n' | grep .`).

## Target-directory size

```
$ du -sh /home/shared/tmp/jms-deadline-assertions/target
1.5G	/home/shared/tmp/jms-deadline-assertions/target
```

(The tool prints the locale decimal comma: `1,5G`; captured verbatim in
`/tmp/jms-after-fix/target-size.txt`.)

## Flake policy applied

- **A failure caused by this change's relaxed bounds** would be fixed before
  reporting. None occurred: 57/57 runs green, 0 `1 passed` oracle misses, and
  all 5 suite runs reported exactly `362 passed; 0 failed`.
- **An unrelated flake** would be recorded verbatim here and escalated to bd
  from the repo root. None occurred, so no `bd create` was run and no
  duplicate of the known open flake `rc-tlcah`
  (`consumer::tests::durable_gate_evidence_not_inherited`, health-check
  timeout 2000 ms vs expected Permanent) was filed. `rc-tlcah` did not
  recur in any of the 5 suite runs or the 2 lane runs.
- Known-peer-load artifacts are documented above rather than treated as
  failures: the host carried peer agent work (`compiled_artifa`, `camel`,
  `sccache`) throughout, which is why the "quiet" label means "no load
  generator added by this campaign".

## Deviations (all transcript-visible, none affecting the oracle)

1. `CARGO_TARGET_DIR`/`TMPDIR` were exported once in each shell header
   instead of carrying inline `CARGO_TARGET_DIR=… TMPDIR=…` prefixes per
   command; the cargo process sees the identical environment.
2. `tee … > /dev/null` was used inside the loops (as in Task 1.1) to keep the
   output to one line per run; the per-run logs are unmodified and the
   oracle/`rc` are taken from the same pipeline.
3. `setsid` was used for the CPU hogs so they survived the shell invocations
   between steps; PID capture and per-PID kill were unchanged.
4. `seq -w 1 25` (zero-padded) was used for stable log names
   (`t3-run-01.log` … `t3-run-25.log`); run count and filter are unchanged.
5. The loop echoed `QUIET_PASS=25/25` / `LOAD_PASS=25/25` via
   `tee /dev/stderr` inside a pipeline that was itself `tee`'d, so each of
   those summary lines appears twice in the transcript. It is one duplicate
   print of a single counter, not an extra batch or an extra run.
6. The 2 lane runs started while the 1-minute loadavg was still ~12 (decay
   from the killed hogs) — they are quiet in the sense that no load
   generator was running during them, which is how they are recorded above.

Per-run logs: `/tmp/jms-after-fix/quiet/*.log`, `/tmp/jms-after-fix/load/*.log`,
`/tmp/jms-after-fix/lane/*.log`, `/tmp/jms-after-fix/warmup-*.log`;
batch transcripts `/tmp/jms-after-fix/{quiet,load,lane}*.txt`; audit
`/tmp/jms-after-fix/audit.txt`.
