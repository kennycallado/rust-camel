# Design: watch-macos-startup-pass

bd rc-dt6wl · CI run 51579165438 · macOS job 159416609921 · step
`Smoke (camel-core lib)` (`cargo test -p camel-core --lib`, macos-latest,
default test threads).

## Probe (deliverable 1)

### Question

Why does macOS observe `pass_baseline == 1` in
`one_edit_runs_exactly_one_pass_over_65_folders` before any edit? Is it a
legitimate startup event class, or a product loop regression? Where does the
idle ack land relative to that pass, and does the quiet-window invariant
(zero counter movement after drained) still hold?

### What the CI evidence proves — and what it does not

The failure (`left: 1, right: 0` at `reload_watcher.rs:5080`) proves exactly
one thing: by the time the test read `pass_baseline` after its first-idle-ack
gate, `pass_count` was 1. It does NOT prove which event delivery caused the
pass, whether the pass preceded or followed ack1, whether that watcher
instance settled afterwards, or which FSEvents mechanism fired. The sibling
settle test passing in the same run shows a DIFFERENT watcher instance (own
tempdir, own stream) saw no post-drain movement; it says nothing about the
failing watcher. Everything below from "Delivery hypotheses" onward is
mechanism reconstruction, labelled as hypotheses: all are consistent with the
evidence; CI logs cannot distinguish them.

### Established mechanism facts (source-verified, not hypothetical)

**Test side** (`crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`,
all refs at main `e0dde4d19`):

- `seed_65_route_folders` (:4932) writes 65 `dNN/route.yaml` files into the
  temp root BEFORE the watcher exists.
- `spawn_idle_watch_watcher` (:4885) builds a real `notify::RecommendedWatcher`
  (`notify::Config::default()`, :4920-4923) watching `vec![root]`
  recursively (:283-287), passes the test-only idle seam `Some(idle_tx)`,
  debounce 20 ms, and returns after the ready barrier.
- The failing assertions (:5076-5084): wait for the FIRST idle ack
  (`idle_rx.borrow().0 >= 1`), then require `pass_baseline == 0` (:5080) and
  `discovery_baseline == 0` (:5081-5084) absolutely.

**Event channel and overflow** (:266-273): the queue is a bounded
`mpsc::channel::<notify::Result<Event>>(64)`; `forward_watch_event`
(:1342-1370) drops kind-rejected events at source, queues create/modify/
remove and watcher errors, and on a full queue (or a rescan notice) stores
`overflow_flag` + wakes the loop — never queues.

**Idle ack semantics** (`run_reload_loop`, :861-908): the quiesce timer is a
fixed 50 ms; the ack fires only when the loop has received NO event for a
whole quiesce window AND `overflow_flag` is clear (:899-908). `ack_sent` is
per-outer-iteration (:862) and sticky until a queued message arrives
(:921-923) or an overflow wake fires (:882-888) — so on a fully quiet start
the ack fires exactly once and the counter plateaus; a new ack requires a new
event epoch (a batch or recovery that re-iterates the outer loop).

