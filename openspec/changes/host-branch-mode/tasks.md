# Tasks: host-branch-mode

Spec: `openspec/changes/host-branch-mode/specs/host-capability-contracts/spec.md`
(blessed `sha256:8d6129d4…`). Design: `design.md` (probe conclusions, round-1/2
finding mechanisms, placement rule). bd: `rc-41p3f.2`.

Environment for every task: worktree
`/home/shared/rust-camel-worktrees/host-branch-mode`,
`CARGO_TARGET_DIR=/home/shared/tmp/host-branch-mode/target`, `TMPDIR=/home/shared/tmp`.
Write the Tests-block tests FIRST, verify they fail, then implement. Never invent
additional test design: report `test-design-gap: <what>` instead of guessing.
Run `cargo fmt --check --all` and `cargo clippy -p <touched-crate> --all-targets
-- -D warnings` before reporting back.

## Phase 1: processor/api — mode, BranchSet, contract tests

### camel-api

#### Task 1.1: branch_concurrency module — vocabulary, task-local, chain lineage

**Files:**
- `crates/camel-api/src/branch_concurrency.rs` (new)
- `crates/camel-api/src/lib.rs` (modified — module declaration + root re-export)

**Steps:**
1. Add `pub mod branch_concurrency;` to `crates/camel-api/src/lib.rs` (alphabetical,
   near `aggregator`) and a root re-export `pub use branch_concurrency::BranchConcurrency;`
   following the existing root re-export pattern.
2. In `branch_concurrency.rs`: `#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
   #[non_exhaustive] pub enum BranchConcurrency { #[default] Tasks, Cooperative }`.
3. Private `tokio::task_local! { static MODE: BranchConcurrency; }`; `#[must_use] pub fn
   current() -> BranchConcurrency` reading `MODE.try_with(..).unwrap_or_default()`;
   `pub fn scope<F: Future>(mode: BranchConcurrency, fut: F) -> impl Future<Output =
   F::Output>` installing MODE.
4. Chain lineage (inline-guard support): `#[derive(Debug, Clone, PartialEq, Eq)]
   pub struct ChainLineage(Arc<[u64]>)`; `#[must_use] pub fn current_chain() ->
   ChainLineage` (root = empty slice when the task-local is absent);
   `pub fn child_chain<F: Future>(fut: F) -> impl Future<Output = F::Output>` deriving a
   child lineage (current slice + one new id from a process-global
   `AtomicU64` counter, monotonic, starts at 1) and installing it for `fut`;
   `#[must_use] pub fn covers(&self, hop: &ChainLineage) -> bool` returning true iff
   `hop.0` is a prefix of (or equal to) `self.0` — ancestor-or-self detection.
   `ChainLineage` is `Send + Sync` (Arc<[u64]>).
5. Module doc comment carrying the behaviour table from the spec delta (Tasks vs
   Cooperative: runtime requirement, inheritance, CPU parallelism, ordering, early
   termination per EIP, drop/cancellation), stating explicitly that the mode is never
   inferred from the ambient runtime.

**Tests:**
- `defaults_to_tasks_and_scope_overrides`: no runtime → `current()` is `Tasks`;
  `futures::executor::block_on(scope(Cooperative, async { current() }))` is
  `Cooperative`; after the block `current()` is `Tasks` again.
- `scope_works_without_a_runtime`: `block_on(MARK.scope(7u32, async { MARK.try_with(|m|
  *m).unwrap_or(0) })) == 7` with a test-local `tokio::task_local!` — proves task-local
  scopes work with no Tokio runtime.
- `child_chain_is_distinct_per_fork_and_covers_its_parent`: inside a
  `child_chain`, `current_chain()` differs from the outer `current_chain()` and
  `inner.covers(&outer)` is TRUE (the child's slice is the outer slice plus one
  id — the descendant covers its ancestor, never the reverse); two nested
  `child_chain` calls produce different child ids; a sibling `child_chain`
  (same outer) is NOT covered by the other sibling and vice versa; and — this
  test is LOCAL to camel-api, so the private `ChainLineage` slice IS readable —
  each child's slice is exactly the outer slice plus exactly one new id
  (length +1, shared prefix).
- `spawned_task_does_not_inherit_mode_or_chain`: under `#[tokio::test]`, inside
  `scope(Cooperative, ...)` + `child_chain(...)`, a `tokio::task::spawn`ed task reads
  `current() == Tasks` and a root chain.

**Acceptance:**
- `cargo test -p camel-api --lib branch_concurrency` green.
- `cargo clippy -p camel-api --all-targets -- -D warnings` exit 0; `cargo fmt --check
  --all` exit 0.

- [x] 1.1

### camel-processor

#### Task 1.2: BranchSet — mode dispatch, guarded cooperative branches

**Files:**
- `crates/camel-processor/src/branch_set.rs` (new)
- `crates/camel-processor/src/lib.rs` (modified — `mod branch_set;`)

**Steps:**
1. `pub(crate) enum BranchSet<T>` with `Tasks(JoinSet<T>)` and
   `Cooperative(FuturesUnordered<GuardedBranch<T>>)`; `T: Send + 'static`.
2. `pub(crate) fn new() -> Result<Self, CamelError>`: read
   `camel_api::branch_concurrency::current()`; `Cooperative` →
   `Ok(Self::Cooperative(FuturesUnordered::new()))`; `Tasks` (and any future variant,
   via `_`) → `tokio::runtime::Handle::try_current()` — present → Tasks set, absent →
   `Err(CamelError::ProcessorError("parallel branches need a Tokio runtime under
   BranchConcurrency::Tasks; run the route inside a runtime or have the host select
   BranchConcurrency::Cooperative".into()))`.
3. `pub(crate) fn spawn<F>(&mut self, branch: F, on_panic: impl FnOnce(&str) -> T
   + Send + 'static) where F: Future<Output = T> + Send + 'static`: Tasks arm →
   `set.spawn(branch);` — statement terminated with `;` to discard the
   `AbortHandle` — the PLAIN branch future, native JoinError panic mapping
   untouched (on_panic unused); Cooperative arm → wrap `branch` in
   `camel_api::branch_concurrency::child_chain(branch)` (per-branch lineage:
   ancestors inherited, sibling mutations isolated) and push
   `GuardedBranch::new(Box::pin(wrapped), on_panic)`.
4. `GuardedBranch<T>` — exactly two fields: `future: Option<Pin<Box<dyn Future<
   Output = T> + Send>>>` and `on_panic: Option<Box<dyn FnOnce(&str) -> T + Send>>`
   (the mapper receives the RAW downcast payload message, not a `CamelError`, so
   EIP mappers format their own final text; visibility: `pub(crate)` struct — it
   appears in the `pub(crate)` enum's variant, and a strictly-private type there
   is an E0446). Constructor:
   `pub(crate) fn new(future: Pin<Box<dyn Future<Output = T> + Send>>, on_panic:
   impl FnOnce(&str) -> T + Send + 'static) -> Self` — matching the fields and
   the raw-message contract (the raw-box test in the Tests block constructs it
   directly with this signature). `poll` (implement via a manual `Future` impl on a
   `Pin<&mut GuardedBranch>`-safe wrapper or `self: Pin<&mut Self>`):
   - Poll the inner future through a pinned reborrow
     (`Option::as_pin_mut` — the reborrow does NOT consume the Option) inside
     `std::panic::catch_unwind(AssertUnwindSafe(..))`.
   - `Ok(Poll::Pending)` → `Poll::Pending` (the future stays installed).
   - `Ok(Poll::Ready(t))` → the inner state was destroyed inside the poll; take
     the leftover box (`self.future.take()`) and drop it under its OWN
     `catch_unwind(AssertUnwindSafe(move || drop(f)))`; `std::mem::forget` the
     caught CLEANUP payload (a `let _ = catch_unwind(..)` would DROP it and can
     unwind again — every caught payload in this type is forgotten); on cleanup
     panic, MAP TO FAILURE: discard `t` and return
     `Poll::Ready(on_panic("branch cleanup panicked"))` (a panicking branch is a
     failed branch, even after a Ready poll); on clean cleanup return
     `Poll::Ready(t)`.
   - `Err(payload)` (poll-time panic: completion-time destructor panic inside the
     poll, or a mid-poll panic) → OWN THE PANIC MESSAGE FIRST: downcast the
     payload to `&str` or `String` (fallback `"branch panicked"`) and build an
     owned `String` raw message BEFORE touching the payload's lifetime, then
     `std::mem::forget(payload)` (never a second unwind from the payload's
     Drop), then contain the leftover cleanup SEPARATELY: take and drop the
     remaining box under its own catch, `std::mem::forget` any second caught
     payload — the ORIGINAL failure is retained, a secondary cleanup panic never
     replaces it — then return `Poll::Ready(on_panic(raw_message.as_str()))`.
