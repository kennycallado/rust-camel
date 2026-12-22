# Tasks: musl-fetch-backoff-budget

## Bridge scripts & offline battery (single phase)

Single-phase change: pin the budget overshoot with a failing battery
scenario first (task 1.1, red), then land the identical function edit in
all three bridge scripts (task 1.2, green). Carry-overs from the blessed
spec/design: no assertion may require a logged sleep or a `retrying in`
line; `T0` is `$SECONDS` captured immediately before the
`ensure_musl_archive` call; `unset -f sleep` right after that call,
before any assertion return; the script header comment edit must be
byte-identical across all three scripts (it sits outside both parity
pins); task order is red-before-green so the pre-fix FAIL line is
recorded as reproduction evidence (bd rc-isyr4). The battery's slow stub
server behind real curl is the in-repo equivalent of the bd design
field's "a stub curl that sleeps".

### Task 1.1: Battery — slow-failing-attempt scenario (red pin)

**Files:**
- `scripts/tests/musl-fetch-retry-test.sh` (modified)

**Steps:**
1. In the header comment block (lines 1-17), add one sentence after the
   parity sentence: the battery also pins the fetch budget against slow
   failing attempts (bd rc-isyr4): a per-request server stall turns each
   504 into a slow failure, and the harness logs every `sleep` the
   production function issues.
2. Extend the stub server: `start_stub_server` gains an optional third
   parameter `delay_secs` (default `0`, callers unchanged); pass it to
   `stub_server.py` as a 4th argv and in `do_GET` run
   `time.sleep(delay)` before the `count <= fail_first` branch so the
   stall applies to every answered request (504 and 200 alike). Bump the
   client readiness loop only if needed (it polls on the port file, not
   request timing — no change expected).
