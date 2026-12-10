# Tasks: silent-loss-audit-fixes

Single-phase change (design.md has no `## Phases` section). Crate:
`camel-processor` only. Blessed design: `design.md` @ bless hash
`sha256:f43020dbbe674f98fedebaa1e461041682c3d3e6afbe6eec9855d50419863808`.

**Environment (every cargo command):**
`CARGO_TARGET_DIR=/home/shared/tmp/silent-loss-audit-fixes/target TMPDIR=/home/shared/tmp`
(never run cargo without `CARGO_TARGET_DIR`).

**Ruling 700 binding conditions** (`.opencode/fleet/inbox/reference/ruling-700-red-evidence-2026-12-10.md`),
carried into Tasks 1.1/1.2: (1) extraction commit is a pure code move with a
recorded green suite run; (2) red evidence as three literal park fields
(compile-error text at `d8dc279d5`, full assertion-failure text at the
extraction commit, the extraction commit sha); (3) positive control green on
the extraction commit and after the fix; (4) extraction and fix are separate
commits, each named in the report; (5) resequencer/aggregator tests stay
assertion-red on true `d8dc279d5` — never relaxed to the extraction standard.

**Deliverable coverage:** Tasks 1.1+1.2 = order deliverable 1 (splitters) and
the archive part of 4; Task 2.1 = deliverable 2 (+ its part of 4); Task 3.1 =
deliverable 3 (+ its part of 4); deliverable 5 (spec decision) is complete in
blessed design.md (`skip_specs: true`) — no task.

**Do NOT touch (audited safe/cancel-only):** multicast_segment.rs,
recipient_list.rs, the aggregator sweep handle area, resequencer/stream.rs,
resequencer/batch.rs, tar_splitter gzip-decode join (`split_tar_gz_bytes`,
the `:298` site — already maps JoinError), wire_tap.rs,
streaming_split_segment.rs. Do not change timeouts, backpressure bounds,
entry limits, or duplicate policy.

**Panic-payload discipline (all tasks):** every new panic/JoinError handler
extracts the message and then `std::mem::forget`es the payload
(`split_segment.rs:335` precedent). Never call `JoinError::into_panic()`
without an `is_panic()` guard — use `try_into_panic()` / guarded paths.
New code uses `expect("reason")`, never `unwrap()` (lint-unwrap).

## camel-processor — archive splitters

### Task 1.1: Extract the archive drain seam (pure code move, NO behaviour change)

**Files:**
- `crates/camel-processor/src/archive_splitter.rs` (modified: add drain helper)
- `crates/camel-processor/src/tar_splitter.rs` (modified: use helper; extract mapper)
- `crates/camel-processor/src/zip_splitter.rs` (modified: use helper; extract mapper)

**Steps:**
1. In `archive_splitter.rs` add:
   ```rust
   pub(crate) fn archive_reader_stream<T, F>(
       mut rx: tokio::sync::mpsc::Receiver<Result<T, CamelError>>,
       reader_join: tokio::task::JoinHandle<()>,
       _archive_kind: &'static str,
       to_exchange: F,
   ) -> Pin<Box<dyn Stream<Item = Result<Exchange, CamelError>> + Send>>
   where
       T: Send + 'static,
       F: Fn(T) -> Exchange + Send + 'static,
   ```
   returning `Box::pin(async_stream::stream! { ... })` whose body is the
   EXISTING drain structure moved verbatim: `while let Some(result) =
   rx.recv().await { match result { Ok(item) => yield
   Ok(to_exchange(item)), Err(e) => yield Err(e) } }`. In THIS task the
   stream ends after the drain loop — do NOT add any JoinError handling
   (that is Task 1.2). So `-D warnings` passes on this commit: the body
   contains `drop(reader_join);` after the drain loop (transitional — the
   post-drain await replaces it in Task 1.2, which also renames
   `_archive_kind` to `archive_kind` and uses both), and the parameter is
   underscore-prefixed until used. Add a doc comment noting the
   reader-death check is added by the follow-up commit. Import what the
   file needs (`tokio::sync::mpsc`, `tokio::task::JoinHandle`,
   `futures::Stream`, `std::pin::Pin` — mirror the import style of
   `tar_splitter.rs`). NOTE: do NOT create `panic_detail.rs` in this
   task — its helpers are unused until Task 1.2 and `-D warnings` fails
   on dead code. Callers pass the kind argument positionally ("TAR"/"ZIP")
   as shown in steps 2-3; remove `mut` from the caller rx bindings
   (`let (tx, rx) = mpsc::channel(..)` at `tar_splitter.rs:349` and
   `zip_splitter.rs:108`) — only the helper parameter needs `mut`, and an
   unused-mut on the moved caller binding is a `-D warnings` failure.