5. `Drop for GuardedBranch` (premature disposal — abort or drop of the run
   future): if `self.future` is still `Some`, `Option::take` it and drop it
   inside its own `catch_unwind(AssertUnwindSafe(..))`, forgetting any caught
   payload (same `let _` ban as above) — a panicking destructor of a pending
   cooperative branch cannot escape or replace a primary failure. Note in a
   comment why moving the `Pin<Box<..>>` is sound (the box is `Unpin`; only the
   pinned inner future must not move, and it never does).
6. `pub(crate) async fn join_next(&mut self) -> Option<Result<T, JoinError>>`: Tasks →
   `set.join_next().await`; Cooperative → `set.next().await.map(Ok)` (poll-panics are
   already mapped into `T` by `GuardedBranch`).
7. `pub(crate) fn abort_all(&mut self)`: Tasks → `set.abort_all()`; Cooperative →
   `set.clear()` (each `GuardedBranch`'s Drop guards disposal panics).
8. Crate docs on `branch_set.rs`: the mode dispatch table (no runtime → typed error
   under Tasks / works under Cooperative), inheritance note, disposal containment
   note.

**Tests:**
- `branch_set_tasks_without_runtime_is_typed_error`: outside any runtime, inside
  `branch_concurrency::scope(Tasks, ...)`, `BranchSet::<()>::new()` returns
  `Err(CamelError::ProcessorError(msg))` with `msg` containing `BranchConcurrency::Tasks`;
  no panic.
- `branch_set_cooperative_needs_no_runtime`: same shape with `Cooperative` → `Ok`.
- `branch_set_cooperative_poll_panic_maps_through_on_panic`: `futures::executor::
  block_on` a `BranchSet<u32>` (concrete output type) whose branch future panics
  on first poll; `join_next()` yields the `u32` built by `on_panic` (not a panic
  escape).
- `branch_set_cooperative_ready_time_destructor_panic_maps_to_failure`: a branch
  whose state holds a value with a panicking `Drop` released when the future
  COMPLETES (destroyed inside the poll at `Ready`) → `join_next()` yields the
  `on_panic` outcome; no panic escapes the poll.
- `branch_set_panicking_payload_drop_does_not_double_unwind`: a branch that
  panics with a payload whose own `Drop` panics (e.g. a guard struct dropped by
  the payload path) → `join_next()` still yields the `on_panic` outcome exactly
  once; no second unwind escapes.
- `branch_set_ready_then_panicking_box_drop_maps_to_failure`: a CUSTOM future
  whose `poll` returns `Ready` and whose `Drop` panics — constructed as a RAW
  `GuardedBranch::new(Box::pin(custom), on_panic)` pushed DIRECTLY into a
  `BranchSet::Cooperative(FuturesUnordered::new())` set (in-crate test, direct
  construction — do NOT route it through `BranchSet::spawn`: the `child_chain`
  wrapper would make Tokio's `TaskLocalFuture::poll` drop the completed child
  INSIDE the poll, repeating the in-poll case instead of exercising Ready-arm
  cleanup) → `join_next()` yields the `on_panic` failure (the success value from
  the Ready poll is discarded — a panicking branch is a failed branch); no panic
  escapes.
- `branch_set_cooperative_disposal_panic_is_contained`: a branch holding a
  `Drop`-panicking guard, pending when `abort_all()` is called inside
  `block_on` → no panic escapes `abort_all`.
- `branch_set_cooperative_inherits_lineage_ancestors_only`: inside a
  `child_chain` scope, spawn two cooperative branches; each reads
  `branch_concurrency::current_chain()` and records it; assert (all via
  `covers`/equality — `ChainLineage`'s slice is private to camel-api): each
  child differs from the parent chain, each `child.covers(&outer)` is TRUE
  (descendant covers its ancestor), the two children are UNEQUAL, and neither
  child covers the other. These assertions catch a missing `child_chain` wrap
  in `BranchSet::spawn` BY CONTENT — no mutation run is needed to prove
  sensitivity (mutants are informational, never a gate).

**Acceptance:**
- `cargo test -p camel-processor --lib branch_set` green.
- Clippy gate for unused items is DEFERRED to Task 1.5 (BranchSet and its methods
  gain their production users in Tasks 1.3-1.5; `-D warnings` would flag
  `dead_code` here): run
  `cargo clippy -p camel-processor --all-targets -- -D warnings 2>&1 | tail -20`
  and record the output; any `never used` errors must name ONLY `BranchSet`/
  `GuardedBranch` items that Tasks 1.3-1.5 consume. The FULL `-D warnings` gate
  (exit 0, no exceptions) is a hard acceptance of Task 1.5 and of the phase
  sweep. `cargo fmt --check --all` must pass here.
- `cargo xtask lint-unsafe-safety` exit 0 (no project-authored unsafe Send/Sync —
  the Drop/poll paths use only `Option::take` + `catch_unwind`).

- [x] 1.2

#### Task 1.3: split_segment runs parallel branches through BranchSet

**Files:**
- `crates/camel-processor/src/split_segment.rs` (modified)

**Steps:**
1. In `parallel_split` (fn at ~:231): replace `let mut set: JoinSet<(usize,
   Option<PipelineOutcome>)> = JoinSet::new();` with an explicit match — the fn
   returns `PipelineOutcome`, NOT `Result`, so `?` is unavailable:
   `let mut set = match BranchSet::new() { Ok(s) => s, Err(e) => return
   PipelineOutcome::Failed(e) };` (the typed error propagates as the split's
   `PipelineOutcome::Failed`).
2. Replace each `set.spawn(async move { ... })` with
   `set.spawn(async move { ... }, move |_raw| (idx, Some(PipelineOutcome::Failed(
   CamelError::ProcessorError(format!("split branch {idx} panicked"))))))` — the
   mapper discards the guard's raw payload error and produces the failed-branch
   shape B1 defines, byte-matching the existing in-body message text
   (`"split branch {idx} panicked"`); `idx` is already moved into the closure
   scope.
3. Keep the in-body `catch_unwind` + `mem::forget` + Stop CAS EXACTLY as they are
   (B1 semantics, both modes).
4. The drain loop `while let Some(res) = set.join_next().await` keeps its shape:
   `Ok((idx, Some(o)))` pushes; the `Err(_)` arm (Tasks-only JoinError backstop)
   keeps its current discard behaviour; cooperative `Ok` never yields `Err`.
5. Do not touch `sequential_split` (inline, inherits task-locals — correct for both
   modes).

**Tests:**
- `split_parallel_cooperative_without_runtime_works`: the existing
  parallel-split unit-test setup (fragments over lines, probe body) driven by
  `futures::executor::block_on(branch_concurrency::scope(Cooperative,
  seg.run(ex)))` completes with the same aggregate as the Tasks path.
- `split_parallel_tasks_without_runtime_fails_typed`: same setup,
  `scope(Tasks, ...)` outside any runtime → `PipelineOutcome::Failed` whose error
  names `BranchConcurrency::Tasks`.
- `split_parallel_cooperative_panicking_branch_failed_not_dropped`: cooperative
  host, 3 fragments, fragment 1's probe body panics → outcome is
  `Failed` naming branch 1, never `Completed` with 2 results (B1 semantics on the
  cooperative path).

**Acceptance:**
- `cargo test -p camel-processor` green (all existing split tests unchanged and
  passing — Tasks behaviour is byte-identical: same JoinSet mechanics).
- Clippy: `cargo clippy -p camel-processor --all-targets -- -D warnings` — the
  Task 1.2 deferral STILL applies: any `never used` error must name ONLY
  `BranchSet::abort_all` (its production caller lands in Task 1.5). Record the
  actual clippy exit status and the offending item list in the report. The FULL
  `-D warnings` gate (exit 0, no exceptions) is a hard acceptance of Task 1.5.
  `cargo fmt --check --all` exit 0.

- [x] 1.3

#### Task 1.4: multicast_segment runs parallel branches through BranchSet

**Files:**
- `crates/camel-processor/src/multicast_segment.rs` (modified)

**Steps:**
1. In `parallel_multicast` (fn at ~:127): replace the `JoinSet` construction
   (~:144) with the same explicit match as Task 1.3 step 1 — `parallel_multicast`
   returns `PipelineOutcome`, so `Err(e) => return PipelineOutcome::Failed(e)`
   (no `?`).
2. Replace `set.spawn(...)` with `set.spawn(..., move |_raw| (idx,
   Some(camel_api::PipelineOutcome::Failed(CamelError::ProcessorError(format!(
   "multicast branch {idx} panicked"))))))` — mapper discards the raw payload
   error and byte-matches the existing in-body message text.
3. Keep the existing per-branch `AssertUnwindSafe(..).catch_unwind()` and the Stop
   CAS unchanged; keep the timeout path (`Ok(Ok(o))` / `Ok(Err(panic_payload))` /
   `Err(_elapsed)`) unchanged — cooperative `join_next` returns `Ok` so the
   `Err(panic_payload)` arm stays Tasks-only.
4. Verify `parallel_limit` in the cooperative arm works unchanged (semaphore or
   windowed — whatever the file uses is runtime-independent; do not redesign it).

**Tests:**
- `multicast_parallel_cooperative_without_runtime_works`: existing multicast
  unit-test setup driven under `scope(Cooperative, ...)` with no runtime → same
  aggregate as Tasks.
- `multicast_parallel_cooperative_panicking_branch_failed_not_dropped`:
  cooperative host, panicking branch → `Failed` naming the branch index.
- `multicast_parallel_tasks_without_runtime_fails_typed`: `scope(Tasks, ...)` with
  no runtime → typed failure naming `BranchConcurrency::Tasks`.

**Acceptance:**
- `cargo test -p camel-processor` green (existing multicast tests unchanged).
- Clippy: `cargo clippy -p camel-processor --all-targets -- -D warnings` — the
  Task 1.2 deferral STILL applies here (`BranchSet::abort_all` only; its
  production caller lands in Task 1.5). Record the actual clippy exit status and
  offending items. The FULL `-D warnings` gate (exit 0, no exceptions) is a hard
  acceptance of Task 1.5. `cargo fmt --check --all` exit 0.

- [x] 1.4

#### Task 1.5: recipient_list runs parallel recipients through BranchSet (containment at GuardedBranch)

**Files:**
- `crates/camel-processor/src/recipient_list.rs` (modified)

**Steps:**
1. Do NOT introduce a `call_recipient` helper and do NOT wrap the Tasks arm's
   recipient future in any catch: the Tasks path keeps its PLAIN future
   (`async move { endpoint.ready().await?.call(cloned).await }`) and its native
   `JoinError::is_panic` mapping in the join loop (`recipient_list.rs:110-132`,
   OD-2 error text and fail-fast behaviour byte-identical). Cooperative panic
   containment is provided by `BranchSet`'s `GuardedBranch` poll catch (Task
   1.2) — the cooperative arm maps a poll-panic through `on_panic`, the Tasks
   arm never sees it.
2. In the parallel path (fn `call`, ~:75-160): replace `let mut join_set = JoinSet::
   new()` with `let mut join_set = BranchSet::new()` — the typed `CamelError` from
   `new()` returns from `call` directly (the fn already returns `Result<Exchange,
   CamelError>`).
3. Replace both spawn sites (~:93 initial window, ~:138 refill) with
   `join_set.spawn(async move { endpoint.ready().await?.call(cloned).await },
   |raw| Err(CamelError::ProcessorError(format!("recipient task panicked:
   {raw}"))))` — ONE spawn expression for both arms (BranchSet dispatches
   internally): Tasks → plain future + native JoinError arms; Cooperative →
   `GuardedBranch` catch + mapper. The mapper formats the RAW payload message
   with the same `"recipient task panicked: "` prefix the Tasks arm uses, so a
   cooperative poll-panic flows the existing `Ok(Err(e))` accounting arms.
4. The join loop arms stay semantically identical: `Ok(Ok(ex))` push; `Ok(Err(e))`
   stop_on_exception arms; `Err(join_err) if join_err.is_panic()` stays as the
   Tasks-only backstop with its current error text and OD-2 fail-fast behaviour;
   `Err(_)` cancellation arm unchanged. Cooperative mode reaches the same
   fail-fast/zero-success decisions through the `Ok(Err(..))` arms (contained panics
   arrive as ordinary recipient errors — same accounting, per design.md).
5. Do not touch the sequential path.

**Tests:**
- `recipient_list_parallel_cooperative_without_runtime_works`: existing parallel
  recipient unit-test setup (resolve endpoints, call) driven under
  `scope(Cooperative, ...)` with no runtime → same results as Tasks.
- `recipient_list_cooperative_panicking_recipient_contained_both_stop_flags`:
  cooperative host, one panicking recipient, one slow-and-ok; `stop_on_exception =
  true` → `Err` naming the panic and the slow recipient is cancelled (drop-guard
  probe); `stop_on_exception = false` → panic recorded as
  `last_parallel_error`, others complete, zero-success still errors when nothing
  succeeded (B2 semantics preserved).
- `recipient_list_cooperative_disposal_panic_preserves_primary_error`: cooperative
  host, `stop_on_exception = true`, failing recipient + pending recipient whose
  endpoint future's Drop panics → returns the ORIGINAL failure
  (`Err(<primary>)`), no destructor panic escapes.
- `recipient_list_tasks_without_runtime_fails_typed`: `scope(Tasks, ...)`, no
  runtime → typed error naming `BranchConcurrency::Tasks`.

**Acceptance:**
- `cargo test -p camel-processor` green (existing recipient_list tests unchanged,
  including `parallel_stop_on_exception_panicking_recipient_aborts_the_rest` and
  `parallel_panic_and_error_race_first_failure_wins`).
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exit 0; `cargo fmt
  --check --all` exit 0.

- [x] 1.5

### camel-component-direct

#### Task 1.6: inline guard — lineage-aware cycle detection, depth, and cleanup

**Files:**
- `crates/components/camel-direct/src/inline_guard.rs` (modified)
- `AGENTS.md` (modified — one COMPONENT LANES row:
  `camel-component-direct | local | cargo test -p camel-component-direct`, placed in
  the local lanes block)

**Steps:**
1. `struct ActiveHop { name: Box<str>, lineage: ChainLineage }` replaces the bare
   `Box<str>` entries in `InlineStack.active`.
2. `enter(name)` (crate-private, unchanged signature): caller lineage =
   `camel_api::branch_concurrency::current_chain()`. Cycle check: reject iff ANY
   active hop has `hop.name.as_ref() == name` AND `caller.covers(&hop.lineage)`
   — ancestors
   and own chain reject (the existing error text and prefix
   `"direct cycle detected re-entering direct:{name}"` byte-identical); siblings
   (divergent lineages) do not. Depth check: count active hops where
   `caller.covers(&hop.lineage)` (ancestor-and-own-chain hops only — sibling hops
   ignored) against `MAX_INLINE_DEPTH`; error text unchanged.
3. Push `ActiveHop { name: name.into(), lineage: caller.clone() }` (`name.into()`
   yields the `Box<str>` the field holds).
4. `InlineGuard` stores `name: Box<str>` AND `lineage: ChainLineage` (its identity at
   enter time). `Drop`: remove the FIRST active hop matching BOTH `name` and
   `lineage` — never a name-only or ambient-lineage-derived match (dropping one
   sibling's guard cannot erase another sibling's hop). Keep the
   never-panic-in-Drop discipline (`try_with`, ignore absent scope).
5. `with_inline_stack` unchanged (root stack when absent — spawned branches and
   plain calls behave exactly as today).
6. Add the AGENTS.md lane row exactly as formatted above (local mode, own crate
   tests).

**Tests:**
- `sibling_overlap_same_endpoint_succeeds`: inside
  `with_inline_stack` + an outer `child_chain`, two nested `child_chain` sibling
  branches each `enter("X")` → both Ok (neither is a false cycle); drop the
  SECOND sibling's guard while OUTSIDE its lineage (after its `child_chain`
  scope has ended); then verify (a) exactly ONE hop remains in the stack and it
  is the FIRST sibling's (name + lineage — an exact-content assertion on the
  active-hop set, so a Drop that removes NOTHING also fails this test), (b)
  re-entering `X` from the FIRST sibling's own
  lineage STILL rejects with the cycle error (stored-identity removal kept its
  hop), and (c) a THIRD fresh sibling (new `child_chain` — neither active
  lineage prefixes it) `enter("X")` SUCCEEDS.