**Recovery path** (:816-850): when the outer top's `overflow_flag.swap`(
:808-814) returns true, the loop runs ONE full recovery pass — `reload_pass()`
+ `publish_script_sources` + dev-map refresh + pending dispatch — and
increments `pass_count` (via publish) and `discovery_count` (the reload pass
itself calls `discover()`, :314-323 "Route-file reload pass: discovery +
diff + action execution"). Classified batches run the same pass machinery
(:999-1025), once per batch.

**notify 8.2.1 FSEvents backend** (pinned by `Cargo.lock` `notify 8.2.1`,
`src/fsevent.rs`): stream config `since_when = kFSEventStreamEventIdSinceNow`,
`latency = 0.0`, `flags = FileEvents | NoDefer` (:299-302); callback
translation is per-file precise (:570, `translate_flags(flag, true)`);
`kFSEventStreamEventFlagMustScanSubDirs` → `EventKind::Other` + `Flag::Rescan`
(:115-126) → `Event::need_rescan()`; `HistoryDone` filtered (:107-110);
content writes map to `Modify(ModifyKind::Data(DataChange::Content))` — a
CRMR kind (`is_reload_kind`, :1263-1268 accepts Create|Modify|Remove).

### Delivery hypotheses (reconstruction; CI cannot distinguish them)

All three start from the same root: the test seeds 65 route files
milliseconds before watcher registration, and the stream's `SinceNow` cursor
is sampled host-globally at stream start — if the host-wide FSEvents store
has not committed those writes yet, the stream surfaces them at start.

- **H1 — per-file startup flush** (cursor behind, backlog still per-item
  representable): `Modify(Data(Content))` events for the freshly written
  `dNN/route.yaml` paths → CRMR-pass → classified `RouteFile` batch(es)
  (:1319-1325) → at least one debounced reload pass.
- **H2 — coalesced backlog notice**: `MustScanSubDirs` → `Flag::Rescan` →
  rescan lane → pending flag → outer-top swap → one `Flag::Rescan` recovery
  pass (a mechanism the frozen spec explicitly defines).
- **H3 — channel overflow from the flush** (expert-added): 65 eligible
  deliveries can arrive before the consumer drains them; the queue holds 64
  (:266), so the 65th `try_send` fails → overflow flag + wake → recovery
  pass AND a queued-batch pass. A startup wave can therefore produce MORE
  THAN ONE pass (recovery + batch); "exactly one startup pass" is not a
  property the evidence supports and not a property the fix assumes.

What ALL hypotheses share: the startup work is BOUNDED — the flush happens
once at stream start (prompt delivery: latency 0.0 + NoDefer), passes and
recoveries process that finite wave, reads emit no further events, and after
the wave the loop parks quiet with the flag clear. That boundedness is the
only startup property the fix relies on.

**Ack-relative timing:** the pass that produced the observed
`pass_baseline = 1` provably preceded the baseline READ (the read happens
after the ack gate; an ack requires 50 ms quiet + flag clear, so any
ack-relevant work before it was processed). That is the full extent of what
CI proves: whether ADDITIONAL wave chunks arrived after ack1, and whether
the failing watcher's wave fully settled, are unverified — and are exactly
what the reworked test's fence + stability window enforce instead of assume.

**Quiet-window invariant:** the passing sibling watcher in the same run is
corroborating, not proof for the failing watcher (why the two instances
differed is undetermined; timing is one hypothesis among several). The
invariant is ENFORCED by the reworked test's post-drain stability window,
which is the point of the fix.

**Why Linux passes 5/5:** inotify has no historical/startup delivery; the
watch only observes filesystem activity after registration, so the
zero-pass-before-edit precondition genuinely holds there. Whether H1/H2/H3
fired on macOS cannot be determined from this Linux host; the fix is
invariant-preserving under ALL of them.

**Verdict: legitimate bounded startup wave on FSEvents — product code is
correct and stays untouched.** The defect is the test's platform-invalid
absolute precondition. Fix the test's baseline/precondition without weakening
the contract, per the mission's second branch.

### Test fix design (deliverable 2)

Deterministic drained baseline via a COMMITS-WITNESSED warm-up fence,
applied to `one_edit_runs_exactly_one_pass_over_65_folders`. The fence must
solve one problem a plain second-ack wait cannot: an unrelated startup batch
arriving after ack1 can increment the pass counter and emit its own ack
while the warm-up edit is still pending, so pass/ack/watermark gates would
all pass on unrelated work, and the measured `+1` would have the same
attribution gap. Two additional constraints shape the design: discovery is
a SYNC `Fn` inside the serial pass (it cannot park or `.await`, and holding
it would stall the single loop — no unrelated ack could fire), so any
"hold the warm-up pass" probe is impossible; and the receive watermark is
not a consumption signal for rescan-only delivery (rescan notices bypass
the queue entirely, `forward_watch_event` :1350-1353), so a watermark gate
can neither tie an ack to the witnessed work nor complete under a
rescan-only warm-up.

Witness mechanics (test-only, payload consistency): the warm-up edit targets
**`tracked.jinja`** — the `DevTarget` source of the registered
`FakeReloadTarget` — not a route file. A `DevTarget`-classified event puts
the route into `pending` (:1002-1008) and `dispatch_pending_routes`
commits its template reload through `FakeReloadTarget::commit`. The
witness gate is a post-snapshot commit whose captured payload equals the
complete warm-up body: `commit()` reads `tracked_path` into
`commit_payloads`, so pre-write commits cannot match (they capture an
empty or other payload), while a post-write recovery commit is the
accepted recovery-coverage case. A plain route-file warm-up is also
counter-cleaner avoided: a `DevTarget` batch takes the else-branch
(:1033-1040) and runs NO full pass, so the warm-up does not disturb
`pass_count`/`discovery_count` at all.
Ordering tie (strictly-newer ack, captured INSIDE the epoch): acks fire
only in the receive-park state BETWEEN serialized loop epochs (:869-908),
and `FakeReloadTarget::commit` is test code running inside the epoch
BEFORE any ack can fire — so the sequence read there is always the
PREVIOUS epoch's ack. The test owns an `Arc<AtomicU64>` warm-up seq cell
and a `Receiver` clone and passes both into `FakeReloadTarget` (a setter,
mirroring `set_tracked_path`); the cell keeps capturing `rx.borrow().0`
inside every commit and stores it BEFORE the payload is published (and
before the `commits` increment), so observing a payload in the gate
guarantees the cell already holds the committing epoch's sequence (it holds
the most recent commit's captured seq, at-or-after the body-observing
commit — intentionally conservative). The drained gate then waits on
`idle_rx.wait_for(|(s, _)| *s > cell.load())`: requiring a strictly newer
ack proves an ack published after the latest captured epoch (at or after
the body-observing commit) — sound even when the qualifying ack fired
before the payload was observed — immune to unrelated older acks, independent
of the watermark (a rescan-only warm-up that completes and re-acks without
a watermark increase still satisfies it), and safe against observer delay:
`watch::wait_for` re-evaluates the CURRENT value first, so the gate
completes even when the qualifying ack fired before the test resumed.
Channel plumbing (test-owned, set up BEFORE the closure is built): the
test creates `watch::channel((0u64, 0u64))` itself and hands the `Sender`
to a `spawn_idle_watch_watcher` variant (extra parameter) that forwards
`Some(tx)` to `watch_and_reload_with_barriers_and_factory` (:198/:210,
which already takes `idle_tx: Option<Sender>`); the `discover` closure and
the target each capture their OWN `Receiver` clone.

