# Design: rhai-lean-transaction-spike

Phase-1 spike for the lean transaction (e_opus consultation 2026-12-02, bd
rc-k5yum under rc-m01r9). Everything ships test-only; nothing wires into the
production evaluation path; `camel-api` is untouched.

## Approach

Three deliverable groups in `camel-language-rhai`:

1. **Counters** (test-only, `thread_local!` + `Cell<usize>` under `#[cfg(test)]`,
   the established `CONVERT_NODE_VISITS` pattern):
   - `OUTBOUND_NODE_VISITS` (`converter.rs`) — one increment per
     `dynamic_to_value` invocation (mirrors the inbound counter).
   - `DIFF_NODE_VISITS` (`transaction.rs`) — one increment per
     `rhai_values_differ` invocation.
   - `GUARD_FALLBACK_CLONES` (static in `transaction.rs`) — unit: one
     whole-container deep clone event on the mutating handoff path.
     Incremented at the pre-`spawn_blocking` clone site (`lib.rs`
     `evaluate`: `headers.clone()`/`properties.clone()`/`body.clone()` —
     3 events per evaluation today), which runs on the caller thread, so a
     single-threaded test reads its own delta. These are the clones the
     phase-2 drop guard eliminates with `mem::take`; a phase-2 "fallback
     clone" happens only when the guard's `Arc::try_unwrap` fails.

   Baseline construction for the exact counter pins (tests 4 and 5): one
   flat `buf` property holding N scalar entries; the script writes the
   lexicographically LAST key, so today's differ (which short-circuits at
   the first mismatch, `maps_differ`) walks all N children before it —
   `N + 1` differ visits around `map_deltas`, `N + 1` outbound visits for
   the whole-`buf` write-back, `N + 2` for each counter around
   `eval_mut_sync` (the extra +1: unchanged text body diff / scalar result
   conversion). Exact values are verified empirically at implementation and
   pinned with comments.
2. **Prototype** (`#[cfg(test)]` module in `transaction.rs`): the comparator
   `dynamic_matches_json`, the path-delta builder, and the patch applier, plus
   stats (node visits, conversions) the oracle accumulates for the park note.
3. **Oracle**: `prototype_writeback_equals_map_deltas_on_random_inputs` —
   deterministic xorshift RNG (no new dependency), bounded fixed-seed run
   (seed constant + case count pinned in the test), random property maps +
   random mutation programs (the "scripts" in miniature: set/change/remove/add
   with type changes, nesting, unicode keys, occasional refusal values —
   char, blob, NaN, bad `JsonNumber` token). Both write-backs run over the
   same `(pre_json, post_rhai)` pair, and each applies to its OWN deep copy
   of the original JSON, exactly as production applies deltas starting from
   the original owned map (`lib.rs:1029-1039`). Results compare
   value-for-value (serde_json object equality is order-insensitive under
   `preserve_order`); `Err` outcomes must agree (no commit on either side).
   First-error-label parity is NOT claimed — the exact error a production
   commit would surface is a phase-2 check. The oracle is strengthened by
   three deterministic pins alongside the random run (asserted in the same
   test): a one-leaf `Set` produces exactly ONE outbound conversion (proves
   path descent, not whole-entry replacement); a removal leaves survivor
   order intact (`shift_remove`); a refusal after a valid pending change
   leaves the destination untouched (validate-all-then-commit).

## Prescribed tests (mission-fixed names, all in this change)

1. `dynamic_matches_json_agrees_on_every_scalar_kind` — scalar branch table
   vs today's differ, pinning signed zero, int-vs-float, canonical wide
   integers vs rejected tokens.
2. `dynamic_matches_json_agrees_on_nested_maps_and_arrays` — nested shape
   mismatches and shape-preserving agreement.
3. `prototype_writeback_equals_map_deltas_on_random_inputs` — oracle +
   deterministic pins above.
4. `outbound_counter_is_zero_today` — the name refers to the phase-2 target
   (zero EXTRA full-map write-back conversions beyond the touched entry;
   consultation target "outbound 1"); the assertion pins today's reality
   (~N) so phase 2 rewrites it deliberately, the same pattern as the
   mission-664 probe pins.
5. `diff_counter_counts_the_full_walk_today` — differ visits across a full
   walk.

## The delta protocol (phase-2 contract, validated by this spike)

### `dynamic_matches_json(post, pre)` — branch by branch, mirroring `json_to_dynamic`

Returns `true` iff `post` is the `Dynamic` that `json_to_dynamic(pre)` would
produce. All comparisons are native and borrowed (`read_lock`/`as_int`-style
accessors); a failed downcast is a non-match; script-level rhai `==` is never
used. Dispatch key = post's type; each branch constrains pre's backing:

| post (`Dynamic`)          | matches `pre` (`Value`) iff                                            |
|---------------------------|------------------------------------------------------------------------|
| int `i`                   | `pre` Number with `as_i64() == Some(i)`                                 |
| `JsonNumber` token `t`    | `pre` Number, `as_i64()` None, `as_u64() == Some(u)`, `u.to_string()==t`|
| float `f`                 | `pre` Number, `as_i64`/`as_u64` None, `as_f64()==Some(x)`, `x.to_bits()==f.to_bits()` |
| bool `b`                  | `pre == Bool(b)`                                                        |
| string `s`                | `pre == String(s)`                                                      |
| unit                      | `pre == Null`                                                           |
| map                       | `pre` Object, same length, every key present and recursively matching   |
| array                     | `pre` Array, same length, pairwise recursive match                      |
| char, blob                | never matches (non-matching inbound images; they DO convert outbound)   |
| FnPtr, Instant, stream marker, `JsonValue`, exotic | never matches AND refused outbound — conservative delta |