- `ancestor_reentry_is_still_cycle`: inside `with_inline_stack`, outer chain
  `enter("X")` Ok, then inside a `child_chain` branch `enter("X")` →
  `Err` with the cycle prefix (ancestor hop covers the caller).
- `depth_counts_chain_hops_not_sibling_hops`: inside a branch lineage, 64 own-chain
  `enter("n{i}")` succeed; concurrently-pushed sibling hops (another `child_chain`
  sibling holding 64 hops of the same names) do NOT push the branch over the limit;
  a 65th own-chain `enter` returns `DEPTH_ERROR`.
- `existing_semantics_unchanged_without_branches`: the four existing guard tests
  (`guard_rejects_cycle_immediately`, `guard_rejects_depth_65`,
  `guard_allows_64_and_unwinds`, `nested_calls_share_stack`) pass unchanged —
  root-lineage behaviour is byte-identical to today.

**Acceptance:**
- `cargo test -p camel-component-direct` green.
- `cargo clippy -p camel-component-direct --all-targets -- -D warnings` exit 0;
  `cargo fmt --check --all` exit 0.
- `AGENTS.md` contains the new lane row; `bash scripts/gates-local.sh` lane phase
  prints no `NO LANE for camel-component-direct`.

- [x] 1.6

### camel-processor — contract tests