Fence sequence:

1. Wait for the first ack (`idle.0 >= 1`, 5 s bound) — watcher live,
   initially drained. Read `idle_seq_after_first_ack` and
   `commits_pre_warmup = target.commits.load(..)` (`target` is the owned
   `Arc<FakeReloadTarget>`).
2. Warm-up edit: `fs::write(root.join("tracked.jinja"), "<template body>")`.
3. Witness gate (payload consistency): `wait_for_condition` over
   `target.commit_payloads` `.iter().skip(commits_pre_warmup).any(|payload|
   payload == warmup_body.as_bytes())` (5 s) — a post-snapshot commit whose
   captured payload equals the complete warm-up body (a post-write recovery
   commit is the accepted recovery-coverage case). The sequence was already
   captured inside `commit()` into the cell — no observation-time read.
4. Drained gate (bounded `watch::Receiver::wait_for`, strict-sequence
   ordering): match on
   `tokio::time::timeout(Duration::from_secs(5), idle_rx.wait_for(
   |(s, _)| *s > warmup_seq_cell.load())).await` — `Ok(Ok(_))` proceeds;
   `Ok(Err(_))` (channel closed) panics with a distinct "idle channel
   closed before the warm-up drain ack" message; `Err(_)` (timeout) panics
   with a distinct "no ack newer than the witnessed warm-up epoch" message.
   An unrelated batch that committed before the witness has its ack at
   `seq <= cell` — the predicate stays false for it; the fence opens only
   on an ack published after the witnessed epoch. Because `watch::wait_for`
   evaluates the CURRENT value first, the gate completes regardless of
   whether the qualifying ack fired before the test resumed. (The
   `idle_rx` binding becomes `mut` for `wait_for`.)
5. Take baselines: `pass_baseline`, `discovery_baseline`,
   `(idle_baseline, watermark_baseline)` — no absolute-zero assertion.
