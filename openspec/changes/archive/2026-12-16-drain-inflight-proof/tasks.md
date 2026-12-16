# Tasks: drain-inflight-proof

Single-phase change. Design authority: e_opus ruling 2026-12-15
(`.opencode/fleet/inbox/reference/ruling-eopus-rc-t1x40-2026-12-15.md`);
the route/parent/assertion contract below is the ruling's Q2 design with the
two probe-verified additions recorded in `design.md` (`convert_body_to:
text`; post-ack 2 500 ms gate-write delay). Evidence environment for every
task: `CARGO_TARGET_DIR=/home/shared/tmp/drain-inflight-proof/target`,
`TMPDIR=/home/shared/tmp`, `SCCACHE_CACHE_SIZE=12G`, worktree
`/home/shared/rust-camel-worktrees/drain-inflight-proof`, repo root
`/home/kenny/dev/rust-camel`.

## camel-cli (compiled_artifact_test.rs)

### Task 1.1: Event-gated HTTP drain test

**Files:**
- `crates/camel-cli/tests/compiled_artifact_test.rs` (modified)

**Steps:**
1. Replace the body of `drain_inflight_flow()` (the flow behind
   `route_server_drains_inflight_request`, file lines ~3101-3161 at base
   `8c1bf87fb`) with the event-gated flow below, and REWRITE both stale doc
   comments — `drain_inflight_flow`'s ("slow doc (3 s delay route) …
   SIGTERM mid-delay") and `route_server_drains_inflight_request`'s ("≈0 s
   into the 3 s delay … 10 s drain budget") — to the event-gated mechanism
   (gate dir, embedded 8000 ms budget, post-ack gate write). Keep:
   `DRAIN_TEST` const, `child_guard()` + `with_bind_race_retry(drain_inflight_flow)`
   on the `#[test]`, `--report drain.json`, the completed-report assertion.
   The test keeps its name and its `route_server` filter membership.
2. DELETE `fn slow_rest_doc` entirely: its only code caller is
   `drain_inflight_flow` (the body this task replaces), so leaving it in
   place would be an unused `dead_code` item and fail the `-D warnings`
   clippy acceptance. Reword the two doc comments that LINK to it —
   `backpressure_rest_doc`'s and `ws_slow_doc`'s — to describe their step
   chain inline, so no dangling intra-doc link remains. `backpressure_rest_doc`
   itself stays untouched (the backpressure flow keeps its 200 ms
   kernel-stall delay).
3. Add `fn gate_rest_doc(port: u16, gate_dir: &Path) -> String`: same REST
   shell (`/api` base, `GET /slow` → `direct:slow`), route steps exactly
   `log: "slow-enter"` → `poll_enrich: {uri: "file:<gate_dir>?fileName=gate&delay=100", timeout: 20000}`
   → `convert_body_to: text` → `log: "slow-exit"`. NO `delay` step.
4. Add `const DRAIN_CONFIG_TOML: &str = "drain_timeout_ms = 8000\n";` and
   `fn compile_and_deploy_listener_config(doc: &str, config_toml: Option<&str>)
   -> Result<(TempDir, PathBuf), String>`: identical to
   `compile_and_deploy_listener_files` for the single `rest.yaml` doc, plus
   writing `Camel.toml` with `config_toml` when `Some` and invoking
   `compile_full(src, "rest.yaml", "rest.bin", &[], Some("Camel.toml"), &[])`
   (plain `compile` when `None`).
5. Add `fn http_get_with_read_timeout(port: u16, path: &str, read_timeout:
   Duration) -> Option<(u16, String)>`: the existing `http_get` body with
   `set_read_timeout(Some(read_timeout))`; make `http_get` delegate to it
   with `Duration::from_secs(5)`.