#### Task 1.7: cooperative_branches.rs — the both-mode contract suite

**Files:**
- `crates/camel-processor/tests/cooperative_branches.rs` (new)

**Steps:**
1. Test harness (adapted from spike `eecc97b52`'s suite, rewritten for current
   main's B1/B2 segment APIs): `enum Mode { Cooperative, Tasks }`, `MODES: [Mode; 2]`;
   `block_on(mode, fut)` = `branch_concurrency::scope(mode.selected(), fut)` driven
   by `futures::executor::block_on` (Cooperative) or a current-thread Tokio runtime
   (Tasks). Probe pipeline (`OutcomePipeline` impl) with: yield-count per body,
   in-flight gauge (`AtomicUsize` max tracker), started counter, `Arc<Mutex<Vec>>`
   marks, optional fail/panic/stop triggers. A test-local `tokio::task_local!
   static MARK: u32` stands in for `CANCEL_TOKEN`/`DISPATCH_CANCEL`/`BLOCK_SESSION`
   in the inheritance matrix test.
2. Rendezvous/gate future for order-sensitive proofs: a bounded gate — a future
   that reads shared `AtomicUsize` state; returns `Ready(true)` when the gate
   condition holds (e.g. all N arrived); otherwise self-wakes
   (`cx.waker().wake_by_ref()`) up to `N + 4` polls then returns `Ready(false)`
   — bounded, no sleeps, no deadlock (lint-test-sleep safe). Tests that need
   FORCED finish order, saturation or cancellation proof use gates (start-flag +
   gate), never tuned yield counts. A start/drop probe records per branch:
   started-flag set at poll entry, dropped-flag set in a Drop guard — used to
   prove pending branches were started and then dropped.
3. In-poll exclusivity probe for the CPU-parallelism scenario: each participating
   branch body guards its whole poll with a shared `AtomicBool`
   (`compare_exchange` at entry, clear at exit); a violation increments a
   violation counter instead of panicking — the assertion happens OUTSIDE the
   EIP, after it returns. Apply MARK (task-local marker) and the poll-exclusivity
   probe PER EIP (split, multicast, recipient_list), not one shared fixture.
4. Write the tests listed below. Every mode-paired test loops `for mode in MODES`.

**Tests:**
- `split_parallel_keeps_fragment_order_both_modes`: a start-flag + gate harness
  forces a LATER fragment to finish FIRST deterministically → the aggregate keeps
  fragment order (index-ordering leg of the matrix).
- `split_parallel_overlaps_branches_both_modes`: 6 branches, no limit, all pass a
  common rendezvous gate → all 6 gate results are `true` and peak in-flight == 6
  in both modes.
- `split_parallel_limit_bounds_and_saturates_both_modes`: `parallel_limit = Some(2)`
  over 7 fragments, each passing a limit-admitting gate → 7 results, peak
  in-flight == 2, drained to 0 (saturation proven by the gates releasing).
- `split_parallel_stop_gate_skips_unstarted_lowest_index_wins_both_modes`: a Stop
  trigger on an early fragment; the started-probe proves which branches after it
  never started; the winning index is the lowest stopped; in-flight branches
  complete (outcomes discarded). A variant with a simultaneous failure — a failed
  branch does NOT close the gate.
- `split_panicking_branch_failed_not_dropped_both_modes`: fragment 1 panics →
  `Failed` naming branch 1 (B1), for `stop_on_exception` true and false.
- `split_run_future_drop_cancels_both_modes`: drop the run future mid-flight with
  pending branches (started-probe set, dropped-probe set afterwards) → no panic
  escapes, no completion observed.
- `multicast_aggregate_follows_branch_index_both_modes`: gate-forced
  out-of-order completion → the aggregate follows branch index (separate fixture:
  multicast returns `Stopped` before examining failures at
  multicast_segment.rs:264-296, so Stop, panic and aggregation assertions never
  share one fixture).
- `multicast_parallel_limit_bounds_both_modes`: `parallel_limit` over more
  branches than the limit, gate-based saturation → peak in-flight == limit,
  every branch called (separate fixture).
- `multicast_panicking_branch_failed_both_modes`: panicking branch → `Failed`
  naming the index (separate fixture; run it with `stop_on_exception = true` —
  multicast's inner panic catch runs in BOTH modes, and under Tasks the panic
  arrives as a `JoinError` mapped by the existing arm).
- `multicast_stop_gate_lowest_index_wins_both_modes`: Stop gate, lowest index
  wins, unstarted branches skipped (separate fixture).
- `recipient_list_results_follow_completion_order_both_modes`: gate-forced
  slow-fast ordering → results in completion order (per-EIP contract; not
  fragment order).
- `recipient_list_parallel_limit_bounds_both_modes`: windowed limit N with gates →
  peak concurrent recipients == N, all recipients called.
- `recipient_list_fail_fast_on_first_error_both_modes`: `stop_on_exception = true`,
  error + slow-ok → returns the first error observed, remaining recipients
  cancelled.
- `recipient_list_panicking_recipient_is_a_failed_recipient_both_modes`:
  panic + slow-ok, `stop_on_exception = true` → `Err` naming the panic, slow
  cancelled; `stop_on_exception = false` → recorded, others complete (B2).
- `recipient_list_disposal_panic_preserves_primary_error`: Cooperative;
  `stop_on_exception = true`; failing recipient + pending recipient whose
  endpoint future's Drop panics → returns the ORIGINAL failure
  (`Err(<primary>)`), no destructor panic escapes.
- `run_future_drop_cancels_pending_proves_started_and_dropped`: Cooperative AND
  Tasks legs; drop the run future of a split, a multicast and a recipient list
  with pending branches (ORDINARY destructors); the started-probe shows each
  pending branch STARTED (the recipient-list window admitted it) and the
  dropped-probe shows each was DROPPED; no panic escapes (cancellation/drop leg
  of the matrix, all three EIPs).
- `cooperative_run_future_drop_panicking_destructors_contained`: Cooperative
  only; pending split branches AND pending recipient-list branches whose
  destructors PANIC when dropped; drop the run future mid-flight → the
  started-probe shows each pending branch started, the drop-probe shows each
  destructor RAN, and NO panic escapes the drop (the spec's distinct
  panic-on-run-drop proof; ordinary and panicking destructors are separate
  fixtures).
- `tasks_without_runtime_is_typed_error_for_all_three_eips`: outside any runtime,
  `scope(Tasks, ...)` → split, multicast, recipient list each fail with a typed
  error whose message names `BranchConcurrency::Tasks`; no panic.
- `cooperative_rendezvous_releases_only_when_all_branches_start`: Cooperative, 4
  branches + rendezvous → ALL FOUR gate results are `true` and peak in-flight
  == 4; then the same 4 bodies driven SEQUENTIALLY (loop, no BranchSet) → the
  gate records a FAILURE (at least one `false` result) — the proof the test
  distinguishes sequential from concurrent.
- `cooperative_no_sibling_poll_during_non_yielding_poll_per_eip`: Cooperative;
  run separately for split, multicast and recipient_list; the in-poll
  exclusivity probe wraps EVERY participating branch's poll; the non-yielding
  branch's poll window records zero simultaneous sibling polls (violations
  increment a counter and are asserted OUTSIDE the EIP, after it returns) —
  sibling polls may happen before and after; this is the
  CPU-parallelism-vs-async-concurrency proof. No start-order assertion exists
  anywhere (scheduler-order dependent — deliberately omitted).