6. Quiet window (2 s, the existing measurement window): idle seq, watermark,
   pass, discovery all UNCHANGED (the 823 loop detector — sustained
   post-drain movement fails here). EVERY stability assert names the
   counter that moved ("idle seq advanced in the post-drain window",
   "watermark advanced in the post-drain window", "pass count moved in
   the post-drain window", "discovery count moved in the post-drain
   window"), so a CI failure LOCATES the phase.
7. THE edit: write `route_files[7]` ("routes: []\nedited: true") →
   `wait_for_condition(|| pass > pass_baseline && edited_seen, 5 s)`
   (attribution witness: a pass ran that observed the edited content),
   where the `discover` closure records `edited_marker_seq =
   edit_idle_rx.borrow().0` (an `Arc<AtomicU64>`, captured inside the
   serial pass at marker time) alongside `edited_seen: Arc<AtomicBool>`
   when it reads the marker content → bounded strictly-newer-ack drain
   (`idle_rx.wait_for(|(seq, _)| *seq > edited_marker_seq.load())`, same
   distinct timeout/closed handling) covering the edit's epoch →
   `pass == pass_baseline + 1`, discovery delta `== 1` (exact-once,
   unchanged).
8. 500 ms observation window: counters stable at baseline+1;
   `idle_seq_after >= idle_baseline + 1` (the edit's epoch re-acked);
   `watermark_after > watermark_baseline` (kept from the original test —
   the edit epoch is a normal queued CRMR batch; a rescan-coalesced edit
   bypassing the queue is the acknowledged residual, documented below).

**How the edit is distinguished from late startup work:** the fence opens
only after the witnessed warm-up commit AND a strictly newer ack — every
epoch queued up to that point (warm-up + any co-arriving startup events)
has been processed. After the fence, the test is the only writer until
step 7, and the edit's pass is witnessed twice: `edited_seen` (content
observed by a pass) and the strictly-newer-ack ordering (an ack after the
observing epoch), plus exact `+1`/`+1` deltas. A STARTUP CHUNK ARRIVING
AFTER THE FENCE remains a residual risk (the drain covers prior queued,
debouncing, or recovery work — the canon's "drained" — not future OS
delivery); it is bounded by the fence completing well after the prompt
(latency 0.0, NoDefer) start-flush, and kept honest by CI verification
below.

**Recovery coverage is an accepted fence-open condition.** If a recovery
dispatch commits `tracked.jinja`, the fence opens on recovery coverage —
accepted, because the drained gate covers that recovery epoch (the
strictly-newer-ack wait fires only after the recovery epoch completes).
A later OS delivery of the warm-up event then leaves pass and discovery
UNCHANGED (DevTarget batches run no full pass) but DOES move the idle seq
and the watermark — that movement is the documented AFTER-FENCE residual:
it can fail the step-6 window, and the window's named-counter assert
messages are what CI reports in that case. This residual is the same
class the design already admits ("delivery after the fence"), not a
separate gap.

**Sibling test** `over_64_folders_settles_zero_passes_in_quiet_window` keeps
its no-trigger meaning (no warm-up, no witness plumbing): keep the first-ack
gate, DELETE the two absolute asserts (`pass == 0`, `discovery == 0`), move
the four baseline reads after the ack, keep the existing 2 s window and its
four stability asserts. Its doc comment gains one line: an FSEvents startup
wave may legitimately move counters before the drained ack, so the contract
is no movement across the post-drain window.

**Loop-detector and fence evidence (temporary, reverted before commit):**
real-event probes through the actual pipeline:
- quiet start: the unmodified reworked tests pass their normal runs (step-0
  pristine record + 3 consecutive greens).
- late delivery (Task 1.2): ONE real `fs::write` to `route_files[1]`
  immediately after the baselines (before the real edit) makes the step-6
  window assert FAIL — post-fence movement is caught. Write errors must be
  `expect`-ed so the probe cannot silently no-op.
- sustained movement (Task 1.2): a temporary spawned task performing real
  `fs::write`s into a CLONE of `route_files[2]` (cloned BEFORE
  `vec![root]` moves `root` — capture the file path, not the root) every
  100 ms, each write `expect`-ed, keeps `pass_count` climbing across the
  window — the stability assert FAILS (the 823 loop signature through the
  real classify→batch→pass path).
- delayed observer (Task 1.2, proves the A1 capture ordering): after the
  witness gate, the test's main thread first WAITS until the idle seq has
  moved past the cell value (simulating an observer delayed until after
  the qualifying ack), THEN runs the drained gate — it MUST complete
  (watch::wait_for re-evaluates the current value). Recorded as the A1
  evidence; probe fragments removed before commit.
All probe fragments are removed before commit; `git diff` must show only
the witness/fence rework + comments.

Contract preservation (why this is NOT vacuous):

- The 823 RED->GREEN proof targeted "sustained passes over >64 folders".
  Step 6 fails iff passes continue after a drained baseline — the loop's
  exact signature — and the probes demonstrate that failure through real
  events. Step 7 fails when an edit is processed more than once.
- `probe823` stays deleted; no direct-drive recovery tests change (the
  existing direct-drive tests
  `run_reload_loop_recovers_overflow_without_queued_event`,
  `run_reload_loop_recovers_dropped_dev_target_edit_behind_ignored_events`,
  and the BackoffHarness suite remain the recovery-path coverage).
- No production file is modified.

Platform note for the fix site: a comment documents the FSEvents mechanism
(notify 8.2.1 `sinceWhen=SinceNow`, `FileEvents|NoDefer`,
`MustScanSubDirs→Flag::Rescan`, startup flush of pre-registration seed
writes; 64-slot queue with overflow→recovery) as the hypothesis set, states
that the commits-witnessed fence (DevTarget dispatch witness +
strictly-newer-ack drain) holds under all of them and under rescan-only
delivery, and explains why the drained baseline preserves the 823 contract.
lint-no-free-port / lint-test-sleep surfaces unchanged: the only permanent
sleeps are the pre-existing measurement windows (2 s quiet, 500 ms
observation) already annotated `allow-test-sleep`; the fence gates use
`wait_for_condition` and bounded `watch::Receiver::wait_for` — no ack-count
spin, no new sleeps. `lint-unbounded-wait` compliance: every wait is either
`wait_for_condition` (internally bounded, panics at the bound) or a
`tokio::time::timeout`-wrapped `wait_for`.

### macOS verification (cannot reproduce locally)

No macOS host is available to this mission (Linux only). CI must verify on
macos-latest: `cargo test -p camel-core --lib` green including both idle-seam
tests on the next macOS Build + Smoke run after merge (and the weekly
macOS suite). The fix makes the tests robust to all three hypotheses FOR
WORK ARRIVING BEFORE THE FENCE (queued, debouncing, or recovery work is
covered by the witnessed drain); a startup chunk arriving AFTER the fence
remains a bounded residual the fence cannot cover (drain ≠ future-delivery
fence) — if macOS CI still fails, the failure output (which counter moved,
in which window, at which assert) LOCATES THE FAILURE PHASE (pre-fence,
fence, window, edit attribution, or post-edit) and feeds a follow-up bd
issue with that evidence rather than a revert; it cannot by itself
distinguish H1 from H2 from H3, and is not claimed to.

## Constraints & frozen-spec compliance

- Production behavior unchanged: source-side CRMR filter, `Flag::Rescan`
  recovery, 6th-consecutive recovery backoff, quiet-window drain all stay as
  of main `e0dde4d19`; no new public API; `probe823` stays deleted.
- `skip_specs: true` (test-only; frozen `cli-dev-watch` canon untouched —
  the canon at `openspec/specs/cli-dev-watch/spec.md` requires drain-before-
  observation and exactly-one-pass-for-a-settled-edit, never zero lifetime
  passes, so the rework stays inside it).
- Single phase, four tasks: 1.1 witnessed warm-up-fence rework, 1.2
  temporary real-event proofs (late delivery, sustained movement, fence
  closure), 1.3 targeted proof sweep (5x + camel-core lanes), 1.4 workspace
  sweep + evidence record. Gates/review/park bookkeeping is the conductor's
  STAGE 4, not a task.
- Evidence location: the proof record lives OUTSIDE the hashed change
  directory (adding files inside `openspec/changes/<name>/` post-bless
  changes the bless hash and blocks a resumed `/opsx:apply`; the hash
  excludes only `.bless.json`/`.review.json` — `scripts/xtask/src/main.rs`
  `artifact_hash::compute_inner`). The record is committed as
  `proof-watch-macos-startup-pass.md` at the WORKTREE ROOT and linked from
  bd rc-dt6wl.

## Test plan (deliverable 3)

- 5x: `cargo test -p camel-core --lib hot_reload::adapters::reload_watcher`
  (before-count = one pristine-tree filter run recorded by Task 1.1 step 0;
  after-counts from the 5x post-rework runs must equal the before-count —
  the rework adds/removes no tests — with 0 failures in every run).
- Lanes: `cargo test -p camel-core --test hot_reload`,
  `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
  `cargo test -p camel-core --lib --features test-support`,
  `cargo test -p camel-test --features integration-sql --test
  sql_deadline_ordering`.
- Workspace: `cargo build --workspace`, `cargo test --workspace --lib`.
- Registry sweep: `bash scripts/gates-local.sh` (transient systemd-run unit,
  polled in-turn; `$IN_NIX_SHELL=impure` set → direct invocation).
- Spec: `openspec validate watch-macos-startup-pass --type change --json`.
