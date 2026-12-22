# Design: musl-fetch-backoff-budget

## Probe / audit facts (verified against the scripts, pre-fix)

1. `fetch_musl_toolchain` is **byte-identical** in
   `bridges/{jms,cxf,xml}/build-native.sh` (extracted-function md5
   `076938dc` in all three; whole-file diffs are confined to build-phase
   sections below the function). One fix, applied three times.
2. Bug location: after a failed `curl`, the delay cap uses the
   **pre-attempt** remainder:
   `if (( delay > remaining )); then delay=$remaining; fi; sleep "$delay"`.
   `remaining` was computed before the attempt; the attempt may consume
   all of it (`--max-time "${remaining}"`), so the sleep can add up to
   one full backoff period past the budget. With the default schedule
   (top delay 60 s) the worst case is ~660 s against a 600 s budget;
   the 2x structural bound (600 -> 1200) is reachable only via a
   `MUSL_FETCH_DELAYS` override with delays on the order of the budget
   (battery-only today).
3. Header comment (lines ~28-40) documents budget + `MUSL_FETCH_DELAYS`
   schedule; it does not claim a fresh-remainder cap, so code/comment stay
   consistent once the fix lands with a one-line comment addition.
4. Verification vehicle exists and is CI-owned:
   `scripts/tests/musl-fetch-retry-test.sh` (ci.yml:461) sources the
   production functions via `--print-musl-fetch` and asserts jms/cxf/xml
   parity — the pin cannot drift from the real code. It has no
   slow-failing-attempt scenario today. Baseline pre-mission: 7/7 green.
5. No other references to `MUSL_FETCH_*`/`fetch_musl_toolchain` outside
   the three scripts, the battery, and two archived change proposals.

## Approach

**Script fix (identical edit x3).** After the failed `curl` and before
computing the delay:

```sh
elapsed=$((SECONDS - start))
remaining=$((budget - elapsed))
if (( remaining <= 0 )); then
    <existing give-up error path: echo URL/attempt/elapsed, rm -f archive, return 1>
fi
```

then the existing schedule pick, capped at the now-fresh `remaining`.
The top-of-loop check stays (guards the first iteration and any future
edit). No change to `verify_archive`, SHA pin, curl flags, or message
text.

**Bound argument.** Post-fix: every `sleep` is
`<= budget - int(elapsed)`; real wake-up
`<= int(elapsed) + budget - int(elapsed) + 1 = budget + 1` (the +1 is
bash `SECONDS` integer truncation). `curl` consumes at most its
invocation-time remainder, and a failed attempt is followed by at most
one capped sleep, so attempts + sleeps cannot overshoot the budget by a
full backoff period. Practical bound: wall <= budget + ~1s.

**Battery extension (`scripts/tests/musl-fetch-retry-test.sh`).**
- `start_stub_server` gains an optional per-request `delay_secs`
  (default 0): the stub sleeps that long before answering 504 — a slow
  failing attempt, deterministic offline.
- New scenario `t_slow_failure_respects_budget`: always-504 server with
  3 s per-request delay; `MUSL_FETCH_BUDGET_SECONDS=4`,
  `MUSL_FETCH_DELAYS="3 3 3 3"`. A bash `sleep()` function shim (defined
  around the call, `command sleep` forwarded) logs
  `<delay> <SECONDS-at-call>` per invocation. Assertions: rc != 0;
  stderr names URL and `Gave up after N attempt(s)`; archive removed;
  server request count == 1 (no extra attempts); every logged wake-up
  `sec + delay - T0 <= budget + 1`; wall `took <= budget + 2`.
  Two post-fix exit paths exist and both satisfy the assertions:
  (~99 % of T0 alignments) the delay is capped to the fresh 1 s
  remainder and one logged sleep precedes the top-of-loop give-up;
  (~1 %: T0 in the last ~11 ms of a second) the recompute reads
  `elapsed == budget`, and the new post-attempt give-up fires with no
  sleep at all. Accordingly, no assertion may require a logged sleep or
  a `retrying in` line (that would be a ~1 % flake); request count == 1
  and the give-up line are the path-independent pins.
- Pre-fix this scenario fails (stale cap sleeps the full 3 s: wake-up
  6 > 5); post-fix the delay is capped to the fresh 1 s remainder and
  all assertions hold. This is the deterministic before/after evidence.

Scope reading (author's, not a directive): the order's Constraints say
"bridges scripts + openspec change dir", while deliverables 1 and 3 ask
for a runnable in-repo shell-level pin / recorded probe, and bd
rc-isyr4's design field says "add a shell-level test in scripts/tests".
Extending the existing battery is the defensible reconciliation (it is
the existing in-repo harness, CI-owned, so no throwaway probe); the
constraint is read as "no Rust/Java/docs/**". This scope choice is
flagged for the owner in the park report.

## Affected crates

None. Shell scripts + test harness only. Diff must contain zero
`*.rs` / `Cargo.toml` (gate: if one appears, STOP and park).

## Architecture boundaries

No runtime/DSL/component/service boundary is touched: the scripts run
inside the GraalVM CE build container, driven by `cargo xtask
build-{jms,cxf,xml}-bridge`; the change alters only fetch-retry timing
behavior inside an already-failing download.

## Alternatives considered

- Track deadline as absolute `start + budget` and compare against
  `SECONDS` directly — equivalent semantics, larger diff; the
  recompute-in-place edit keeps the variable roles unchanged and is
  easier to review three times.
- Move the cap into `curl --max-time` only (no sleep cap) — removes the
  backoff between a mid-budget failure and the give-up, changes retry
  cadence beyond the bug scope.
- Replace the loop with a `for` over delays — restructures the function,
  invalidates the parity pin diff for no behavioral gain.