- `task_local_marker_spawned_absent_cooperative_present_per_eip`: `MARK`
  installed around each EIP in turn (split, multicast, recipient_list as three
  assertions); branches record `MARK.try_with(..).ok()`; Tasks → all `None`;
  Cooperative → all `Some`.
- `nested_split_in_multicast_observes_host_mode`: a multicast whose branch body is
  a split (probe records `branch_concurrency::current()`); Cooperative → nested
  split sees `Cooperative`; Tasks → sees `Tasks`; no nested wrapper involved.
- `cooperative_inside_runtime_stays_cooperative`: `scope(Cooperative, ...)` driven
  by a current-thread Tokio runtime (a runtime IS present) → split branches still
  record `Cooperative` and the caller's `MARK` (polled on the calling task, not
  spawned) — the ambient runtime does not override the host selection.

**Acceptance:**
- `cargo test -p camel-processor --test cooperative_branches` green (every test
  passes in BOTH modes; the suite contains no `tokio::time::sleep` / no
  `std::thread::sleep` — `cargo xtask lint-test-sleep` exit 0).
- No mutation runs in this task (mutants are informational, never a gate): the
  removal-sensitivity of the lineage semantics is carried by the exact-content
  assertions of `branch_set_cooperative_inherits_lineage_ancestors_only`
  (Task 1.2), which fail by content if the `child_chain` wrap is missing.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exit 0; `cargo
  fmt --check --all` exit 0.

- [x] 1.7

## Phase 2: core — host setting, propagation, ADR-0101 interaction, benchmark

### camel-core

#### Task 2.1: host setting — builder, controller, compiler-ext plumbing

**Files:**
- `crates/camel-core/src/context_builder.rs` (modified — field, setter, build()
  wiring; the builder's own test module lives IN this file — extend it there)
- `crates/camel-core/src/context.rs` (NOT modified — deviation recorded at
  plan-gate review: `branch_concurrency` is a controller-held setting with no
  context surface, so no `Parts` mirror; its reader arrives with Task 2.2 via
  the compiler-ext. The `host_profile` Parts mirror's getter has no production
  readers — mirroring would create dead surface. Named precedent:
  `intercept_rules`, builder field → controller only.)
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (NOT modified
  in this task — its field + constructor land in Task 2.2, introduced together
  with the production reader `scope_branch_mode`; see Steps 4)

**Steps:**
1. `CamelContextBuilder`: field `branch_concurrency: BranchConcurrency` default
   `BranchConcurrency::Tasks`; fluent setter `pub fn branch_concurrency(mut self,
   mode: BranchConcurrency) -> Self` with a doc comment: the host-selected branch
   execution mode for parallel EIPs — an independent setting, never inferred from the
   ambient runtime; default `Tasks` keeps native behaviour. Follow the
   `host_profile` setter pattern (`pub fn host_profile(mut self, profile:
   HostProfile) -> Self`, context_builder.rs:121-125).
2. In `build()` (`context_builder.rs:366+`): pass the mode to the controller in BOTH
   construction arms (supervision and non-supervision) via
   `controller_impl.set_branch_concurrency(mode);` immediately beside the existing
   `controller_impl.set_host_profile(host_profile.clone());` calls.
3. `DefaultRouteController`: field `pub(super) branch_concurrency: BranchConcurrency`
   initialised to `BranchConcurrency::Tasks` in the constructor(s);
   `pub(crate) fn set_branch_concurrency(&mut self, mode: BranchConcurrency)` and
   `pub(crate) fn branch_concurrency(&self) -> &BranchConcurrency` (returns a
   REFERENCE — the compiler-ext construction in Task 2.2 borrows it; precedent:
   `set_host_profile` at route_controller.rs:310). The getter's production caller
   lands in Task 2.2 — single-item clippy deferral, see Acceptance.
4. No camel-api changes in this task; the `RouteCompilerExt` field, its
   constructor update, and the getter's production caller all land in Task 2.2
   (compiler field introduced together with its production reader — the field
   would be dead until then).

**Tests:** (in the `context_builder.rs` test module + the controller test module;
the built-context flow probes live in Task 2.4 — they need the registration
wrapper from Task 2.3 to observe `Cooperative` through a registered route, so
they cannot pass in this task)
- `builder_branch_concurrency_defaults_to_tasks`: construct the builder (existing
  builder-test setup), read the field through the builder's own accessors →
  `Tasks`; set it → reads back `Cooperative`.
- `controller_branch_concurrency_set_and_get`:
  `DefaultRouteController::with_languages_and_beans(...)` +
  `set_branch_concurrency(Cooperative)` → `branch_concurrency()` returns
  `&BranchConcurrency` equal to `&Cooperative`; a fresh controller reports
  `Tasks`.

**Acceptance:**
- `cargo test -p camel-core --lib context_builder` green (plus the controller
  test file where `controller_branch_concurrency_set_and_get` landed).
- Clippy: `cargo clippy -p camel-core --all-targets -- -D warnings` — SINGLE-ITEM
  deferral: the `branch_concurrency()` getter's production caller lands in Task
  2.2. RECORD the actual clippy exit status (expected non-zero) and the offending
  list — it must name ONLY that getter. The FULL `-D warnings` gate (exit 0, no
  exceptions) is a hard acceptance of Task 2.3. `cargo fmt --check --all` must
  pass here.

- [x] 2.1

#### Task 2.2: BranchModeScope adapter, unconditional scope_branch_mode, public scoped_pipeline

**Files:**
- `crates/camel-core/src/lifecycle/adapters/branch_mode.rs` (new)
- `crates/camel-core/src/lifecycle/adapters/mod.rs` (modified —
  `pub(crate) mod branch_mode;`)
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified —
  `RouteCompilerExt` field + constructor update)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (modified —
  `scope_branch_mode` helper)
