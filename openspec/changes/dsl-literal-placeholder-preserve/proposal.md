# Proposal: dsl-literal-placeholder-preserve

bd: rc-luew6 (part B of the e_opus 773 split; v1-c per ruling 778 — the
escape codec is dropped). Affected crates: **camel-dsl only** (plus
spec/docs deltas). No new dependencies.

## Why

Environment and job-argument interpolation runs before route parsing and is
trusted (ADR-0032), so a whole-scalar `${env:…}` token whose value holds
`${...}` compiles as a LIVE Simple slot in route value positions. The
runtime probe (first commit, `probe-log.md`) proves the damage today: a
whole-scalar env value equal to a slot puts the header value on the wire
(`probe_4f_whole_scalar_slot_value`), the prefix join
`$$${env:NAME}` with `NAME={header.h}` does the same
(`probe_4e_prefix_join_attack`), and the split opener
`${env:S}${env:D}{unknown}` assembles a data-built escape
(`probe_2_split_opener_inserted_slash_and_dollar`). Data must never
assemble a live slot.

## What Changes

- **Whole-scalar span = pure data:** at protected route-value positions a
  scalar that is exactly one `${env:…}` / `${arg:…}` token lowers to a
  literal carrying the raw resolved value — it never compiles with
  Simple, and nothing is escaped or decoded. For the always-Simple log
  forms the literal keeps the value's backslashes (declared fidelity
  change vs today's collapse).
- **Joined span = value check:** an inserted span next to authored text
  or another span fails the load when its value contains `$`, `{`, `}`
  or ends in `\` (the error names position and span, never the value);
  otherwise today's bytes stay exactly. No adjacency or parity analysis.
- **Cap unchanged:** `check_source_len` sees the same bytes as today;
  the load/fail boundary does not move.
- **Unchanged:** authored escape products (`$${env:X}` keeps today's
  behavior), authored-escape defaults (rc-seeu7), nested leaves,
  unprotected positions, splice, job path (rc-xn23m), materialization.
- **Declared compat break:** joined values containing `$`, `{`, `}` or
  ending in `\` now fail the load; migration: make the span the whole
  scalar. Recorded in the delta.

## Acceptance criteria

- The ruling-778 proof set passes, each test naming its probe:
  probe1/1b canon pins; probe4f whole-scalar literal; probe4e and probe2
  load errors; probe4c joined interior backslash; the 16384-byte
  whole-scalar cap boundary; the bare-log whole-scalar backslash delta.
- One test per rule; tests committed before code.
- Position table over the 19 step-container owner structs; unprotected
  rows byte-identical; error messages never contain the value.
- Lanes: `cargo test -p camel-dsl`, `cargo test -p camel-core --lib
  --features test-support`, fmt, clippy `-D warnings`, gates-local exit 0.

## Risk budget

Single-crate change; the Simple decoder is untouched. The declared break
(joined dirty values fail the load) replaces an unsafe today-behavior and
carries a migration note. Out of bounds: any escaping/decoding of
inserted bytes, any adjacency analysis, changes at unprotected positions,
the splice/job paths, materialization, or new dependencies.
