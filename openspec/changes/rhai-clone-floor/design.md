# Design: rhai-clone-floor

## Spec impact — skip_specs: true

No requirement moves. The canonical promises this change touches —
"Transactional mutating write-back is unchanged" (`rhai-engine-reuse`) and the
rhai binding refinement with AMENDMENT 4 reader semantics
(`language-value-boundary`) — stay true for every caller that awaits or drops
the evaluating future: same commit values, same reader answers, same
Skip/Pruned/Full decisions, and error behaviour identical except for the
documented µs-scale application window after validation (see Known caveats).
The guard makes an existing promise (`RhaiMutatingExpression`'s documented
"if evaluation fails, all changes are rolled back atomically") structurally
true instead of clone-true. The acceptance table is mission measurement, not
capability surface. Per the mission order, `skip_specs: true` is declared in
`.openspec.yaml` with this rationale; `openspec validate` must stay clean.

## Known caveats (owner-accepted, amendment 2, 2026-12-04)

1. **Leaked future regression.** If an in-flight `evaluate` future is leaked
   (`mem::forget`, `Box::leak`, `ManuallyDrop`, a leaked task), the guard
   `Drop` never runs and the exchange is left permanently holding `Default`
   placeholders: empty headers, empty properties, `Body::Empty`. The
   originals are leaked with it (also a memory leak). Today's clone-upfront
   code leaves the exchange intact in this case — this is a regression for
   the leak escape hatch, accepted by owner decision. It MUST be stated on
   the rustdoc of `RhaiMutatingExpression` (the rendered documentation of its
   `evaluate` behaviour — the place readers meet it), with the text:
   "If the evaluating future is leaked (mem::forget, Box::leak,
   ManuallyDrop, a leaked task), its Drop never runs: the exchange is left
   permanently holding default placeholders (empty headers, empty
   properties, Body::Empty) and the original containers are leaked with it.
   Callers that await or drop the future are unaffected."
   (Wording-deviation record, holistic review 2026-12-04: the landed rustdoc
   expands this quote — it adds the guard-custody precondition (post-take),
   the alive-future unobservability of caveat 2, and the clone-based-handoff
   contrast — while carrying every mandated claim; accepted as the
   improvement it is rather than reworded back to the quote.)
2. **Alive-future unobservability.** While the future is alive the
   placeholders are unobservable through the `&mut Exchange` borrow; every
   caller that awaits or drops the future gets the old behaviour back. The
   regression surface is exactly the leak paths of caveat 1.
3. **Timing wording.** All claims of "identical timing" are replaced by
   "identical except for the documented µs-scale application window after
   validation". Timeout error class, detail message, as-of-dispatch restore,
   and no-partial-commit are unchanged.
4. **Destructor ordering covers every `Body` variant.** `Bytes` can carry a
   custom owner just as `Stream` does; the commit/Drop ordering rules below
   are stated and implemented for the `Body` value as a whole, not for one
   variant: the original body `Arc` is always dropped LAST on the
   replacement path and recovered by move first on the restore path, so a
   panicking destructor of ANY variant cannot strand a partial transaction.
5. **Performance targets are not waived by the blessing.** ALL FOUR classes
   govern and any miss parks the mission with the numbers and the diagnosis:
   A ≤0.05 ms, C ≤0.06 ms, and the no-regress bounds B ≤1.90 ms, D ≤2.0 ms.

## Approach

One crate, one layer, one shape: ownership instead of copying.