2. In `tar_splitter.rs`: move the `Ok(entry)` arm body of
   `tar_entry_stream`'s drain loop (current lines ~517-566: `TarEntryData`
   destructure, `Message`/`Exchange` construction, header stamping) into
   a PRIVATE module function `fn tar_entry_to_exchange(parent: &Exchange,
   entry: TarEntryData) -> Exchange` (same code, `parent` taken by
   reference; keep the stale-header stripping and all `CAMEL_TAR_ENTRY_*`
   stamps byte-for-byte). The fn must NOT be `pub(crate)`: `TarEntryData`
   is module-private and a crate-visible signature over it is a
   private-in-public compile error; the mappers are only used inside
   their own files. Replace the detached `tokio::task::spawn_blocking`
   at the `:364` site with
   `let reader_join = tokio::task::spawn_blocking(move || { ... });` and
   replace the `while let Some(result) = rx.recv().await { match ... }`
   drain with:
   ```rust
   let entries = crate::archive_splitter::archive_reader_stream(
       rx, reader_join, "TAR",
       move |entry| tar_entry_to_exchange(&parent, entry),
   );
   for await result in entries { yield result; }
   ```
   MOVE `parent` into the mapper closure — do NOT clone it
   (`Exchange::clone` copies state and omits the in-flight claim,
   `camel-api/src/exchange.rs:378-393`; nothing after the `for await`
   uses `parent`). The `Err(e) => yield Err(e)` behaviour must be
   identical to today.
3. In `zip_splitter.rs`: same transformation. Move the `Ok(entry)` arm body
   (current lines ~310-330+: `ZipEntryData` destructure, `Body::Empty` vs
   `Body::Bytes` selection, header stamping) into a private
   `fn zip_entry_to_exchange(parent: &Exchange, entry: ZipEntryData) ->
   Exchange` (same private-visibility reasoning); capture the
   spawn_blocking handle at `:130` as `reader_join`; replace the drain
   with `archive_reader_stream(rx, reader_join, "ZIP", move |entry|
   zip_entry_to_exchange(&parent, entry))` + `for await`, moving `parent`
   into the closure.
4. Run `CARGO_TARGET_DIR=/home/shared/tmp/silent-loss-audit-fixes/target
   TMPDIR=/home/shared/tmp cargo build -p camel-processor` — compiles clean.

**Tests:**
- `well_formed_tar_streams_every_entry_and_ends_clean` (in
  `tar_splitter.rs` `#[cfg(test)]`): setup — build a two-entry TAR in memory
  with `tar::Builder` + `header.set_size`/`append_data` (mirror the existing
  builder usage at `tar_splitter.rs:1273-1281`; entries `a.txt` = `b"hello"`,
  `b.txt` = `b"world"`); action — call the public
  `split_tar_bytes(parent, Bytes::from(archive), config)` with the same
  `TarSplitConfig` shape the neighbouring tests use; collect every item via
  `futures::StreamExt::next` wrapped in
  `tokio::time::timeout(Duration::from_secs(5), ..)` at each call site; assert
  — exactly 2 items, both `Ok`, paths `a.txt`/`b.txt` with matching bodies,
  then one more bounded `next()` returns `None`. Command:
  `CARGO_TARGET_DIR=/home/shared/tmp/silent-loss-audit-fixes/target
  TMPDIR=/home/shared/tmp cargo test -p camel-processor
  well_formed_tar_streams_every_entry_and_ends_clean -- --nocapture`.
  Expected: GREEN on this commit (this is ruling-700 positive control (3)).
- `well_formed_zip_streams_every_entry_and_ends_clean` (in `zip_splitter.rs`
  `#[cfg(test)]`): setup —
  `make_zip_with_files(vec![("a.txt", b"hello"), ("b.txt", b"world")])`
  (existing helper at `zip_splitter.rs:412`, signature
  `fn make_zip_with_files(files: Vec<(&str, &[u8])>) -> Vec<u8>`); action —
  public `split_zip_bytes(parent, Bytes::from(archive),
  ZipSplitConfig::default())` using the same config shape the neighbouring
  zip tests use; bounded collect; assert — 2 `Ok` items with
  expected paths/bodies, then `None`. Same command shape with the zip test
  name. Expected: GREEN on this commit.