The `None`/`None` guards on the float branch pin the type boundary: JSON `2`
vs script `2.0` is a type change (today's differ agrees via its `Kind`
discriminant), not a match. One documented divergence from today's differ:
floats compare by `to_bits` (prescribed), so `-0.0` vs `0.0` produces a delta
where `PartialEq` saw none — value equality is unaffected
(`serde_json::Number` treats them equal), only the serialization token may
normalize. `NaN` post values differ under both rules and refuse outbound.

### Path-level deltas

`build_path_deltas(post_map, pre_obj, path)` produces `Set{path, value}` /
`Remove{path}`:

- post key absent from pre → `Set` at that path (whole subtree, converted).
- pre key absent from post → `Remove` at that path.
- both present, both maps → recurse (this is the win: `buf.k1 = 42` on an
  N-entry map yields exactly one leaf delta).
- both present, anything else → `dynamic_matches_json` decides; a difference
  is a whole-value `Set` at that path. **Arrays and type changes never
  descend**: the pairwise/array rule lives in the comparator, and the patch is
  a whole-value `Set` at that path.
- All `dynamic_to_value` conversions happen during the build, before any
  commit; a refusal aborts with nothing applied (same
  validate-all-then-commit envelope as `map_deltas`).
- Application mutates a one-time deep copy of the pre map: existing keys
  assign in place (`preserve_order` IndexMap keeps their position), new keys
  append, removals use `shift_remove` (survivor order preserved).

### Restore rule (drop / timeout / cancellation — phase-2 guard, recorded here)

The blocking worker BORROWS the originals immutably (they move into an `Arc`
via `mem::take` — no clone on the handoff) and returns only a validated
patch; it never mutates the originals. On success the async side recovers
ownership (`Arc::try_unwrap`) and applies the patch. On eval error, unwinding
panic, timeout, or future drop, the originals are restored WITHOUT applying:
move-back when ownership is recovered, and — only while the worker still
holds its `Arc` reference (timeout/drop race) — a fallback CLONE from the
`Arc` into the exchange (`GUARD_FALLBACK_CLONES` counts those in phase 2),
restoring the as-of-dispatch state. The exchange never observes a partial
transaction; removals keep `shift_remove` semantics. Phase 1 does NOT
implement the guard.

### Two deliberate behaviour differences (phase 2, not this spike)

1. Untouched keys keep JSON insertion order; today every converted container
   re-sorts through the rhai `BTreeMap` (`converter.rs:117-123`).
2. Error timing stays eager for bound keys: a key the script touches that
   cannot convert still aborts the write transaction; failures on untouched
   keys become unreachable (today every entry converts pre-eval, so a
   refusal anywhere fails the whole evaluation before the script runs).

### Rejected designs (consultation, binding on phase 2)

- **Custom `Dynamic` proxy** — `type_of` wrong, standard map functions take
  `&mut Map`, `max_map_size` unenforced, `let m = properties.buf` would write
  through (value semantics broken), and the index chain still writes `buf`
  back whole.
- **COW/Arc maps + mutation counter on `Exchange`** — `properties` is a pub
  `HashMap` (`exchange.rs`); nothing can force writers to bump a counter;
  fixing that is a breaking workspace change and only skips a compare.
- **Cache keyed by a mutation counter** — phase 3 only; without a counter it
  needs an O(N) compare every evaluation and doubles memory.

## Affected crates

- `camel-language-rhai` only: `#[cfg(test)]` counters, `#[cfg(test)]`
  prototype module, five prescribed tests. No production-path change; release
  builds compile the additions out. `camel-api` untouched.

## Architecture boundaries

Languages layer only. Generic conversion targets (`"property entry"`) stay
payload-blind per the Exchange-data trust boundary and `EvalMeta` discipline;
the prototype reuses `dynamic_to_value` unchanged, so no new error surface and
no runtime key ever enters a diagnostic.

## Spec impact

`skip_specs: true` (`.openspec.yaml`): a spike that ships no behaviour change
— no requirement, scenario, or capability surface moves. The phase-2 change
owns the real spec delta (docs contract `docs/src/languages/rhai.md` revision,
probe rewrites, lazy-conversion requirements). Acceptance wording is the
checkable form: every added Rust item compiles out outside tests.

## Alternatives considered

Real-script oracle (full `eval_mut_sync` vs prototype pipeline): rejected —
for write-back equivalence, direct mutation programs carry the same
differential power at a fraction of the LOC and runtime, and the script
surface itself is unchanged by construction and covered by existing tests.
Wall-clock micro-benchmarks: rejected by the order — pass-and-allocation
counters only.

## Size budget

One code ceiling for the whole spike: ~300 LOC of added Rust (counters,
prototype, oracle machinery, and the five tests together), with the existing
stop-and-park rules — if the fixture generator outgrows the comparator, or
the prototype starts looking like the phase-2 implementation, stop and park.