1. **Guard (ported from mission-667 branch, reviewed, verified on all five
   exit paths).** `MutatingEvalGuard::take` `mem::take`s `input.headers`,
   `properties`, `input.body` into `Arc`s (exchange holds `Default`
   placeholders; unobservable while the future is alive — `evaluate` holds
   `&mut Exchange`, so only a leaked future (Known caveats 1-2) can expose
   them). The
   dispatch closure receives only `Arc` clones. `commit` recovers with
   `unwrap_or_clone_arc` (`Arc::try_unwrap`, counted `GUARD_FALLBACK_CLONES`
   fallback on failure) and applies the validated deltas; `Drop` restores any
   container not committed (move-back, or counted clone while the worker
   still holds a handle). `unwrap_or_clone_arc` is the SOLE fallback site.

   Exit-path ownership table (guard holds originals; worker borrows):

   | exit | worker handles | guard does | exchange sees |
   |---|---|---|---|
   | success | released before `Ready` (tokio 1.54.1 closure-consumed guarantee; 667 probe, same tokio in this tree) | `commit`: try_unwrap Ok, apply deltas, assign | committed result |
   | eval error | released (worker returned `Err`) | `Drop`: try_unwrap Ok, move back | as-of-dispatch |
   | worker panic | released during unwind | `Drop`: try_unwrap Ok, move back (0 fallback events) | as-of-dispatch |
   | timeout | HELD (worker alive) | `Drop`: try_unwrap Err, counted clone per surviving `Arc` (the gated test pins exactly 3; not a production guarantee) | as-of-dispatch |
   | future drop | HELD (worker alive) | `Drop`: counted clone per surviving `Arc` (gated test pins exactly 3) | as-of-dispatch |
   | future leak post-take (ACCEPTED) | HELD forever | `Drop` never runs; exchange left with `Default` placeholders, originals leaked | leaked placeholders — owner-accepted regression |
   | replacement-destructor unwind | released | `commit` panic while dropping the original body `Arc` LAST | complete NEW state on all three (never mixed) |
   | future drop before first poll | never dispatched | `Drop`: move back (0 events) | as-of-dispatch |

   No non-leaked exit path EXPOSES a temporary placeholder or a partial
   transaction: the guard restore runs before `evaluate` returns, the applier
   is panic-free (only `HashMap` insert/remove on validated `serde_json`
   values), and a legitimately-empty exchange commits empty maps — exposed
   emptiness happens only through the owner-accepted leak path above.

   **Destructor-panic ordering (every `Body` variant).** A `Body` value can
   carry a custom owner in ANY variant (`Stream`'s boxed user stream,
   `Bytes`' custom owner), so its teardown can run foreign code. `commit` and
   `Drop` are therefore ORDERED for the `Body` value as a whole so that even
   a panicking destructor of any variant cannot strand a partial
   transaction. THIS OVERRIDES THE 667 ORDER — do not port 667's
   `commit` replacement arm verbatim (it dropped the original body
   `Arc` BEFORE assigning the replacement, the exact panic window):
   - `commit` with an assigned body: recover/apply/assign headers, then
     properties, then assign the new body (drops the `Empty` placeholder —
     trivial), and drop the ORIGINAL body `Arc` last. MIR ORDERING: the slot
     is cleared with `drop(self.body.take());` — NOT `self.body = None;`,
     which is drop-then-write and would leave a zombie `Some(Arc<Body>)`
     (strong count already zero) if the destructor panics mid-drop; the
     guard's post-panic `Drop` would then clone partially-destroyed data
     over the committed state. With take-then-drop the field is `None`
     before any destructor runs, the guard's `Drop` no-ops, and a panic in
     that final drop leaves the complete NEW state on all three containers.
   - `commit` with an unassigned body: move the original back FIRST
     (`try_unwrap` is a move — no destructor runs; the unreachable
     clone-fallback's leftover-`Arc` drop would panic after the assignment,
     leaving complete as-of-dispatch state), then headers, then properties.
   - `Drop`: headers, properties, body last — a panic in the body fallback's
     leftover-`Arc` drop happens after the body assignment, leaving complete
     as-of-dispatch state.

   **Timeout boundary (documented deviation, inherent to the prescribed
   protocol).** Today the deadline covers eval + validation + delta
   application (all inside the worker). Under the borrow protocol the worker
   cannot apply deltas to the originals (the guard must retain them for
   restore; `&mut` through an `Arc` is impossible, and worker-side recovery
   would deep-clone). The deadline therefore covers eval + validation;
   application runs on the async side immediately after the join resolves —
   synchronous, no `await` between the `Ok` resolution and the assignments,
   so the timer cannot preempt it. The divergence window: an evaluation whose
   validation completes within the application window before the deadline
   commits successfully where the old code could return Timeout with no
   commit. The window is bounded by the delta-application time (µs-scale at
   5001 entries; deadline default 5000 ms). Timeout error class, detail
   message, as-of-dispatch restore, and the no-partial-commit guarantee are
   unchanged; on timeout the application code never runs.

2. **Worker protocol change (rewritten for the binding plan; NOT ported).**
   `eval_mut_sync` takes `body: &Body`, `headers: &Arc<HashMap<..>>`,
   `properties: &Arc<HashMap<..>>` and returns `(Value, Option<entry deltas>,
   Option<entry deltas>, Option<Body>)`. It `Arc::clone`s the incoming maps
   (no deep copy) for the reader views as today, computes the identical
   pre/post/diff pipeline, and returns the validated deltas WITHOUT
   recovering the JSON maps. Rationale: a whole-map return would force
   `Arc::unwrap_or_clone` inside the worker while the dispatch closure still
   holds its handle — a guaranteed success-path deep clone of exactly the
   0.15 ms this change removes. Deltas move across the boundary as a `Vec`
   (cheap move); async-side application onto the recovered originals
   reproduces today's step-8 result bit-identically (same deltas, same base
   maps, untouched entries keep their original value handle). The applier is
   infallible, so no new failure mode moves to the async side; validation-
   error timing is unchanged (all validation stays in the worker; the
   TIMEOUT boundary is the one documented deviation above).