**Acceptance:**
- `git diff <base>..HEAD -- crates/camel-processor/src/tar_splitter.rs
  crates/camel-processor/src/zip_splitter.rs` contains NO new error paths:
  the moved code is byte-equivalent logic (pure move; no `JoinError`
  handling anywhere in this commit).
- `CARGO_TARGET_DIR=... TMPDIR=/home/shared/tmp cargo test -p camel-processor`
  fully green (record the summary line — this is the ruling-700 condition (1)
  recorded suite run).
- `cargo fmt -p camel-processor --check` exit 0;
  `CARGO_TARGET_DIR=... cargo clippy -p camel-processor --all-targets -- -D
  warnings` exit 0.
- COMMIT this task as its own commit (ruling-700 condition (4)); report the
  commit sha as `extraction_sha`.

- [x] 1.1

### Task 1.2: Reader-death becomes an error, never a clean end (fix + red evidence)

**Files:**
- `crates/camel-processor/src/archive_splitter.rs` (modified: post-drain join check)
- `crates/camel-processor/src/panic_detail.rs` (new)
- `crates/camel-processor/src/lib.rs` (modified: add `mod panic_detail;`)
- `crates/camel-processor/src/tar_splitter.rs` (modified: regression test)
- `crates/camel-processor/src/zip_splitter.rs` (modified: regression test)

**Steps:**
1. Write the two regression tests FIRST (see Tests below). Run them against
   the current working tree (= `extraction_sha` from Task 1.1 + these tests,
   unfixed): both must FAIL at the second-item assertion. Record the FULL
   literal failure text of each (ruling-700 condition (2), field (ii)) —
   `extraction_sha` comes from Task 1.1's report.
2. Capture the main compile-failure evidence (ruling-700 condition (2),
   field (i)): create a throwaway detached probe worktree
   `git -C /home/shared/rust-camel-worktrees/silent-loss-audit-fixes worktree
   add --detach /home/shared/tmp/silent-loss-audit-fixes/redprobe d8dc279d5`,
   apply ONLY the two test additions to that worktree's
   `tar_splitter.rs`/`zip_splitter.rs` (copy the `#[cfg(test)]` additions;
   they reference `archive_reader_stream`, which does not exist at
   `d8dc279d5`), run the two test commands there with the same env vars,
   record the literal compile-error text, then `git -C
   /home/shared/rust-camel-worktrees/silent-loss-audit-fixes worktree remove
   --force /home/shared/tmp/silent-loss-audit-fixes/redprobe`.
3. Create `crates/camel-processor/src/panic_detail.rs` (new module,
   registered as plain `mod panic_detail;` in `lib.rs`, alphabetical
   position near the other `mod` lines) with two `pub(crate)` functions:
   - `pub(crate) fn take_panic_message(payload: Box<dyn Any + Send>) -> String` —
     downcast to `&str` then `String` (`payload.downcast_ref::<&str>()`,
     `payload.downcast_ref::<String>()`), else `"<non-string panic payload>"`;
     AFTER extracting the message call `std::mem::forget(payload)` (payload
     Drop must not run outside catch_unwind — `split_segment.rs:289-335`
     discipline) and return the message.
   - `pub(crate) fn join_error_parts(join_err: tokio::task::JoinError) -> (bool, String)` —
     returns `(join_err.is_panic(), detail)`; when `is_panic()`, detail =
     `take_panic_message(join_err.try_into_panic().expect("is_panic() guarded try_into_panic"))`;
     when cancelled, detail = `"reader task was cancelled"`.
   (Helper creation is deliberately AFTER both red captures so each capture
   is a pure test-only delta.)
4. NOW the fix, in `archive_reader_stream`: remove the transitional
   `drop(reader_join);`, rename `_archive_kind` to `archive_kind`, and
   after the drain loop add
   ```rust
   if let Err(join_err) = reader_join.await {
       // Any JoinError (panic or cancellation) means the archive did NOT
       // end — never launder it into a clean end-of-stream.
       let (_is_panic, detail) =
           crate::panic_detail::join_error_parts(join_err);
       yield Err(CamelError::ProcessorError(format!(
           "{archive_kind} archive reader failed before end of archive: {detail}"
       )));
   }
   ```
   `join_error_parts` guards payload extraction with `is_panic()` (never an
   unguarded `into_panic()`) and forgets the payload; for a cancelled
   reader the detail is `"reader task was cancelled"`. An `Ok(())` join →
   the stream ends exactly as today (no extra item).