6. The new flow, in order: `free_port()` → dedicated gate tempdir
   (`tempfile::Builder::new().prefix("camel-drain-gate-").tempdir_in(fixture_root())`)
   → compile+deploy `gate_rest_doc` with `Some(DRAIN_CONFIG_TOML)` →
   `spawn_child(DRAIN_TEST, deploy, artifact, &["--report", "drain.json"], &[])`
   → `spawn_drained` → wait `context started` 60 s → request thread
   (`http_get_with_read_timeout(port, "/api/slow", Duration::from_secs(35))`
   via mpsc) → `wait_for_marker_tight` `slow-enter` 20 s →
   `send_signal(&child.0, "-TERM")` → `wait_for_drained_marker`
   `Received SIGTERM` 20 s → `thread::sleep(Duration::from_millis(2500))`
   with the line comment `// allow-test-sleep: M2-determinism gate delay
   (mission 731 / bd rc-t1x40): drain_timeout_ms=1000 must find the
   exchange still in flight when the 1 s budget expires` → write the gate
   file
   `<gate_dir>/gate` with
   `format!("drain-gate-{}", SystemTime::now().duration_since(UNIX_EPOCH).expect("clock before epoch").as_nanos())`,
   propagating write errors with `?` (a bare `.map_err(...)` without `?`
   leaves a `#[must_use]` unused Result and fails `-D warnings`) →
   `rx.recv_timeout(Duration::from_secs(35))` must be
   `Ok(Some((200, body)))` with `body == gate_value` (exact equality) →
   `wait_exit_code(&mut child, Duration::from_secs(30))` == 0 → read
   `drain.json`, trimmed content equals `COMPLETED_ROUTE_REPORT`. Every
   failure path returns `Err` carrying `drained.captured()` (bind-race
   signature propagates to the retry wrapper).
7. There must be NO timestamp parsing, NO ordering-window constant, and NO
   `Received SIGTERM`/`slow-exit` timestamp comparison anywhere in the flow
   (ruling assertion (c)).

**Tests:**
- `route_server_drains_inflight_request`: setup — compiled artifact from
  `gate_rest_doc` with embedded `drain_timeout_ms = 8000`, boot confirmed
  via `context started`; act — GET `/api/slow` on a thread, wait
  `slow-enter` (20 s), SIGTERM, wait `Received SIGTERM` (20 s), sleep
  2 500 ms, write gate file with fresh value; assert — response is
  `Ok(Some((200, body)))` with `body == gate_value` exactly, exit code 0
  within 30 s, `drain.json` trimmed equals
  `{"kind":"route","status":"completed","error":null}`. command:
  `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_artifact_test route_server_drains_inflight_request -- --exact route_server_drains_inflight_request`;
  expected GREEN (feasibility probe already proved this shape 3/3
  isolated: 5.5/7.8/8.4 s, scratch diff
  `/home/shared/tmp/drain-inflight-proof/probe-scratch.diff`).
- Regression guard: `backpressure_rest_doc` flow unchanged —
  `route_server_drains_backpressured_client` stays green (same target,
  `--exact route_server_drains_backpressured_client`).
- Boot latch guard: the 1.2 boot-latch test from `9c4258a40` stays green —
  run `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_artifact_test --exact route_server_second_signal_force_exits` (the sibling in the same
  signal family must not regress).

**Acceptance:**
- The exact-test command above exits 0, twice consecutively (isolated
  stability, no retries between them — two separate invocations).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-cli -- -D warnings` exits 0.
- `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec -- -D warnings` exits 0.
- `cargo xtask lint-test-sleep` exits 0 (the 2 500 ms sleep carries
  `// allow-test-sleep:` with a non-empty reason).
- `cargo xtask lint-unwrap` exits 0 (no `unwrap()` outside tests' existing
  inventory; use `expect("…")`).
- `git diff --stat` shows ONLY `crates/camel-cli/tests/compiled_artifact_test.rs`
  modified.

- [x] 1.1

### Task 1.2: Red-side run on the pre-fix reference

**Files:**
- `/home/shared/tmp/drain-inflight-proof/red-side/` (new, scratch — never
  committed)