- `crates/camel-core/src/route.rs` (modified — the existing `route` module where
  `compose_pipeline` lives; add the public helper there)

**Steps:**
1. `RouteCompilerExt<'a>` (route_compiler_ext.rs:340): field
   `pub(crate) branch_concurrency: &'a BranchConcurrency,`; update the
   constructor at `route_controller.rs:540` (`fn route_compiler_ext(&self)`) to
   pass `self.branch_concurrency()` — through the Task 2.1 GETTER (returns
   `&BranchConcurrency`, borrows the controller field for the ext's lifetime).
   This is the getter's production caller (satisfies 2.1's deferral).
2. `branch_mode.rs`: `#[derive(Clone)] pub(crate) struct BranchModeScope { inner:
   BoxProcessor, mode: BranchConcurrency }`; `pub(crate) fn wrap(inner: BoxProcessor,
   mode: BranchConcurrency) -> BoxProcessor`; tower `Service<Exchange>` impl with
   `poll_ready` forwarding and `call` returning
   `Box::pin(camel_api::branch_concurrency::scope(self.mode, fut))` — EXACTLY the
   spike's shape (`git show origin/spike/cf-workers-p3:crates/camel-core/src/
   lifecycle/adapters/branch_mode.rs`), with the doc comment changed: the wrapper is
   applied at EVERY pipeline entry INCLUDING the default mode (isolation precedence,
   owner ruling) — the p3 conditional-skip is deliberately NOT reproduced.
3. `RouteCompilerExt::scope_branch_mode(&self, pipeline: BoxProcessor) ->
   BoxProcessor` — declared `pub(super)` (route_controller.rs, the sibling
   module under `lifecycle/adapters`, is its production caller):
   `super::branch_mode::BranchModeScope::wrap(pipeline,
   self.branch_concurrency.clone())` — unconditional, no default short-circuit
   (`BranchConcurrency` is `Copy`).
4. Public helper for the benchmark and external hosts, placed in the existing
   `route` module (`crates/camel-core/src/route.rs`, beside `compose_pipeline`):
   `pub fn scoped_pipeline(pipeline: BoxProcessor, mode: BranchConcurrency) ->
   BoxProcessor` delegating to the same wrapper (one line; doc comment: installs the
   branch mode scope around an ad-hoc pipeline — the same wrapper every pipeline
   entry uses). Unit tests reference it as `crate::route::scoped_pipeline`.
5. Keep the wrapper a thin pass-through: no metrics, no tracing, no buffering.

**Tests:**
- `branch_mode_scope_installs_the_mode`: a probe processor records
  `branch_concurrency::current()`; `BranchModeScope::wrap(probe,
  BranchConcurrency::Cooperative)` called inside a `scope(Tasks, ...)` ambient →
  the recorded value is `Cooperative` (the wrapper overrides the ambient); with
  `wrap(probe, Tasks)` inside `scope(Cooperative, ...)` → recorded `Tasks`.
- `scoped_pipeline_public_helper_matches_wrapper`: same assertions through
  `crate::route::scoped_pipeline`.

**Acceptance:**
- `cargo test -p camel-core --lib branch_mode` green.
- Clippy gate for unused items is DEFERRED to Task 2.3: run the clippy command,
  RECORD the actual exit status (expected non-zero) and the `never used` items —
  they may name ONLY `BranchModeScope`, `scope_branch_mode`, AND the
  `RouteCompilerExt.branch_concurrency` field (a read from an unused method does
  not silence `dead_code` on the field it reads). The FULL `-D warnings` gate
  (exit 0, no exceptions) is a hard acceptance of Task 2.3. `cargo fmt --check
  --all` must pass here.

- [x] 2.2

#### Task 2.3: install the scope at the four placement sites (one wrap per pipeline)

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified —
  registration finalization)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (modified —
  compile, aggregate-split pre/post, resequencer post-continuation)

**Steps:**
1. Registration: wrap the final route pipeline in `build_managed_route`'s
   finalization — at the `new_shared_pipeline_with_lifecycle(...)` call
   (route_controller.rs:~816), wrap the composed pipeline with
   `self.route_compiler_ext().scope_branch_mode(pipeline)` BEFORE the
   `new_shared_pipeline_*` call (one wrap for the registered pipeline; verify
   `build_managed_route` does not internally double-wrap through
   `compile_route_impl` — read the call chain and if both paths converge on the
   same pipeline object, wrap ONLY at the outermost finalization and say so in the
   task report).
2. Explicit compilation: wrap `compile_route_impl`'s produced pipeline
   (route_compiler_ext.rs:~737) — this serves `compile_route_definition`,
   `compile_route_definition_pipeline`, `compile_route_definition_with_generation`
   (hot-reload recompile), and `compile_route_definition_dry_pipeline` IF the dry
   path flows through it; verify with `rg "compile_route_impl
   crates/camel-core/src" ` and if the dry pipeline is composed separately, wrap
   that composition site too (still one wrap per pipeline object).
3. Aggregate-split: wrap `pre_pipeline` (route_compiler_ext.rs:~556) and
   `post_pipeline` (~:568) — the two `new_shared_pipeline(compose_pipeline(..))`
   constructions.
4. Resequencer: wrap the `post_continuation` composition
   (`compose_pipeline_with_contracts`, route_compiler_ext.rs:~620) before it is
   handed to `ResequencerService::with_config`.
5. Do NOT wrap: the detached tasks (wiretap tracker.spawn, aggregator maintenance/
   timeout, resequencer driver/timers, seda forwarders) — documented in the spec as
   unscoped; do not touch them.

**Tests:**
- Existing full crate suite stays green: `cargo test -p camel-core --lib` (Tasks is
  the default, so default-mode pipelines now run inside a Tasks scope — behaviour
  identical, wrapped; any test that asserts on pipeline STRUCTURE rather than
  behaviour and breaks here is reported as `test-design-gap` with the failing test
  name, not silently adjusted).

**Acceptance:**
- `cargo test -p camel-core --lib` green; `cargo test -p camel-core` green.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0 (the deferred
  gates from Tasks 2.1/2.2 are now satisfied — no `never used` items remain);
  `cargo fmt --check --all` exit 0.
- `rg -n "scope_branch_mode" crates/camel-core/src` shows EXACTLY the helper
  definition plus FIVE call sites — registration (route_controller.rs ~:816),
  compile (route_compiler_ext.rs ~:737), aggregate-split pre (~:556), post
  (~:568), resequencer post-continuation (~:620) — no double wrap on one
  pipeline object (report the registration-vs-compile nesting resolution).

- [x] 2.3

#### Task 2.4: propagation tests — seven removal tests + nested observation + default isolation

**Files:**
- `crates/camel-core/src/lifecycle/adapters/branch_mode_tests.rs` (new)
- `crates/camel-core/src/lifecycle/adapters/mod.rs` (modified — `#[cfg(test)] mod
  branch_mode_tests;` following the `mod split_trace_restart_tests;` pattern at
  mod.rs:30)