5. Run the two regression tests: both GREEN. Run the positive controls from
   Task 1.1: still GREEN (ruling-700 condition (3), after-fix leg). Update
   `archive_reader_stream`'s doc comment: replace the transitional note
   ("reader-death check is added by the follow-up commit") with the final
   contract wording (any JoinError → `Err`, `Ok` join → clean end).
6. Run the full crate suite.

**Tests:**
- `tar_reader_panic_yields_error_not_clean_end` (in `tar_splitter.rs`
  `#[cfg(test)]`): setup — `mpsc::channel::<Result<TarEntryData,
  CamelError>>(2)`; `tokio::sync::oneshot` gate; `spawn_blocking` reader
  closure: `tx.blocking_send(Ok(TarEntryData { index: 0, path:
  "a.txt".into(), size: 5, data: b"hello".to_vec()
  })).expect("entry send")`, then `let _ = gate_rx.blocking_recv()`, then
  `panic!("tar reader exploded mid-archive")`; action — build
  `archive_reader_stream(rx, reader_join, "TAR", move |e|
  tar_entry_to_exchange(&parent_clone, e))` (parent cloned before the
  stream so the closure owns its copy); bounded `next()` #1 → release
  the gate (`gate_tx.send(())`); bounded `next()` #2; bounded `next()` #3;
  assert — item #1 is `Ok` with `CamelTarEntryPath == "a.txt"`; item #2 is
  `Err(CamelError::ProcessorError(msg))` where `msg` contains `"TAR"` and
  the literal payload text `"tar reader exploded mid-archive"`; item #3 is
  `None` (the stream ends after the error, it does
  not loop). Command: `CARGO_TARGET_DIR=...
  TMPDIR=/home/shared/tmp cargo test -p camel-processor
  tar_reader_panic_yields_error_not_clean_end -- --nocapture`. Expected:
  RED at `extraction_sha` working tree (assertion on item #2 fails —
  stream ends cleanly), RED-as-compile-error at `d8dc279d5`, GREEN after
  the fix.
- `zip_reader_panic_yields_error_not_clean_end` (in `zip_splitter.rs`
  `#[cfg(test)]`): identical shape with `ZipEntryData { index: 0, path:
  "a.txt".into(), size: 5, compressed_size: 5, crc32: Some(0), is_dir:
  false, compression: "Stored".into(), data: b"hello".to_vec() }` and
  `zip_entry_to_exchange`; assert item #2 message contains `"ZIP"` and the
  literal payload text `"zip reader exploded mid-archive"`. Same command
  shape with the zip test name. Expected: same
  three-way red/green pattern.

**Acceptance:**
- Report contains, VERBATIM: (a) the compile-error text at `d8dc279d5` for
  each test, (b) the full assertion-failure text at `extraction_sha` for
  each test, (c) `extraction_sha`, (d) this (fix) commit's sha.
- `cargo test -p camel-processor` fully green; fmt/clippy clean (same
  commands as Task 1.1 acceptance).
- The drain-loop behaviour for the reader's OWN error items is unchanged
  (an `Err` item still surfaces exactly once; the reader then completes
  normally and the join is `Ok` — no double error).
- Cancel-on-drop preserved: dropping the stream mid-drain still leaves the
  blocking task exiting on its own (`blocking_send` fails) — no new abort,
  no `.abort()` call anywhere.

- [x] 1.2

## camel-processor — resequencer

### Task 2.1: Shutdown-time continuation panic is observable; flush drain survives

**Files:**
- `crates/camel-processor/src/resequencer/mod.rs` (modified: driver-task catch, join backstop, actor join, regression test)

**Steps:**
1. Write the regression test FIRST (see Tests below). Capture its red
   evidence at true `d8dc279d5` with the throwaway detached probe worktree
   mechanics, inline: `git -C
   /home/shared/rust-camel-worktrees/silent-loss-audit-fixes worktree add
   --detach /home/shared/tmp/silent-loss-audit-fixes/redprobe d8dc279d5`,
   apply ONLY the test addition to that worktree's
   `crates/camel-processor/src/resequencer/mod.rs` (copy the `#[cfg(test)]`
   additions), run the test command there with the same env vars, record
   the literal failure text, then `git -C
   /home/shared/rust-camel-worktrees/silent-loss-audit-fixes worktree
   remove --force /home/shared/tmp/silent-loss-audit-fixes/redprobe`
   (here the test COMPILES at main —
   it only uses `ResequencerService::with_config`, `BoxProcessor`, tower
   `Service`, `ResequencePolicy`, `MetricsCollector` — and fails at the
   assertion level). Record the literal failure text. Remove the probe
   worktree afterwards.