**Steps:**
1. Create scratch worktree:
   `git -C /home/kenny/dev/rust-camel worktree add --detach
   /home/shared/tmp/drain-inflight-proof/red-side-wt 4d4afc035` (pre-fix
   reference: parent of `a7a194ee2`, the "None cliffs" fix named by bd
   rc-t1x40; record the exact SHA used in the park report).
2. Apply Task 1.1's committed test diff onto it:
   `git -C /home/shared/tmp/drain-inflight-proof/red-side-wt cherry-pick --no-commit <task-1.1-commit-sha>`,
   then build with
   `CARGO_TARGET_DIR=/home/shared/tmp/drain-inflight-proof/red-side-target`.
   If cherry-pick conflicts (helpers moved), hand-apply the flow with the
   same semantics and record the adaptation; the hand-apply MUST also port
   `wait_for_drained_marker` (the 14-line bounded poll helper — it does not
   exist at `4d4afc035`, it was added by `a7a194ee2`, the very commit the
   red side predates; `compile_full` there already has the 6-arg
   config/profiles signature, and `spawn_child`/`child_guard`/
   `wait_for_marker_tight`/`send_signal`/`fixture_root`/
   `COMPLETED_ROUTE_REPORT` all exist).
3. Adapt the 727 evidence runner
   (`/home/shared/tmp/route-server-timing/run_shape_hardened.sh`) into
   `/home/shared/tmp/drain-inflight-proof/red-side/run_shape.sh`: same
   shape D parameters (10 busy-loop hogs, `taskset -c 0-1`, full
   compiled_artifact target, `-- --test-threads=12`, concurrency monitor
   sidecar), pointing WORKDIR at the red-side worktree, LOG at
   `/home/shared/tmp/drain-inflight-proof/red-side/red-fulld-N.log`,
   `CARGO_TARGET_DIR=/home/shared/tmp/drain-inflight-proof/red-side-target`.
4. Run iterations up to a bounded 6 (each counts); stop at the FIRST red.
   Contaminated runs (sidecar sees foreign concurrency) are renamed and
   re-run, not counted as the red.
5. Copy the red log (and `.conc` sidecar) to
   `/home/shared/tmp/drain-inflight-proof/red-side/`; keep it for the park.

**Tests:**
- Red-side run: setup — pre-fix code `4d4afc035` + the new event-gated
  test, run-D-grade squeeze; act — iterate shape-D runs; assert — at least
  one run exits non-zero with the drain flow's `Err` (assertion (a) red:
  `got None`, `503`, empty-body mismatch, or the parent's
  ack/slow-enter bound), log + exit code recorded. command:
  `bash /home/shared/tmp/drain-inflight-proof/red-side/run_shape.sh 1`;
  expected RED on at least one iteration within the bound.

**Acceptance:**
- The red log exists with the failing-test name and the flow's `Err` text;
  the exit code is recorded in the park report together with the exact
  pre-fix SHA.
- The scratch worktree and its target dir are removed after the evidence is
  copied out (`git worktree remove --force`, `rm -rf red-side-target`).
- If NO red appears within 6 iterations: DO NOT weaken the test; park the
  mission with the 6 green logs and the measured data (mission constraint).
- JOINT RESOLUTION with Task 1.4 (read before running 1.4): the pre-fix
  runtime equals the mission branch's runtime (the 727-era fixes are
  test-only and never landed; verified: zero drain-path src drift between
  `4d4afc035` and the branch base). The red side therefore adds
  PROVENANCE per ruling Q2.5, not runtime differential power — a 1.2 red
  proves the drain defect is alive and fulld runs in 1.4 may red for the
  same reason. Red in 1.2 + red in 1.4 ⇒ park per the mission rule with
  the honest-red evidence and file the camel-http drain bd as a separate
  ticket (ruling Q2.6 posture; this is a SUCCESS outcome of the protocol,
  not a plan failure). Green-only 1.2 ⇒ park with the 6 logs (detection
  power under load unproven). Neither branch of this contingency is a
  plan failure; weakening the test is the only forbidden move.