**Steps:**
1. Shared harness in the test module: a probe processor built exactly as
   `BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(ProcessorFn::new(
   move |ex: Exchange| { ...record branch_concurrency::current() into the
   captured Arc<Mutex<Option<BranchConcurrency>>... }))))`; a controller factory
   that builds a controller with `set_branch_concurrency(Cooperative)` (or
   `Tasks` where the test wants the default) using the existing in-crate test
   controller constructors (follow `route_controller_tests.rs` /
   `route_controller_dispatch_cancel_tests.rs` setup — registry, languages,
   beans defaults).
2. Each removal test asserts the recorded mode equals the host selection; with the
   placement wrapper removed, a direct pipeline call observes `Tasks` (default) and
   the assertion fails — that is the removal-failure property, stated in each
   test's doc comment.
3. For the hot-reload test: drive the PRODUCTION reload seam through its public
   entry — `execute_reload_actions(&ctx.runtime_execution_handle(),
   ReloadAction::Swap { ... })` — AWAIT it and assert no reload errors (do NOT
   call `apply_swap` directly: it is `pub(super)`; the actions executor is the
   reachable seam and internally dry-compiles through
   `compile_route_definition_pipeline` or the dry variant at
   reload_actions.rs:151 — follow the production call chain, do not invent a
   compile seam). The old and the new pipeline get
   DISTINCT probes (old probe records into slot A, new probe into slot B) so the
   test proves the SWAPPED pipeline (not the pre-swap one) carries the mode;
   the swap's completion is the awaited executor result (bounded — no unbounded
   wait; lint-unbounded-wait applies). Follow how `route_controller_tests.rs`
   exercises swaps.
4. For the dry-run test: compile the dry pipeline via
   `compile_route_definition_dry_pipeline` (route_controller.rs:939) and call
   the dry result's `.processor` pipeline directly (no consumer), assert the
   mode.
5. For explicit compilation: call `compile_route_definition` (route_controller.rs
   :905) — the plain explicit-compilation entry — and call the returned pipeline.
   (Steps 3-5 are three DIFFERENT seams and three different tests: no fixture
   shares an assertion between them.)
6. Builder-flow probes (moved here from Task 2.1 — they need the registration
   wrapper from Task 2.3): build a context through
   `CamelContextBuilder::build()` WITH `.branch_concurrency(Cooperative)` in
   BOTH construction arms — once WITHOUT a supervision config, once WITH a
   supervision config set — register a route whose step is the probe processor,
   call the registered pipeline, and assert the probe observed `Cooperative`
   (catches an omitted `set_branch_concurrency` call in either arm of build()).