2. Post-driver task (spawned at `mod.rs:236`): replace
   ```rust
   let mut proc = post.clone_inner();
   match proc.call(ex).await { ... }
   ```
   with
   ```rust
   let mut proc = post.clone_inner();
   let outcome = AssertUnwindSafe(async move { proc.call(ex).await })
       .catch_unwind()
       .await;
   match outcome {
       Ok(Ok(_)) => {}
       Ok(Err(e)) => { /* existing warn arm + metrics, byte-identical */ }
       Err(panic_payload) => {
           let detail = crate::panic_detail::take_panic_message(panic_payload);
           tracing::error!(
               route = route_id.as_deref().unwrap_or("unknown"),
               payload = %detail,
               "resequencer post-driver: user continuation panicked; exchange failed post-ack, flush drain continues"
           );
           if let Some(ref m) = metrics {
               m.increment_errors(
                   route_id.as_deref().unwrap_or("unknown"),
                   "resequencer:post_continuation_panic",
               );
           }
       }
   }
   ```
   (imports: `futures::FutureExt`, `std::panic::AssertUnwindSafe` — the
   async block puts the INVOCATION of `proc.call(ex)` inside the caught
   region so a synchronous panic in user `call()` is caught too, mirroring
   `split_segment.rs:297-338`. `take_panic_message` forgets the payload.)
   The loop CONTINUES after a caught panic — do not `return`/`break`.
3. Post-driver join backstop (Step 5 of `shutdown`, `mod.rs:459-467`): keep
   the 5 s deadline and the existing deadline-`warn!` arm byte-identical;
   add handling of the join outcome inside the deadline:
   `Ok(Ok(()))` → nothing; `Ok(Err(join_err))` where
   `join_err.is_panic()` →
   ```rust
   let (_is_panic, detail) =
       crate::panic_detail::join_error_parts(join_err);
   tracing::error!(
       route = self.route_id.as_deref().unwrap_or("unknown"),
       payload = %detail,
       "resequencer post-driver task panicked during shutdown flush"
   );
   ```
   (`join_error_parts` forgets the payload); a cancelled `JoinError` keeps
   its current silent treatment; the outer `Err(_elapsed)` arm keeps its
   existing `warn!` text.
4. Actor join (Step 2 of `shutdown`, `mod.rs:424-427`): keep the 5 s
   deadline; replace `let _ =` with a match: `Ok(Ok(()))` → nothing;
   `Ok(Err(join_err))` where `is_panic()` →
   `tracing::error!(payload = %detail, "resequencer actor task panicked
   during shutdown; already-emitted results are unaffected but buffered
   input is lost")` via `join_error_parts`; cancelled → keep current
   silent treatment; `Err(_elapsed)` → keep current treatment (silent),
   per the mission order ("deadline expiry keeps its current treatment").
5. Run the crate suite.