- [x] 1.2

### Task 1.3: Mutation proofs (M2 + drop probe)

> EXECUTION RECORD (mission 731): M2 RED on run 1 — `drain_timeout_ms=1000`
> → exit 101, assertion (a) `got Some((503, "Service Unavailable"))`,
> artifact log `Drain timeout — cancelling 1 lingering exchange(s)`
> (log `mutations/m2.log`). The plan's original drop-probe site
> (`settle_all` no-op) is a valid NEGATIVE result: green 3/3 — `settle_all`
> only bounds the socket-write settle, not in-flight delivery, so noop'ing
> it does not create the defect and the test correctly stays green
> (robustness evidence, `mutations/drop*.log`). CORRECTED drop-probe site
> (RED on run 1): `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:829`
> route-stop drain budget → `std::time::Duration::ZERO` (pipeline cancel
> token fires while the exchange is in flight = "in-flight request dropped
> at shutdown") → exit 101, assertion (a)
> `got Some((503, "Service Unavailable"))`, mutant fired
> `remaining_in_flight=1` (log `mutations/drop2.log`). Scratch worktrees
> and targets removed; mission worktree clean.

**Files:**
- `/home/shared/tmp/drain-inflight-proof/mutations/` (new, scratch — never
  committed)

**Steps:**
1. M2 — budget mutation: in a scratch worktree created FROM THE MISSION
   BRANCH's implementation commit (the constant does not exist on `main` —
   `git -C /home/shared/rust-camel-worktrees/drain-inflight-proof worktree
   add --detach /home/shared/tmp/drain-inflight-proof/m2-wt HEAD`, recording
   the HEAD SHA in the park report), change
   `DRAIN_CONFIG_TOML` to `"drain_timeout_ms = 1000\n"`, rebuild, run the
   drain test isolated. Record exit code + the failing assertion text
   (expected: assertion (a) red, `got Some((503, "Service Unavailable"))`
   per the archived M2 evidence, or `got None`). Revert the worktree
   (remove it).
2. Drop probe — runtime mutation: in a scratch worktree created the same
   way (detached at the mission HEAD), edit
   `crates/components/camel-http/src/lib.rs` `ServerRegistry::settle_all`
   (line ~1299; signature
   `pub async fn settle_all(&'static self, budget: std::time::Duration) -> usize`)
   to return `0` immediately without waiting (rename the parameter
   `_budget` so clippy stays clean). Rebuild, run the drain test isolated.
   Record exit code + failing assertion (expected: assertion (a) red —
   likely the request-side bound "never completed" or `got None`, the
   defect this test exists to catch). Revert the worktree entirely; NO src
   change lands on the branch.
3. If a mutation does NOT red on the first isolated run, run it twice more;
   if it still greens, STOP and park with both logs — a mutation that
   cannot red means the test cannot catch the defect (blocking finding,
   not a retry loop).

**Tests:**
- M2: setup — the new test with `drain_timeout_ms = 1000`; act — isolated
  run; assert — non-zero exit with assertion (a) failed. command:
  `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_artifact_test route_server_drains_inflight_request -- --exact route_server_drains_inflight_request`
  in the M2 worktree; expected RED.
- Drop probe: setup — `settle_all` mutated to a no-op wait; act — isolated
  run; assert — non-zero exit with assertion (a) failed. command: same, in
  the drop-probe worktree; expected RED.

**Acceptance:**
- Both mutation exit codes and assertion texts recorded in the park report,
  with the exact mutation sites named (config constant value; settle_all
  body).
- `git -C` the mission worktree shows NO diff on
  `crates/components/camel-http/src/lib.rs` and NO diff on the config
  constant after both proofs (`git status --short` clean apart from
  committed change artifacts).

- [x] 1.3

### Task 1.4: 23-run load evidence

**Files:**
- `/home/shared/tmp/drain-inflight-proof/evidence/` (new, scratch — logs
  kept, never committed to the branch)

