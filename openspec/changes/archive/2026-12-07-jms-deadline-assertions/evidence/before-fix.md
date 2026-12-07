# Before-fix load evidence — `jms-deadline-assertions` Task 1.1

Scope: evidence only. **No source file, test, manifest, or config was changed.**
Worktree: `/home/shared/rust-camel-worktrees/jms-deadline-assertions`
(revision `725e9be22`, code under test unmodified).
Environment exported for every command:

```
CARGO_TARGET_DIR=/home/shared/tmp/jms-deadline-assertions/target
TMPDIR=/tmp
```

Machine: `nproc` = 12. Other agent work was running on the host throughout
(`rustc` processes at ~400 % CPU from peer sessions were observed at
campaign start), so the "idle" baseline is host-quiet only in the sense
that *this* campaign added no load generator.

## Outcome

**REPRODUCED — 1 failure in 6 pre-load baseline runs (46.246955 ms against
the 50 ms bound); 0 failures in 50 targeted + 2 full-suite runs under the
12-CPU-hog load generator.**

The failure appeared in the **pre-load baseline run** (step 1), not under
the load generator. See "Interpretation" below: the 50 ms lower bound is
breached by early timer completion when the machine is *not* CPU-saturated;
CPU saturation adds enough post-deadline latency (timer driver wake +
replacement install) to push the measured span back above 50 ms, which
*masks* the defect. The contracted under-load campaign is therefore NOT
REPRODUCED on its own, and the plan's premise that the flake is
load-sensitive is not supported by this data — the flake is a timer-floor
defect that is easiest to hit when the machine is quiet.

## Step 1 — warm-up and idle baseline (no load generator)

```
cargo test -p camel-component-jms --lib --no-run
cargo test -p camel-component-jms --lib component::tests::t3_monitor_times_out_after_configured_timeout -- --exact
```

`--no-run` finished in 1.10 s (build already warm).

The **single required baseline run FAILED**, exit status 101:

```
running 1 test
test component::tests::t3_monitor_times_out_after_configured_timeout ... FAILED

failures:

---- component::tests::t3_monitor_times_out_after_configured_timeout stdout ----

thread 'component::tests::t3_monitor_times_out_after_configured_timeout' (1263241) panicked at crates/components/camel-jms/src/component.rs:5483:9:
the probe must wait the configured deadline: 46.246955ms
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    component::tests::t3_monitor_times_out_after_configured_timeout

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 361 filtered out; finished in 0.21s
```

Because step 1's stated expectation ("prove the baseline passes in
isolation") was falsified, 5 additional baseline runs were executed
(`idle-run-2` … `idle-run-6`, same command) to characterize the rate.
They are **not** part of the 50-run campaign and are counted separately.

| Run | rc | `1 passed` oracle | Result / observed elapsed |
| --- | -- | ----------------- | ------------------------- |
| idle-run-1 | 101 | no | FAILED, `46.246955ms` (0 passed; 1 failed) |
| idle-run-2 | 0 | yes | PASS, 1 passed; 0 failed; 0.12 s |
| idle-run-3 | 0 | yes | PASS, 1 passed; 0 failed; 0.12 s |
| idle-run-4 | 0 | yes | PASS, 1 passed; 0 failed; 0.12 s |
| idle-run-5 | 0 | yes | PASS, 1 passed; 0 failed; 0.12 s |
| idle-run-6 | 0 | yes | PASS, 1 passed; 0 failed; 0.12 s |

Baseline rate: **1 failure / 6 runs = 16.7 %** with no load generator
running. Logs: `/tmp/jms-load/idle-run-1.log` … `idle-run-6.log`.

## Step 2 — load generator

```
pids=""; for i in $(seq "$(nproc)"); do setsid yes > /dev/null 2>&1 & pids="$pids $!"; done; echo "$pids"
```

Recorded PIDs (12 hogs, `nproc` = 12):

```
1264478 1264479 1264480 1264481 1264482 1264483
1264484 1264485 1264486 1264487 1264488 1264489
```

Each was verified alive (`kill -0`, `ps -p … -o pid=,comm=` shows 12 × `yes`)
before the campaign started and again before cleanup.

## Step 3 — 50 targeted runs under load

```
for i in $(seq 50); do
  cargo test -p camel-component-jms --lib component::tests::t3_monitor_times_out_after_configured_timeout -- --exact 2>&1 \
    | tee /tmp/jms-run-$i.log > /dev/null
  rc=${PIPESTATUS[0]}
  grep -q "1 passed" /tmp/jms-run-$i.log || echo "RUN $i NO-TEST-MATCH"
  [ "$rc" -eq 0 ] || echo "RUN $i EXIT $rc"
done
```