**Tests:**
- `panicking_post_continuation_is_observable_at_shutdown` (in
  `resequencer/mod.rs` `#[cfg(test)]`): setup — test-local `ErrorRecorder`
  (`Arc<Mutex<Vec<(String, String)>>>` recording `(route, error_type)` in
  `increment_errors`; other `MetricsCollector` methods empty — mirror the
  mock shape of `aggregator.rs:2360-2374`); test-local `FlushTwoPolicy`
  implementing `ResequencePolicy` (`accept` → `vec![]`, `flush` → two
  marker exchanges with `Body::Text("panic-marker")` and
  `Body::Text("ok-marker")`, `name` → `"flush-two"`); test-local
  `PanicFirstPost` implementing `tower::Service<Exchange>` (mirror
  `CapturePost` at `mod.rs:527-553`): `call` — for body `"panic-marker"`,
  PANICS SYNCHRONOUSLY inside `call` itself, BEFORE constructing/returning
  the future (`fn call(&mut self, exchange: Exchange) -> Self::Future { if
  is_panic_marker(&exchange) { panic!("continuation exploded"); } ...
  }`) — this is deliberate: the test must fail if the implementation
  leaves the `call()` INVOCATION outside the caught region (e.g.
  `AssertUnwindSafe(proc.call(ex))` without wrapping it in an async
  block); for any other body, forwards the exchange through an
  `mpsc::unbounded_channel` capture; build
  `ResequencerService::with_config(Arc::new(FlushTwoPolicy),
  BoxProcessor::new(post), 64, vec![], ResequencerConfig { metrics:
  Some(recorder.clone()), route_id: Some("test-route".into()),
  ..Default::default() })` where `post` is the `PanicFirstPost` Service
  instance holding the capture channel's sender (construct it exactly as
  `CapturePost` is constructed at `mod.rs:562-567`: build the unbounded
  channel, move the sender into the service struct, keep the receiver in
  the test); action —
  `service.shutdown(StepShutdownReason::RouteStop).await` (bind the
  result); then bounded capture wait
  `timeout(Duration::from_millis(500), capture_rx.recv())`; then read the
  recorder; assert — (a) shutdown returned `Ok(())`; (b) the capture
  received the `"ok-marker"` exchange (delivery continues past the
  panicking exchange) and never receives `"panic-marker"`; (c) the
  recorder contains exactly one entry with route `"test-route"` and error
  type `"resequencer:post_continuation_panic"`. Command:
  `CARGO_TARGET_DIR=... TMPDIR=/home/shared/tmp cargo test -p
  camel-processor panicking_post_continuation_is_observable_at_shutdown
  -- --nocapture`. Expected: compiles at true `d8dc279d5`, RED there at
  assertion level — on main the panicking post-driver task dies, the
  `"ok-marker"` is never delivered (bounded wait fails) and no metric is
  recorded; GREEN after the fix.

**Acceptance:**
- Report contains VERBATIM: the assertion-failure text at `d8dc279d5`, and
  this commit's sha.
- `cargo test -p camel-processor` fully green (existing resequencer tests
  unchanged and green); fmt/clippy clean (same commands as Task 1.1).
- Deadline arms and the ordinary `Err(e)` warn arm are byte-identical to
  today; no timeout changed; the flush drain (Step 3 of shutdown) and
  lifecycle drain (Step 6) untouched.
- No new `unwrap()`; `expect("reason")` only.

- [x] 2.1

## camel-processor — aggregator

### Task 3.1: Timeout-task panic is observable at fire time; keyed join backstop at shutdown

**Files:**
- `crates/camel-processor/src/aggregator.rs` (modified: in-task containment, shutdown_inner keyed joins, regression test)

**Steps:**
1. Read `spawn_timeout_task` (`aggregator.rs:1142-1211`+) and its single
   call site (`:881-891`) and `shutdown_inner` (`:538-568`) first.
2. Write the regression test FIRST (see Tests below). Capture its red
   evidence at true `d8dc279d5` with the throwaway detached probe worktree
   mechanics, inline: `git -C
   /home/shared/rust-camel-worktrees/silent-loss-audit-fixes worktree add
   --detach /home/shared/tmp/silent-loss-audit-fixes/redprobe d8dc279d5`,
   apply ONLY the test addition to that worktree's
   `crates/camel-processor/src/aggregator.rs`, run the test command there
   with the same env vars, record the literal failure text, then `git -C
   /home/shared/rust-camel-worktrees/silent-loss-audit-fixes worktree
   remove --force /home/shared/tmp/silent-loss-audit-fixes/redprobe`
   (the test compiles at main: `AggregatorConfig` builder,
   `AggregationStrategy::Custom`, `AggregatorService::new` +
   `with_queue_metrics`, `shutdown_inner` are all main-existing; it fails
   at the assertion level). Record the literal failure text. Remove the
   probe worktree.