**Steps:**
1. Adapt `run_shape_hardened.sh` into
   `/home/shared/tmp/drain-inflight-proof/evidence/run_shape.sh` against
   the MISSION worktree and
   `CARGO_TARGET_DIR=/home/shared/tmp/drain-inflight-proof/target`, with
   the three shapes verbatim from the 727 protocol: D = 10 hogs,
   `taskset -c 0-1`, full target, `-- --test-threads=12`; A = 8 hogs,
   `taskset -c 0-3`, `route_server` filter, `-- --test-threads=4`; C =
   10 hogs, `taskset -c 0`, `route_server` filter, `-- --test-threads=4`.
   Keep the pre-run serialization wait (foreign cargo processes) and the
   concurrency sidecar monitor.
2. Run 3 × D, 10 × A, 10 × C, in that order, numbered logs
   `evidence/fulld-N.log`, `evidence/fama-N.log`, `evidence/famc-N.log`.
   Every run counts: NO retries of a red run. A contaminated run (sidecar
   foreign concurrency) is renamed per the 727 convention and re-run
   (contamination is not a red).
3. Before the sweep: `df -h /home/shared` must show >= 55 G available;
   check no foreign cargo is flying (mission 730 may be concurrent — the
   pre-run wait handles it; one gate sweep at a time).
4. Note-only: record whether `route_server_drains_inflight_ws_exchange`
   red or raced in any run (out of scope; input for a separate ticket).

**Tests:**
- Evidence sweep: setup — Task 1.1 committed on the mission branch; act —
  the 23-run protocol; assert — ALL 23 runs exit 0 and every
  `route_server_drains_inflight_request` line inside them reports `ok`.
  command: `bash /home/shared/tmp/drain-inflight-proof/evidence/run_shape.sh D|A|C N`;
  expected: 23 × exit 0. ANY clean red parks the mission with the log and
  measured data.

**Acceptance:**
- 23 logs exist with `RESULT run-* exit=0` lines; the park report lists
  every log path with its exit code and duration.
- WS drain test race note recorded (even if the answer is "never raced").

- [x] 1.4

### Task 1.5: Gate sweep and park report

**Files:**
- `/home/kenny/dev/rust-camel/.opencode/fleet/inbox/drain-inflight-proof-parked.json` (new — the park)

**Steps:**
1. Run the mission's named gates from the worktree, recording exit codes:
   `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast`
   · `cargo clippy -p camel-cli -- -D warnings` ·
   `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec -- -D warnings`
   · `cargo fmt --check --all` · `cargo xtask lint-test-sleep` ·
   `cargo xtask lint-unwrap` · `cargo xtask lint-unbounded-wait` ·
   `cargo xtask lint-context-citations` ·
   `openspec validate drain-inflight-proof --type change`.
2. Re-run `openspec status --change drain-inflight-proof --json`; confirm
   all tasks complete.
3. Write the park JSON (ABSOLUTE path — the fleet inbox): feasibility
   verdict (probe 3/3 + the two design additions), the new route + parent
   sequence diff summary, the red-side run (pre-fix SHA, log path, exit
   code, signature), M2/drop mutation evidence (site, exit code),
   the 23-run log list with exits and durations, the WS-drain note, and
   the gate table.
4. Delete `/home/shared/tmp/drain-inflight-proof/target` (mission disk
   rule) after the park is written. Keep the evidence logs and
   `/home/shared/tmp/route-server-timing/` untouched.
5. Do NOT merge, push, archive, or close bd rc-t1x40 — the park is the
   merge-gate request.

**Tests:**
- Gate table: each named gate command above; assert exit 0 (or an
  explicitly recorded pre-existing-failure exemption with bd follow-up);
  `openspec validate` must be exit 0 with `skip_specs: true` honored.

**Acceptance:**
- Park JSON exists at the absolute path with all sections filled and every
  gate exit code recorded.
- Mission worktree left on `feature/drain-inflight-proof` with all work
  committed (`git status --short` clean).

- [x] 1.5