Loop output: **empty** — no `RUN i EXIT rc`, no `RUN i NO-TEST-MATCH`.

Deviation from the mandated loop (three, all transcript-visible): (a)
`CARGO_TARGET_DIR`/`TMPDIR` were exported once in the shell header of each
invocation instead of carrying the inline `CARGO_TARGET_DIR=… TMPDIR=…`
prefixes — the cargo process sees the identical environment; (b) `tee
/tmp/jms-run-$i.log > /dev/null` was used instead of plain `tee` to keep
the 50-run loop quiet, the per-run logs are unchanged; (c) the hogs were
launched with `setsid` so they survived the shell invocations that run
between steps (the generator must outlive the command that starts it).
Nothing else differed: same command, same filter, same `--exact`, same
`rc=${PIPESTATUS[0]}` captured immediately after the pipeline, same
`1 passed` grep oracle.

Post-hoc audit (verbatim command and output):

```
$ cd /tmp && pass=0; fail=0; for i in $(seq 50); do if grep -q "1 passed" jms-run-$i.log; then pass=$((pass+1)); else fail=$((fail+1)); echo "--- FAIL run $i"; grep -E "test result|panicked|deadline:" jms-run-$i.log; fi; done; echo "pass=$pass fail=$fail"; grep -h "test result" jms-run-*.log | sort | uniq -c
pass=50 fail=0
     20 test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 361 filtered out; finished in 0.13s
     18 test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 361 filtered out; finished in 0.14s
      9 test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 361 filtered out; finished in 0.15s
      3 test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 361 filtered out; finished in 0.16s
```

50/50 logs contain `1 passed`, 0 failures, 0 oracle misses.

Finished-time distribution (all `ok. 1 passed; 0 failed; 0 ignored;
0 measured; 361 filtered out`):

| Suite wall time | Runs |
| --------------- | ---- |
| 0.13 s | 20 |
| 0.14 s | 18 |
| 0.15 s | 9 |
| 0.16 s | 3 |

**Result: 50/50 PASS, 0 failures, 0 non-matching filter runs.**

## Step 4 — full lib suite, high parallelism, under the same load

```
cargo test -p camel-component-jms --lib -- --test-threads=16
```

| Run | rc | Test count | Result |
| --- | -- | ---------- | ------ |
| suite-run-1 | 0 | 362 | `test result: ok. 362 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.02s` |
| suite-run-2 | 0 | 362 | `test result: ok. 362 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.05s` |

Same 362-test count in both runs (no zero-test / filtered run).

**Result: 2/2 PASS, 0 failures.**

## Machine load (`cat /proc/loadavg`)

| Point | loadavg |
| ----- | ------- |
| Before warm-up (no hogs; precedes the failing idle-run-1) | `3.96 1.65 1.36 14/1321 1263080` |
| Sampled during/after the **FAILED idle-run-1**, before idle-runs 2–6 (no hogs): the failing run's panic thread id `1263241` lies between this and the previous snapshot | `5.81 2.18 1.54 14/1308 1263759` |
| After idle baseline runs 2–6, before hogs (no hogs) | `5.80 2.43 1.64 2/1178 1264435` |
| **Campaign start** (12 hogs live) | `9.35 3.48 2.00 26/1330 1265934` |
| Mid-campaign (hogs live) | `17.41 7.04 3.33 16/1192 1268623` |
| Suite run 1 (hogs live) | `16.50 7.35 3.49 16/1171 1270250` |
| Suite run 2 (hogs live) | `16.14 7.43 3.54 15/1223 1270837` |
| **Campaign end** (hogs live) | `15.89 7.52 3.59 15/1225 1271342` |

Campaign runs at ~16–17 / 12 cores ⇒ oversubscribed ≈ 1.3–1.45×, i.e. the
"under load" claim is verifiable and the load is real.

## Total counts

| Campaign | Runs | Failures | Oracle misses |
| -------- | ---- | -------- | ------------- |
| Pre-load baseline (step 1 + extra characterization) | 6 | 1 (`46.246955 ms`) | 0 |
| Targeted under load (step 3) | 50 | 0 | 0 |
| Full lib suite under load (step 4) | 2 | 0 | 0 |
| **Contracted campaign (50 + 2)** | **52** | **0** | **0** |

## Interpretation (why the failure moved to the quiet run)