7. For aggregate-split pre/post: build the aggregate-split topology the way
   existing aggregate-split tests do (`rg -l "aggregate_split|AggregatorConfig"
   crates/camel-core/src --include="*tests*"` and follow), drive an exchange
   through, capture the probe from BOTH the pre pipeline and the post pipeline
   (post via the completion-emission path, acknowledged with a bounded channel —
   the forward loop's emission; no unbounded wait).
8. For the resequencer continuation: build a route with a resequencer step whose
   post-continuation ends in the probe, drive entries until the continuation fires
   (size-completion policy, acknowledged bounded), assert the mode recorded inside
   the continuation.
9. Nested observation test: multicast step whose branch contains a split step
   containing the probe; controller Cooperative → probe records `Cooperative`;
   controller Tasks → `Tasks`. (No wrapper of its own — this test pins the
   inheritance property, not a placement; it is removal-sensitive to the
   ENCLOSING pipeline wrapper: removing that wrapper must make it fail too.)
10. Default isolation test: build a SECOND route under default (`Tasks`) selection on
   the same controller infrastructure; invoke its pipeline inline (direct-style, on
   the same task) INSIDE a manual
   `branch_concurrency::scope(Cooperative, fut)`; the probe records `Tasks` — a
   default pipeline never inherits the enclosing cooperative scope.
11. Mutation verification (the spec's "fails when the wrapper is removed"
    property, proven once per site): for EACH of the seven removal tests AND the
    nested observation test, temporarily remove the corresponding wrapper (one
    line: the site's `scope_branch_mode(...)` call), run that one test, record
    the failing exit, restore the line, record the passing exit. Seven + one
    recorded mutation pairs (name, removed-exit, restored-exit) go in the task
    report.

**Tests:**
- `registration_installs_host_branch_mode`: Cooperative controller → registered
  route pipeline records `Cooperative` when called; doc comment: fails if the
  registration wrapper is removed (records default `Tasks`).
- `compilation_installs_host_branch_mode`: same via
  `compile_route_definition_pipeline`.
- `hot_reload_swap_carries_host_branch_mode`: after swap, new pipeline records
  `Cooperative`.
- `dry_run_pipeline_carries_host_branch_mode`: dry pipeline records `Cooperative`
  when invoked directly.
- `aggregate_split_pre_pipeline_carries_host_branch_mode`: pre pipeline records
  `Cooperative`.
- `aggregate_split_post_pipeline_carries_host_branch_mode`: post pipeline records
  `Cooperative`.
- `resequencer_continuation_carries_host_branch_mode`: continuation records
  `Cooperative`.
- `nested_split_in_multicast_observes_host_mode_both_selections`: Cooperative →
  `Cooperative`, Tasks → `Tasks`, no nested wrapper.
- `default_pipeline_inline_from_cooperative_scope_stays_default`: probe records
  `Tasks` inside the manual cooperative scope.
- `builder_cooperative_flows_through_build_non_supervision_arm`: builder with
  `.branch_concurrency(Cooperative)`, no supervision config → probe observes
  `Cooperative` (catches an omitted setter call in that arm).
- `builder_cooperative_flows_through_build_supervision_arm`: same with a
  supervision config set → probe observes `Cooperative` (other arm).

**Acceptance:**
- `cargo test -p camel-core --lib branch_mode_tests` green.
- Mutation-verification pairs recorded for all 8 mutation-sensitive tests
  (7 removal + nested), each with the removed-run failing exit and the
  restored-run passing exit.
- TDD red-first does NOT apply to this task (production wrapper code from Tasks
  2.2-2.3 is already correct when these land): the per-site mutation runs ARE
  the red evidence, recorded as above.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt
  --check --all` exit 0.

- [x] 2.4

#### Task 2.5: ADR-0101 interaction tests — load surface unchanged, runtime join safety

**Files:**
- `crates/camel-core/src/transacted_segment.rs` (modified — extend the existing
  `#[cfg(test)] mod tests`, one test module per scenario group)
- `crates/components/camel-sql/src/producer.rs` (modified — extend its test module
  for the admission-order unit tests; the admission in `run_joined_statement`
  returns BEFORE any DB lend on all three failure paths, so these are unit tests
  without a database)

**Steps:**
1. Loader-surface test (camel-core, near the transacted walk tests —
   `transacted_walk.rs` or `commands_tests.rs` hold the existing rejection cases;
   follow them): with a controller whose branch concurrency is `Cooperative`, assert
   the ADR-0101 load rejections produce the SAME typed errors as under default —
   enumerate the constructs from the ADR: parallel split reaching a joined SQL step,
   multicast reaching one, wiretap reaching one, StreamList reaching one, seda:
   escape reaching one, an ASYNC BROKER HANDOFF reaching one (the Kafka-style
   send-to-broker-then-continue construct the existing rejection tests cover —
   `rg -n "kafka|broker" crates/camel-core/src/transacted_walk.rs
   crates/camel-core/src/lifecycle/application/commands_tests.rs` to find the
   fixture; if the broker construct is only exercised in a component crate, cite
   that existing test as the Tasks-leg coverage and mirror it through the loader
   here), a SQL step on a foreign datasource, a SQL step on an unnamed datasource,
   a nested transacted block. One test, one construct per assert; the comparison
   must be STRUCTURAL, not string-based: extract the `TransactionError` (or the
   relevant typed error) from the `CamelError` in BOTH runs and compare the
   extracted values directly (variant + fields) — formatted-string comparison is
   not accepted here.
2. Legal-parallel-EIP test (camel-core load level): a transacted block containing a
   parallel split that reaches NO joined SQL step loads successfully under
   `Cooperative` AND under `Tasks` — same typed outcome, no new rejection.
3. Runtime join-safety (camel-core `transacted_segment.rs` tests): with a
   `BLOCK_SESSION` installed (follow the existing in-file test that constructs
   `BlockSession::new` at transacted_segment.rs:296):
   - a COOPERATIVE branch body reads `current_block_session()` → `Some` (visibility
     proven);
   - a branch body whose step has NO baked join scope records that it does not join
     (this test OWNS the spec's Auto bullet: the probe records the Auto step
     consulted no joinable scope and the block's transaction is unaffected);
   - TASKS (spawned) branch body reads `current_block_session()` → `None` (the
     documented invisibility, asserted); when the fixture needs a baked
     `JoinScope` in a spawned branch, install it INSIDE the spawned future
     (task-locals do not cross `tokio::spawn`).
4. Runtime producer-level tests (camel-sql producer test module, NO database —
   reuse the existing no-DB fixtures: `joined_step_producer` /
   `noop_block_session` around producer.rs:2509-2588; the producer's admission
   returns before any lend on every failure path): call the REAL producer inside
   each branch shape:
   - COOPERATIVE branch + `Managed` step with a baked scope DIFFERENT from the
     block session's scope → `TransactionError::JoinScopeMismatch` naming expected
     and found scope ids;
   - TASKS (spawned) branch + same step → `TransactionError::JoinSessionMissing`
     (session absent — fail-closed admission);
   - present session, FOREIGN datasource → `JoinSessionMissing`;
   - `Managed` with NO baked scope → `ManagedOutsideBlock` in BOTH modes;
   - `Auto` (no baked scope) → reaches ONLY the autonomous path: do NOT reuse
     `NoopJoinIo` for this case (it proves the JOINED path) — instead use a
     recording `DatasourceCatalog::get_pool` stub (the catalog trait's
     `GetPoolFuture<'a>` return type) that returns a distinct sentinel pool
     handle WITHOUT opening a database; assert the recording stub WAS called
     (the autonomous path ran) and the block session's lend/join I/O was NOT;
     the sentinel assertion is SEPARATE from the `TransactionError` cases (it
     asserts a call happened, not an error value), in BOTH modes;
   - every cooperative run executes under
     `branch_concurrency::scope(Cooperative, ..)` (visibility must not weaken any
     admission check); assertions extract the `TransactionError` from the
     `CamelError` and compare it DIRECTLY against the expected variant
     (structural equality on the extracted value), in both modes.
   If any of these cannot be reached without a live pool, stop and report
   `test-design-gap: <which> — proposing camel-api join-layer equivalent`
   instead of building a DB harness.

**Tests:** as enumerated in the steps (names:
`loader_rejections_identical_under_cooperative_host`,
`parallel_eip_in_non_joining_transacted_block_legal_both_modes`,
`cooperative_branch_sees_block_session_and_join_stays_scoped` — owns the spec's
Auto bullet,
`tasks_branch_block_session_invisible`,
`sql_producer_join_admission_both_modes` — the camel-sql real-producer matrix).

**Acceptance:**
- `cargo test -p camel-core --lib transacted` green; `cargo test -p
  camel-component-sql --lib` green (no DB required — the assertion paths return
  before lend; if a DB is genuinely unavoidable, report the gap per the step-4
  instruction instead of adding infra).
- `cargo test -p camel-dsl` green (loader surface rides the dsl compile path —
  the diff may not touch it, the run is the cheap proof it didn't drift).
- `cargo xtask lint-non-exhaustive` exit 0 (`BranchConcurrency` carries
  `#[non_exhaustive]`; the match in `BranchSet::new` uses a catch-all arm).
- `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo clippy
  -p camel-component-sql --all-targets -- -D warnings` exit 0; `cargo fmt --check --all`
  exit 0.

- [x] 2.5

#### Task 2.6: wrapper-overhead benchmark A/B and recorded numbers

**Files:**
- `crates/camel-core/benches/pipeline_throughput.rs` (modified — wrapped variant +
  a doc-comment block recording the measured numbers)

**Steps:**
1. Extend `bench_pipeline_throughput`: after the existing unwrapped group, add a
   wrapped variant over the SAME workload — rebuild the pipeline from the same
   `pass_through()` steps for each step_count and wrap it with
   `camel_core::route::scoped_pipeline(pipeline, BranchConcurrency::Tasks)`,
   benchmarked as `BenchmarkId::new("wrapped_steps", step_count)` for `[1, 5, 20]`.
   Import `camel_api::BranchConcurrency`.
2. Run, on this host, with `CARGO_TARGET_DIR=/home/shared/tmp/host-branch-mode/
   target`: `cargo bench -p camel-core --bench pipeline_throughput` — ONE
   invocation measures BOTH series (the unwrapped group is the in-run baseline;
   the criterion `main-baseline` binary from the pre-change run was deleted with
   the target dir and is NOT a comparison target). The historical pre-change
   numbers (steps/1 391 ns, steps/5 1.06 µs, steps/20 3.609 µs medians, this
   host, 2026-12-17) are INFORMATIONAL context only.
3. Record the numbers at TRACKED locations OUTSIDE the change directory (a new
   file inside `openspec/changes/host-branch-mode/` would change the blessed
   artifact set):
   - a doc-comment block at the top of `benches/pipeline_throughput.rs`: the
     unwrapped vs wrapped table (median + throughput per step count), the deltas
     in ns and %, the host note (same machine, same target dir, same invocation,
     2026-12-17), and the historical pre-change medians as context;
   - a bd note on `rc-41p3f.2` (from the repo root:
     `cd /home/kenny/dev/rust-camel && bd update rc-41p3f.2 --append-notes "<table +
     conclusion>"`);
   - the mission park JSON carries the same table (STAGE 4 requirement).
   One-line conclusion recorded with the numbers: the default-mode wrapper
   overhead is measured and accepted for isolation (owner precedence). The
   numbers are EVIDENCE, not a gate: no threshold, no pass/fail criterion, no
   baseline comparison requirement is asserted anywhere.

**Tests:**
- The bench compiles and runs: the step-2 single invocation IS the acceptance
  check (two measured series in one run — unwrapped group and wrapped group;
  the historical pre-change medians are CONTEXT in the doc comment, not a third
  measured series). No separate `--quick` verification run.
- The bench file's doc-comment block names both measured series (unwrapped,
  wrapped) plus the historical context numbers for steps/1, steps/5, steps/20.

**Acceptance:**
- `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0 (bench included);
  `cargo fmt --check --all` exit 0.
- The bench-file doc-comment block committed with the numbers; the bd note
  recorded (report the bd update exit); NO file added or modified under
  `openspec/changes/host-branch-mode/` by this task; no criterion threshold
  asserted anywhere.

- [x] 2.6

## Gate sweep reminder (STAGE 4, after both phases)

Run from the worktree, polled in-turn:
`cargo test -p camel-processor` · `cargo test -p camel-core` ·
`cargo test -p camel-core --test hexagonal_architecture_boundaries_test` ·
`cargo test -p camel-api` · `cargo test -p camel-component-direct` ·
`cargo test -p camel-component-sql --lib` · `cargo test -p camel-dsl` ·
`cargo clippy` for camel-api, camel-processor, camel-core,
camel-component-direct, camel-component-sql `--all-targets -- -D warnings` ·
`cargo fmt --check --all` · `cargo xtask lint-unwrap` · `lint-unsafe-safety` ·
`lint-test-sleep` · `lint-unbounded-wait` · `lint-cancel-tokens` ·
`lint-non-exhaustive` ·
`bash scripts/gates-local.sh` (transient unit, exit code read in-turn) ·
`openspec validate host-branch-mode --type change --json` · the recorded
benchmark numbers (bench-file doc comment + bd note + park JSON).
