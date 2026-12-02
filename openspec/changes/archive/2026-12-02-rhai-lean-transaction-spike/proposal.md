# Proposal: rhai-lean-transaction-spike

## Why

bd rc-k5yum (phase 1 of rc-m01r9): one one-key write into `properties.buf`
forces ~6 full passes and ~5 full drops per mutating evaluation — deep JSON
clone (`lib.rs:1390`), `json_to_dynamic` over every node (`converter.rs`),
`working_copy` per container (`lib.rs:741`), the differ walk (a native,
non-allocating comparison, `transaction.rs:37`), the whole-changed-entry clone
(`transaction.rs:74`), and clone + `dynamic_to_value` (`converter.rs:170`).
The published-binary baseline (2026-12-02) is linear in buffer size with no
large historical regression since v0.56. The pinned "converted once per
evaluation" contract counts inbound conversions only (`CONVERT_NODE_VISITS`),
so the outbound and diff passes are invisible to the committed bound tests. The e_opus consultation
(`.opencode/fleet/inbox/reference/e-opus-rhai-perf-2026-12-02.md`) recommends a
"lean transaction" (path-level deltas, drop guard) — phase 2, ~700–900 LOC —
must not start before a spike validates its two load-bearing pieces: the
`dynamic_matches_json` comparator and the path-level patch.

## What Changes

All inside `crates/languages/camel-language-rhai`, all test-only on the
production path:

- `design.md` recording the delta protocol (comparator branch table, path-level
  `Set`/`Remove` rule, array/type-change rule, restore rule for drop/timeout/
  cancellation, the two deliberate behaviour differences, the rejected
  designs, and the five prescribed test names).
- Three test-only counters: `OUTBOUND_NODE_VISITS` (`converter.rs`),
  `DIFF_NODE_VISITS` (`transaction.rs`), `GUARD_FALLBACK_CLONES`
  (`transaction.rs` static, incremented at the pre-`spawn_blocking` container
  clone site in `lib.rs`). Production builds compile them out.
- A `#[cfg(test)]` prototype: `dynamic_matches_json(post, pre)` + path-level
  patch build/apply, plus the oracle equivalence test
  `prototype_writeback_equals_map_deltas_on_random_inputs`.
- Five prescribed tests (see tasks.md); existing probe/contract tests
  (`each_eval_converts_each_bound_value_exactly_once`,
  `repeated_evaluations_do_not_accumulate_copies`, the mission-664 probe) are
  NOT rewritten here — that is deliberate phase-2 work.

Explicitly excluded: production wiring of the prototype, the drop guard,
`camel-api` changes, new dependencies, wall-clock claims, docs rewrites.

## Acceptance criteria

- The five prescribed tests pass and pin today's counter readings exactly:
  `dynamic_matches_json_agrees_on_every_scalar_kind`,
  `dynamic_matches_json_agrees_on_nested_maps_and_arrays`,
  `prototype_writeback_equals_map_deltas_on_random_inputs`,
  `outbound_counter_is_zero_today`, `diff_counter_counts_the_full_walk_today`.
- No production behaviour change: every added Rust item sits behind
  `#[cfg(test)]` (or is compiled out outside tests); `openspec validate`
  passes with `skip_specs`.
- Gates green (fmt, build, clippy registry, crate tests, workspace lib tests,
  `gates-local.sh`), exit codes recorded in the park.
- The park records counter readings, oracle totals, and the phase-2 start list.

## Risk budget

Spike-only code ceiling ~300 LOC (consultation) across counters, prototype,
oracle and tests: if the fixture generator outgrows the comparator or the
prototype starts looking like the implementation, stop and park with findings.
No wall-clock measurements or assertions; pass/drop decisions for phase 2
come from visit/conversion counts, not timings.

Bd: rc-k5yum (under rc-m01r9).