3. In-task containment in `spawn_timeout_task`: add a parameter
   `queue_metrics: Option<(Arc<dyn MetricsCollector>, String)>` (the fn is
   already `#[allow(clippy::too_many_arguments)]`; the call site passes
   `self.queue_metrics.clone()`). Inside the sleep-fires branch, keep the
   cancel check and the self-handle-removal (`:1170-1175`) EXACTLY where
   they are; then wrap the remaining user-code section (bucket removal +
   `aggregate()` + `late_tx.try_send` emit) in
   ```rust
   let outcome = AssertUnwindSafe(async { /* existing section, BORROWS */ })
       .catch_unwind()
       .await;
   ```
   On `Err(panic_payload)`: `let detail =
   crate::panic_detail::take_panic_message(panic_payload);`
   `tracing::error!(key = %key, payload = %detail, "aggregator timeout
   task panicked while completing bucket; bucket is lost and reported")`,
   and if `let Some((m, label)) = &queue_metrics` then
   `m.increment_errors(label, "aggregator:timeout_task_panic")`. Then
   `return` (the task ends normally — the map, the rearm path, and the
   live-cap accounting are untouched). `Ok(())` → exactly today's
   behaviour. Ownership: the caught block is `async { ... }` (BORROWS, no
   `move`): the existing section only borrows (`key`, `strategy`,
   `late_tx`, `discard` all stay alive in the enclosing task closure), and
   the post-catch log still needs `key`. Imports:
   `futures::FutureExt`, `std::panic::AssertUnwindSafe`
   (mirror `split_segment.rs:239-240`).
4. `shutdown_inner` keyed joins: collect `Vec<(String, JoinHandle<()>)>`
   from `guard.drain()` instead of dropping the keys. Inside the existing
   outer `tokio::time::timeout(Duration::from_secs(5), async { ... })`
   (5 s bound UNCHANGED), match each `handle.await` result separately:
   `Ok(())` → nothing; `Err(join_err)` where `join_err.is_panic()` →
   `let detail = crate::panic_detail::join_error_parts(join_err).1;`
   `tracing::error!(key = %key, payload = %detail, "aggregator timeout
   task panicked (handle still registered at shutdown)")` + the same
   `increment_errors(label, "aggregator:timeout_task_panic")` when
   `self.queue_metrics` is installed; `Err(_)` cancelled →
   `tracing::warn!(key = %key, "aggregator timeout task handle was
   cancelled at shutdown")` (defensive only — the rearm path removes the
   old handle BEFORE aborting it at `:871-874`, so this arm guards other
   abort sources). The outer `Err(_elapsed)` outcome keeps today's
   treatment (`let _ =` — silent) — do not change it.
5. Run the crate suite.