3. Define a scenario-local `sleep` shim inside
   `t_slow_failure_respects_budget`, AFTER `start_stub_server` returns
   (the readiness loop inside `start_stub_server` itself sleeps 0.1 in
   a polling loop — if the shim or `SLEEP_LOG` existed before that
   call, the poll sleeps get logged and the `0.1` line later aborts
   assertion (e)'s arithmetic with `invalid arithmetic operator`).
   The shim is a bash function named `sleep`, which shadows PATH
   lookup for the sourced production function:
   ```bash
   sleep() {
     printf '%s %s\n' "$1" "$SECONDS" >> "$SLEEP_LOG"
     command sleep "$@"
   }
   ```
   with `SLEEP_LOG="$WORK/sleep-args.log"` created empty via
   `: > "$SLEEP_LOG"` (NOT `rm -f` — the file must exist even on the
   no-sleep exit path, or the `done < "$SLEEP_LOG"` redirect prints a
   bash "No such file" line into an otherwise passing run) — both set
   before the `ensure_musl_archive` call.
4. Add test function `t_slow_failure_respects_budget` (placed after
   `t_gives_up_after_budget`, registered in the `tests` array in the
   same position):
   - `start_stub_server 1000000 "$FIXTURE_PAYLOAD_FILE" 3` (always 504,
     3 s stall per request)
   - THEN the step-3 shim definition and `: > "$SLEEP_LOG"`
     (immediately after the `start_stub_server` line, before anything
     else in the function body)
   - `reset_scenario_env`, then override:
     `MUSL_FETCH_BUDGET_SECONDS="4"`, `MUSL_FETCH_DELAYS="3 3 3 3"`
   - `local t0=$SECONDS` (this is T0), then invoke
     `ensure_musl_archive` with stdout/stderr redirected to
     `$WORK/out.log` / `$WORK/err.log` exactly like the sibling tests,
     capture `rc`
   - IMMEDIATELY after the call (before any assertion can `return 1`):
     `unset -f sleep`; then `local took=$((SECONDS - t0))`
   - Assertions, in order, all path-independent (NO assertion on a
     logged sleep or on a `retrying in` line — the ~1 % no-sleep exit
     path must also pass):
     a. `rc -ne 0`: a budget of slow 504s must fail
     b. `err.log` contains the URL and matches
        `Gave up after [0-9]+ attempt\(s\)` and contains `4s budget`
        (same grep style as `t_gives_up_after_budget`)
     c. `$ARCHIVE` does not exist (partial archive removed)
     d. `request_count` equals `1` (no extra attempts — the capped
        sleep or the immediate give-up both yield exactly one request)
     e. For every `delay sec` line in `$SLEEP_LOG` (may be empty on the
        no-sleep path): if-guarded arithmetic in the sibling style of
        `t_gives_up_after_budget`'s `took` check, NOT a bare `(( ))`:
        ```bash
        local budget=4 delay sec wake
        while read -r delay sec; do
          wake=$((sec + delay - t0))
          if (( wake > budget + 1 )); then
            FAIL_DETAIL="scheduled wake-up ${wake}s crosses budget+1 (5)s"
            return 1
          fi
        done < "$SLEEP_LOG"
        ```
        (`local budget=4` mirrors the scenario's
        `MUSL_FETCH_BUDGET_SECONDS=4`; without it the snippet's
        arithmetic aborts under the battery's `set -u` with
        `budget: unbound variable` — the scheduled wake-up must not
        cross `budget + 1s`, the bash `SECONDS` integer-truncation
        slack)
     f. `(( took <= budget + 2 ))` (wall-clock bound with slack;
        violation message names `took`)
   - `stop_stub_server` at the end (sibling-test convention)
5. Run the battery and RECORD the red evidence:
   `{ bash scripts/tests/musl-fetch-retry-test.sh; echo "exit=$?"; } > openspec/changes/musl-fetch-backoff-budget/evidence/prefix-red.txt 2>&1`
   (create the `evidence/` dir first; capturing the exit code makes the
   red shape self-describing). Expect in that file: exactly
   `FAIL: t_slow_failure_respects_budget` (the wake-up assertion, e.g.
   `scheduled wake-up 6s crosses budget+1 (5)s`) with the other 7 tests
   passing, summary `7 passed, 1 failed`, `exit=1`.

**Tests:** (executable spec)
- `t_slow_failure_respects_budget`: always-504 stub server with 3 s
  per-request stall, `MUSL_FETCH_BUDGET_SECONDS=4`,
  `MUSL_FETCH_DELAYS="3 3 3 3"`, sleep shim logging `<delay> <SECONDS>`
  → run `ensure_musl_archive` once → assert rc≠0, URL + `Gave up after
  N attempt(s)` + `4s budget` in stderr, archive gone, request count 1,
  every logged wake-up `sec+delay-t0 <= 5`, `took <= 6`. Pre-fix
  expectation: FAIL with wake-up 6 > 5 (stale cap sleeps the full 3 s).
  Post-fix (task 1.2): PASS on both exit paths. Command:
  `bash scripts/tests/musl-fetch-retry-test.sh`
- Regression: all 7 existing tests unchanged and passing with the
  default (0-delay) stub server. Command:
  `bash scripts/tests/musl-fetch-retry-test.sh` (their PASS lines).

**Acceptance:**
- `bash scripts/tests/musl-fetch-retry-test.sh` shows the 7 existing
  tests PASS and exactly the new test FAIL, exit 1
- `evidence/prefix-red.txt` committed with that output (it feeds the
  conductor's park report, which must also name
  `scripts/tests/musl-fetch-retry-test.sh` as the owner-confirmed
  scope choice)
- `bash -n scripts/tests/musl-fetch-retry-test.sh` exits 0

- [x] 1.1

### Task 1.2: Fix `fetch_musl_toolchain` — fresh-remainder cap ×3 (green)

**Files:**
- `bridges/jms/build-native.sh` (modified)
- `bridges/cxf/build-native.sh` (modified)
- `bridges/xml/build-native.sh` (modified)

**Steps:**
1. In `bridges/jms/build-native.sh`, inside `fetch_musl_toolchain`,
   immediately after the `curl ... return 0` block:
   ```sh
   if curl -fSL --retry-all-errors --connect-timeout 30 \
       --max-time "${remaining}" -C - -o "${archive}" "${url}"; then
       return 0
   fi
   ```
   and BEFORE the `if (( attempt <= ${#delays[@]} ))` schedule pick,
   insert the recompute + immediate give-up (indent 8 spaces, matching
   the loop body; the give-up block duplicates the existing top-of-loop
   error block verbatim — same two `echo` lines, same `rm -f`, same
   `return 1`):
   ```sh
   # rc-isyr4: the pre-attempt `remaining` is stale here — a slow
   # failing attempt may have consumed it. Recompute before capping
   # the backoff: give up immediately on a spent budget, and cap the
   # sleep at the fresh remainder so the wake-up cannot cross the
   # budget (+1 s integer-truncation slack).
   elapsed=$((SECONDS - start))
   remaining=$((budget - elapsed))
   if (( remaining <= 0 )); then
       echo "ERROR: musl toolchain download failed from ${url}" >&2
       echo "  Gave up after ${attempt} attempt(s): ${elapsed}s elapsed against a ${budget}s budget." >&2
       rm -f "${archive}"
       return 1
   fi
   ```
   The existing `if (( delay > remaining )); then delay=$remaining; fi`
   cap line is NOT edited — with the recompute above it now caps at the
   fresh remainder. The top-of-loop recompute and give-up stay
   untouched.
2. In the same script's header comment (the paragraph at lines ~28-40
   documenting the budget/schedule), append one sentence after the
   "On exhaustion" sentence:
   `After a failed attempt the elapsed/remaining pair is recomputed and
   the backoff sleep is capped at the fresh remainder (rc-isyr4): the
   schedule cannot wake past the budget (+1 s integer-truncation
   slack), and a spent budget gives up immediately without sleeping.`