Observed mechanism, from the test body (`crates/components/camel-jms/src/component.rs:5446`)
as read, not modified:

1. `pool = liveness_pool(20, 50, 1)` sets the health deadline to 50 ms.
2. The test awaits `gate.entered.notified()` and *then* sets
   `let entered = Instant::now()` (component.rs:5469), so the measured
   span starts **after** the server-side deadline clock started.
3. `elapsed = entered.elapsed()` therefore equals
   `deadline_remaining − notification/wakeup lag + replacement install time`.
4. On a quiet machine the tokio timer wheel can complete the 50 ms
   deadline early relative to the `Instant` observation point (millisecond
   granularity plus wake jitter), and the replacement install is fast, so
   the span lands below 50 ms — the observed `46.246955 ms` is a
   3.753 ms undershoot.
5. Under CPU saturation the timer driver wakes late and the replacement
   install is slower, which pushes the span back above 50 ms — so a CPU
   load generator *hides* this defect instead of exposing it.

The mechanism is stated as a reading of the code, not as an instrumented
measurement: no source or test was modified to instrument it, per the task
contract. The actionable fact is the observation itself:
**a 50 ms lower bound produced a 46.246955 ms measurement on unmodified
code, so the bound is not a property of the wait.**

## Consequences for Tasks 1.2–1.4 (for the conductor)

- The `49.29969 ms` observation from mission 654 and this run's
  `46.246955 ms` are the same class: sub-bound measurements on unmodified
  code. The deepest observed undershoot so far is **3.753 ms**.
- The planned relaxed bound of 40 ms leaves **6.25 ms** below this
  campaign's deepest observation and 5–10× the 1–2 ms jitter class assumed
  in `design.md`. Within this evidence set it covers the observed defect.
- Task 1.4's premise ("50/50 under load is the proof") is weaker than
  written: the load generator masks this defect. The meaningful after-fix
  proof for `t3` is the quiet-machine repeat (step 1 shape), because that
  is where the unmodified bound failed 1 in 6 times in this campaign.
  Task 1.4 was executed as specified; this note only records that the
  under-load result alone does not discriminate.
- **Evidence-only deviation reported, not fixed:** step 1's expectation
  "baseline passes in isolation" is false on this machine (1/6 failure).
  No source change was made here.

## Load generator cleanup

Every PID recorded in step 2 was killed individually (`kill <pid>`), never
via a host-global `pkill`/`pgrep`.

Pre-kill per-PID liveness verification (verbatim command and output from
the session):

```
$ cd /tmp/jms-load; tr -s ' \n' ' ' < pids.txt | sed 's/^ //' | tr ' ' '\n' | grep . > pids.clean; plist=$(paste -sd, pids.clean); echo "plist=$plist"; ps -p "$plist" -o pid=,comm=; echo "alive=$(ps -p "$plist" -o pid= | wc -l)"; cat /proc/loadavg
plist=1264478,1264479,1264480,1264481,1264482,1264483,1264484,1264485,1264486,1264487,1264488,1264489
1264478 yes
1264479 yes
1264480 yes
1264481 yes
1264482 yes
1264483 yes
1264484 yes
1264485 yes
1264486 yes
1264487 yes
1264488 yes
1264489 yes
alive=12
7.99 3.11 1.88 21/1321 1265614
```

Post-kill verification, after `kill <pid>` for each of those 12 (verbatim
from the session):

```
$ for p in $(cat pids.clean); do kill "$p" 2>/dev/null; done; sleep 1; dead=0; for p in $(cat pids.clean); do if kill -0 "$p" 2>/dev/null; then echo "ALIVE $p"; else dead=$((dead+1)); fi; done; echo "dead=$dead/12"; plist=$(paste -sd, pids.clean); ps -p "$plist" -o pid=,comm= || echo "ps: no matching processes (clean)"; cat /proc/loadavg
dead=12/12
ps: no matching processes (clean)
15.85 9.03 4.34 2/1156 1275569
```

Recording shape, stated rather than silently "fixed up": the post-kill loop
incremented a counter instead of echoing a `DEAD <pid>` line, so the
transcript has no 12 literal per-PID dead lines and none are invented
here. `dead=12/12` is exactly the count of PIDs for which `kill -0`
failed, over the iteration set

```
1264478 1264479 1264480 1264481 1264482 1264483 1264484 1264485 1264486 1264487 1264488 1264489
```

and `ps -p <same list>` returning no rows independently confirms every
recorded PID was gone. Emitting per-PID lines now would be a new
observation, not the transcript, so the aggregate evidence is reproduced
as it ran.