3. **Test gate (ported).** `GateChannels`/`TestGate`/`GateHandle` +
   `register_test_gate` (`__lean_gate()` hook, registered only when channels
   are installed; production always `TestGate::disabled()`) and the
   `#[cfg(test)]` constructor `create_mutating_expression_with_test_gate` —
   the gated-worker technique the restore tests need.

4. **Five test call sites adapt** (`eval_mut_sync[_with_plan]` callers): a
   test-side helper applies the returned deltas onto cloned originals,
   reproducing the old four-tuple so existing counter/oracle assertions
   stand unchanged.

5. **Test matrix (prescribed six + panic pin + exact counter readings).**
   - `handoff_performs_no_container_clone_on_success` — counter delta 0,
     exchange holds the committed values.
   - `dropped_future_restores_containers_without_applying` — gated worker,
     owning future dropped mid-eval; exactly 3 fallback events; all three
     containers back, unchanged.
   - `timeout_restores_containers_without_applying` — gated worker +
     `execution_timeout_ms`; exactly 3 fallback events; restore before
     release.
   - `eval_error_restores_containers_without_applying` — Err; delta 0
     (worker completed); 10-iteration loop pins non-flap.
   - `worker_panic_restores_containers` — panic hook registered alongside
     the gate (test-only `__test_panic()`), join error; delta 0; restored.
   - `skipped_container_is_not_cloned_either` — class-A script (reader-only
     access keeps `Skip`); delta 0; `property("k")` answers the pre-run JSON
     including the `Fn("property").call("k")` coerced-string form.
   - `exchange_never_observes_a_partial_transaction` — late outbound refusal
     (headers deltas computed, properties outbound conversion refused);
     asserts ALL THREE containers unchanged.
   - Gate synchronization uses an ITERATION-BOUNDED spin (fixed retry count,
     no clock comparison) — no wall-time assertion anywhere in the tests.
   - `docs/src/languages/rhai.md`: the sentence "The caller-side exchange
     field clones are still paid; the saving covers conversion, binding, and
     diff only" becomes false under this change and is rewritten factually
     (no invented numbers); the rest of the cost section is audited for the
     same staleness.

## Affected crates

- `camel-language-rhai`: guard + protocol in `src/lib.rs`; counter comment
  update in `src/transaction.rs`; `docs/src/languages/rhai.md` only if a
  sentence becomes false (audit, no invented numbers).

## Architecture boundaries

Languages layer only; the `MutatingExpression` trait contract
(`camel-language-api`) is unchanged — `evaluate(&mut Exchange)` signature and
error types; evaluation semantics identical except for the documented µs
application window and the owner-accepted leak caveat. No Runtime/DSL/
Components surface.

## From 667 vs rewritten

Ported: guard struct/take/commit/Drop, `unwrap_or_clone_arc`, gate machinery,
restore-test technique, `assert_dispatch_state_restored` helper. Rewritten:
worker return protocol (deltas, not recovered maps), commit application
(entry deltas instead of path deltas), all binding-plan counter/oracle test
adaptations, prescribed tests. Probe evidence: 667's tokio 1.54.1
closure-consumed-before-Ready pin (version verified identical in this tree).