3. Apply steps 1 and 2 BYTE-IDENTICALLY (same lines, same comment text)
   to `bridges/cxf/build-native.sh` and `bridges/xml/build-native.sh`.
   The three `fetch_musl_toolchain` functions must remain
   byte-identical (md5-equal) and the header sentence must be
   identical — verify with:
   ```sh
   for f in jms cxf xml; do awk '/^fetch_musl_toolchain\(\)/,/^}/' bridges/$f/build-native.sh | md5sum; done
   diff <(sed -n '28,45p' bridges/jms/build-native.sh) <(sed -n '28,45p' bridges/cxf/build-native.sh)
   diff <(sed -n '28,45p' bridges/jms/build-native.sh) <(sed -n '28,45p' bridges/xml/build-native.sh)
   ```
   (line range covers the comment paragraph; adjust if the preceding
   diffs shift it — the requirement is identical comment text in all
   three, not identical line numbers, since the files diverge below.)
4. Run `bash -n` on all three scripts.
5. Run the battery: `bash scripts/tests/musl-fetch-retry-test.sh` —
   expect `8 passed, 0 failed` (new test green on either exit path, all
   7 regression tests green, cxf/xml parity tests confirm the function
   printout stayed byte-identical).
6. Confirm diff scope:
   `git diff --name-only` lists ONLY the three build-native.sh scripts
   and `scripts/tests/musl-fetch-retry-test.sh` (the change dir is
   untracked at this point — confirm it with `git status --short`, which
   additionally shows `openspec/changes/musl-fetch-backoff-budget/**`).
   Zero `*.rs` and zero `Cargo.toml` entries: run
   `git diff --name-only | grep -cE '\.rs$|Cargo\.toml'` standalone
   (grep -c prints 0 and exits 1 — do NOT chain it under `&&`); output
   must be `0`. If non-zero, STOP and report instead of continuing.

**Tests:** (executable spec)
- `t_slow_failure_respects_budget` (from task 1.1) flips to PASS.
  Command: `bash scripts/tests/musl-fetch-retry-test.sh` →
  `8 passed, 0 failed`, exit 0.
- Function parity: the `awk`-extracted `fetch_musl_toolchain` md5 is
  identical across jms/cxf/xml (command in step 3), and the battery's
  `t_cxf_function_parity` + `t_xml_function_parity` PASS.
- Syntax: `bash -n bridges/{jms,cxf,xml}/build-native.sh` each exits 0.

**Acceptance:**
- Battery 8/8 green, exit 0
- The three functions md5-equal; header comment sentence identical ×3
- `bash -n` clean on all three scripts
- Diff scope confirmed: only the three scripts + battery + change dir;
  zero `*.rs`/`Cargo.toml`
- Retry-count semantics unchanged (`t_retries_until_success` and
  `t_gives_up_after_budget` still pass), SHA-pin path untouched
  (`t_sha_mismatch_aborts`, `t_cache_hit_skips_download`,
  `t_ci_cache_key_sync` still pass)

- [x] 1.2