**Tests:**
- `panicking_timeout_task_is_observable_at_shutdown` (in
  `aggregator.rs` `#[cfg(test)]`): setup —
  `#[tokio::test(start_paused = true)]` (house pattern
  `aggregator.rs:1856`); test-local `ErrorRecorder` mock — an
  `Arc<Mutex<Vec<(String, String)>>>` of `(route, error_type)` pairs
  recorded in `increment_errors`, which then calls `notify_one()` on an
  owned `tokio::sync::Notify` (stored-permit semantics make the
  check/notify race safe; the trait's 5 methods are all shown in the
  `QueueDepthRecorder` shape at `aggregator.rs:2362-2374`; the other 4
  methods are empty bodies);
  config `AggregatorConfig::correlate_by("key")
  .complete_on_timeout(Duration::from_millis(50))
  .strategy(AggregationStrategy::Custom(f)).build().unwrap()` where
  `f: AggregationFn = Arc::new(move |_acc: Exchange, _next: Exchange| {
  let tx = fire_slot.lock().expect("fire slot lock").take();
  if let Some(tx) = tx { let _ = tx.send(()); }
  panic!("aggregation exploded") })` — the callback sends on a oneshot
  (`tokio::sync::oneshot::channel::<()>()`; the sender sits in an
  `Arc<std::sync::Mutex<Option<Sender<()>>>>` captured by `f` —
  `AggregationFn` is `Fn` (`camel-api/src/aggregator.rs:19`) and
  `Sender::send(self, ..)` CONSUMES the sender, so a direct capture is
  E0507: take the sender into a local under the lock, release the lock,
  then send) IMMEDIATELY BEFORE panicking; the test holds the receiver
  and receiving the signal proves the timer FIRED and the aggregation
  callback was ENTERED, which is what makes the
  red-on-main mean "reporting missing", not "timer never fired" (`advance`
  does not guarantee awakened timers have run — tokio-1.54.1
  `src/time/clock.rs:198-215` — so do NOT assert on `timeout_handles`
  emptiness as a fire proof; assert the oneshot instead) (`use
  camel_api::aggregator::{AggregationFn, AggregationStrategy};` — mirror
  `aggregator.rs:1549-1552`); `AggregatorService::new(config, late_tx,
  registry, cancel).with_queue_metrics(recorder.clone() as Arc<dyn
  MetricsCollector>, "aggregator:test")` (mirror the
  `QueueDepthRecorder` tests at `:2420-2421` for the exact construction);
  action — feed TWO same-key exchanges through the service the way the
  neighbouring tests do (`svc.ready().await.unwrap().call(ex).await`),
  building each exchange with the in-file `make_exchange("key", "A",
  "data")` helper (`aggregator.rs:2210` area) so both land in the same
  correlation bucket; a single exchange would never invoke the
  `AggregationFn`: fold uses the first exchange as accumulator
  (`aggregator.rs:1249-1254`); advance paused time past the completion
  timeout (`tokio::time::advance(Duration::from_millis(60)).await`);
  then await the callback's oneshot under a Tokio timeout
  (`tokio::time::timeout(Duration::from_secs(2), fire_rx).await`) and
  REQUIRE `Ok(Ok(()))` from it (assert
  `matches!(received, Ok(Ok(())))` — a timeout `Err` and a dropped
  channel must both fail the assert as SETUP errors, so true main fails
  on missing REPORTING, not on setup); then wait for the
  metric with the TOKIO clock only — a
  `tokio::time::timeout(Duration::from_secs(2),
  recorder.wait_for_kind("aggregator:timeout_task_panic")).await`
  helper that loops: check the recorded pairs, else
  `notify.notified().await` and re-check (event-driven, NO wall-clock
  `Instant` deadlines and NO sleep-polling — mixing wall-clock deadlines
  with paused Tokio time makes the red ambiguous between "timer never
  fired" and "reporting missing"; `notify_one()` + `notified()` is
  race-safe via Notify's stored permit); then `svc.shutdown_inner().await`; assert — (a) the
  recorder contains exactly one entry with route `"aggregator:test"` and
  error type `"aggregator:timeout_task_panic"`; (b) `shutdown_inner`
  completed (returned). Command: `CARGO_TARGET_DIR=... TMPDIR=/home/shared/tmp
  cargo test -p camel-processor
  panicking_timeout_task_is_observable_at_shutdown -- --nocapture`.
  Expected: compiles at true `d8dc279d5`, RED there — the oneshot signal
  IS received (timer fired, callback entered, task died at the panic),
  the metric wait times out (reporting missing); GREEN after the fix.

**Conductor close-out (binding, executed by the mission conductor after
all tasks complete — recorded here so the gate list is in the plan):**
- `bash scripts/gates-local.sh` under a transient systemd unit with the
  worktree as its working directory and BOTH env vars passed explicitly,
  result captured with `--wait`:
  ```
  systemd-run --user --unit=gates-silent-loss-audit-fixes --collect --wait \
    -p WorkingDirectory=/home/shared/rust-camel-worktrees/silent-loss-audit-fixes \
    -p Environment="CARGO_TARGET_DIR=/home/shared/tmp/silent-loss-audit-fixes/target" \
    -p Environment="TMPDIR=/home/shared/tmp" \
    bash scripts/gates-local.sh
  ```
  (`--wait` blocks until the unit exits and reports its status; the
  conductor reads the exit code in the same turn — never detach-and-end).
- Park records: the three literal red-evidence fields for the archive
  tests (compile text at `d8dc279d5`, assertion text at `extraction_sha`,
  `extraction_sha`), the resequencer/aggregator red texts at `d8dc279d5`,
  both archive commit shas (extraction + fix), per-site treatment
  rationale, `CARGO_TARGET_DIR` size vs the 25 G cap, and the full gate
  table. ANY ruling-700 condition breach → STOP and park again (approval
  voids).

**Acceptance:**
- Report contains VERBATIM: the assertion-failure text at `d8dc279d5`, and
  this commit's sha.
- `cargo test -p camel-processor` fully green (existing aggregator tests —
  including `test_shutdown_awaits_timeout_handles` at `:2249` and the
  handle-leak test at `:2196` — unchanged and green); fmt/clippy clean
  (same commands as Task 1.1).
- The self-handle-removal position, the cancel branch, the rearm path
  (`:861-895`), `max_timeout_tasks` accounting (`:849-853`), and the 5 s
  `shutdown_inner` bound are unchanged. No new `unwrap()`.
- `CARGO_TARGET_DIR=/home/shared/tmp/silent-loss-audit-fixes/target
  TMPDIR=/home/shared/tmp cargo test --workspace --lib` exits 0.
- Report notes the exact
  `#[tokio::test(start_paused = true)]`/`advance` mechanics used, so the
  determinism claim in the park is concrete.

- [x] 3.1
