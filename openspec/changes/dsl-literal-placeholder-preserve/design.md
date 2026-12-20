# Design: dsl-literal-placeholder-preserve (part B, v1-c — no escape codec)

bd: rc-luew6. Ruling 778 option (c): the escape/decode mechanism is
DROPPED. F1, F2 and F4 of the parked escape design all came from one
source — encoding inserted bytes into Simple source makes every boundary
case (backslash parity, cap growth, leading-`$` partners) part of the
spec. The probe shows no encoding is needed: a whole-scalar span is pure
data and can bypass Simple; a joined span is safe without escaping when
its value holds no metacharacters. Crate scope: **camel-dsl ONLY** (plus
spec/docs). No new dependencies. Part A
(`simple-template-escapes`, landed `c0960d1fb`) is read, not changed.
`.bless.json` was reset — no prior verdicts or caps are carried.

## Carrier scope (aligned with the actual code paths)

Protection lives in the **YAML parse-tree walk**
(`interpolate_value`, the canonical route-source carrier:
`interpolate_yaml_source_with_provenance`, consumed by discovery's YAML
arm). The following carriers are OUT OF SCOPE and stay byte-identical
(rc-xn23m owns extending them):

- the legacy whole-text splice `interpolate_env_with`;
- the **JSON route carrier** — `parse_json_routes_with_env` splices the
  raw text first and returns on success (`json.rs:487-513`), so a
  successful JSON load never reaches a tree walk;
- the `camel-cli` job path (`interpolate_with_args`) — consequently
  `${arg:…}` tokens are NOT claimed: on the route path they fail closed
  exactly as today (no substitution, no span), and on the job path
  nothing changes;
- route-template materialization (never runs env interpolation).

`set_header_if_absent` is REST-generated with generated values
(`rest.rs:606-626`), never authored — no walk reaches it — and is NOT a
protected position.

## Probe baseline (commit `717fb6597`; outcomes in `probe-log.md`)

19 passing tests pin today's behavior. The rows this design cites:

- `probe_1_route_file_dollar_dollar_header` / `probe_1b_...`: route-file
  `$${header.h}` evaluates the whole slot (`B`); `$$$${header.h}`
  renders `$` + slot (`$B`). **Canon stays.**
- `probe_4f_whole_scalar_slot_value`: a whole-scalar env value
  `${header.h}` becomes a live slot today (wire `B`) — the defect rule 1
  removes.
- `probe_2_split_opener_inserted_slash_and_dollar` and
  `probe_4e_prefix_join_attack`: joined spans with metacharacter values
  assemble data-built escapes/slots today — rule 2 turns both into load
  errors.
- `probe_4c_windows_path_undoubled` (whole-scalar form) /
  `probe_4d_default_trailing_backslash_resolves`: `C:\tmp` and `C:\`
  reach the wire correctly today.
- `probe_8_over_length_slot_bearing_scalar_fails_today` /
  `probe_8b_over_length_plain_literal_loads_today`: the cap sees today's
  bytes — rule 3 keeps the boundary byte-identical.
- `probe_9_bare_log_double_backslash_today` /
  `probe_9b_log_message_value_double_backslash_today`: the bare log
  collapses a substituted double backslash today; the gated
  `log.message` value mapping keeps it verbatim.
- `probe_4a_dollar_dollar_env_token`: the `$${env:X}` escape product
  still compiles and fails at runtime today — **unchanged in v1-c**.
- `probe_5_gate_caller_inventory`: two `bare_string_value_source` call
  sites serve the gate positions; bare sequences under `set_body` die in
  `SetBodyConfig` validation.
- `probe_9c_bare_log_cap_boundary_with_backslash_loads_today`: its
  16384-byte joined value ends in `\` — under rule 2 that document is a
  load error (declared compat break). The probe-stale annotation is
  recorded in `probe-log.md`; the whole-scalar cap boundary gets a NEW
  test (below).

## Definitions

- **Substitution match**: one actual regex match of `env_regex` on the
  authored scalar, at substitution time — never a rescan of any product.
- **Whole span**: a substitution match whose match range covers the
  ENTIRE authored scalar (`match.start() == 0 && match.end() ==
  scalar.len()`), detected at substitution time. A span produced by
  selecting a `:-` default is still a whole span, but its value is
  AUTHORED text (see rule 2's exemption) — the bypass of rule 1 applies
  to LOOKUP-resolved whole spans only.
- **Joined span**: any substitution match that is not whole (authored
  text or another match sits before/after it in the same scalar).
- **Raw value**: the sanitized substitution output — what
  `interpolate_string` emits after `sanitize_env_value` (line/paragraph
  breaks replaced by space). No other transformation exists in v1-c.
- **Protected position**: the value-source gate positions the state
  machine recognizes — bare `set_body`/`transform` string, `value:`
  wrapper of `set_body`/`transform`/`set_header`/`set_property`/
  `log.message`, bare `log:` string, and string-form `log.message` —
  over the 19 step-container owner structs. (`set_header_if_absent`
  excluded per the carrier scope.)

## The rule set (complete for v1)

### Rule 1 — whole span at a protected position: pure data, bypasses Simple

When a LOOKUP-resolved substitution match is a whole span at a protected
position, the lowered value source SHALL be `Literal` carrying the raw
value: the text is never compiled with Simple, and nothing is escaped or
decoded. This fixes `probe_4f` (an env value of `${header.h}` renders as
the literal text `${header.h}`).

- **Occurrence binding (exact, no value matching):** the walk classifies
  EVERY protected gate leaf in document order as `WholeSpan{raw_value}`
  (lookup-resolved whole span) or `Other`, producing an ordered list.
  The lowering consumes that list with a monotonic leaf counter during
  its own document-order traversal of the same gate leaves: the k-th
  gate leaf the lowering visits consumes the k-th classification.
  Binding is by scalar OCCURRENCE, never by value — an authored slot
  can never consume a data classification, because every gate leaf
  (authored or substituted) gets exactly one classification in the same
  order on both sides. Alignment is pinned by the 19-struct position
  table test; REST and MCP expansion append their steps in document
  order, preserving the alignment (pinned by the same test).
- **Bare log delta:** for the always-Simple log forms, the literal
  message text keeps the value's backslashes (`probe_9`: today they
  collapse — declared fidelity change), keeps leading/trailing
  whitespace (today Simple outer-trims its source), and an empty or
  whitespace-only value now loads as an empty/whitespace literal where
  today Simple's empty-source error fires. All three are declared
  deltas, pinned by scenarios.
- **Cap boundary (rule 3 interaction):** the bypass applies while the
  raw value is at or under the 16 KiB Simple source cap. An over-cap
  whole span is classified `Other` — TODAY's exact path follows (a
  plain value lowers to Literal and loads; a `${`-bearing value goes to
  Simple and fails `check_source_len` exactly as today). The load/fail
  boundary is byte-identical to today.
- **Defaults are authored:** a whole span whose value came from a
  selected `:-` default is classified `Other` — today's path (the
  default text is authored operator intent, and its quirks are
  rc-seeu7's scope). This keeps `probe_3`/`probe_3b` byte-identical.

### Rule 2 — joined span: value check, never adjacency analysis

At a protected position, a JOINED lookup-resolved span follows ONE rule
on its raw value:

- **Load error** if the value contains `$`, `{` or `}`, or ends in `\`.
  The error names the position and EVERY offending span (a scalar with
  two dirty spans names both) and NEVER names a value (redaction).
- **Otherwise today's bytes stay exactly** — including for an empty
  value, which contributes nothing. The guarantee is stated precisely:
  data contributes no slot-forming characters; any slot that forms from
  AUTHORED parts around an empty span is exactly today's authored-intent
  behavior (e.g. `$$${env:EMPTY}{header.h}` with an empty value keeps
  today's assembled authored slot — unchanged bytes, authored intent,
  declared).
- Interior backslashes stay as they are today (`probe_4c`: `C:\tmp`
  keeps working). There is NO adjacency or parity analysis: the rule
  reads only the value, which settles F1 (a value ending in `\` is a
  load error wherever it sits) and covers `probe_2` (values `\` and `$`)
  and `probe_4e` (value `{header.h}`).
- **Defaults are exempt:** a joined span whose value came from a
  selected `:-` default keeps today's bytes (authored text; rc-seeu7
  scope). `probe_3`/`probe_3b` stay byte-identical.

### Rule 3 — cap: today's bytes, today's guard

`check_source_len` runs on the same bytes it sees today: joined spans
keep today's assembled scalar; whole spans either bypass (at/under the
cap) or fall back to today's exact path (over cap). Plain values at
gated positions are Literals and never reach Simple's cap — exactly as
today (`probe_8b`). The load/fail boundary does not move — F2 (encoding
growth) cannot arise because nothing grows.

### Rule 4 — unchanged (byte-identical)

- Defaults that hold authored escapes (`probe_3`/`probe_3b`): exactly
  today (rc-seeu7).
- Authored escape products (`$${env:X}` / `$${arg:X}`, `probe_4a`): not
  data spans — the product still compiles as a `lang:` slot and fails at
  runtime, exactly as today. The lvb scenario "escaped env literal
  becomes a slot and fails at runtime" stays VERBATIM.
- Nested literal leaves: never gated, never touched.
- Unprotected positions (`to`/`from` URIs, route ids, selector fields,
  `throw.data`, endpoint and route-level `parameters` maps):
  byte-identical.
- Out-of-scope carriers (see Carrier scope): splice, job path, JSON
  successful loads, materialization: byte-identical.
- Canon `$$` behavior (`probe_1`/`probe_1b`): untouched.

## Implementation shape (camel-dsl)

- **State machine** inside `interpolate_value` (the YAML tree walk):
  Off | Protected(Gated) | ProtectedAlwaysSimple | Verb* over the 19
  owner structs — minus every encode/decode state of the parked design.
  At each protected gate leaf the walk records one classification:
  `WholeSpan(raw_value)` for lookup-resolved whole spans at/under the
  cap, `Other` otherwise — into an ordered list on the load context.
- **Rule 2** is raised in the walk at substitution time (the walk knows
  the match spans and the resolved value): a new `TreeInterpolateError`
  variant carrying the position description and each offending span
  name, surfaced as a clear `CamelError::RouteError`.
- **Rule 1 consumption**: the classification list rides the existing
  context threading (`ScriptLoadContext`-style, already a parameter of
  `route_dsl_to_declarative_route` and both gate call sites); the gate
  (`bare_string_value_source`) and the log-message lowering pop the next
  classification per visited gate leaf and lower `WholeSpan` to
  `Literal(raw_value)`.
- **Cap constant**: mirrored (comment-and-test pinned to Simple's
  `MAX_SOURCE_BYTES`), deciding bypass eligibility only; Simple's own
  guard is untouched.
- **JSON carrier**: untouched (splice-first; successful loads byte-
  identical).

## Spec disposition

- `specs/dsl/spec.md` — ADD requirement "Substituted whole-span values
  stay literal data" (whole-scalar literal incl. the bare-log deltas;
  joined-dirty load errors with redaction; joined-clean and
  empty-value byte-identity; interior backslash; cap boundary both
  directions; canon pins; unchanged rows; the declared compat break and
  migration note; default exemption).
- `specs/language-value-boundary/spec.md` — MODIFIED ×2:
  1. "Environment and job-argument substitutions are trusted" — only the
     scenario "env value equal to a slot becomes a slot" is superseded
     IN PLACE (header preserved, THEN updated, supersession note citing
     `probe_4f`); the escape-runtime-failure scenario stays VERBATIM
     (`probe_4a` unchanged); the other two scenarios verbatim.
  2. "Bare top-level string value sources interpolate consistently" —
     the SHALL sentence scoped to AUTHORED slots (a whole-scalar
     substituted value now reaches the wire as literal data per the new
     dsl requirement); all 8 scenario headers and THENs verbatim.
- **Compat note (rule 2):** joined inserted values containing `$`,
  `{`, `}`, or ending in `\` now fail the load where they previously
  produced today's (unsafe) bytes — including the `probe_9c`
  cap-boundary document, whose value ends in `\`. **Migration:** make
  the span the whole scalar. Recorded in the dsl delta.
- Every other lvb requirement is untouched.

## Docs disposition

- `docs/src/configuration/env-interpolation.md`: the route-value section
  and the "Literal `${...}` workaround" section state the landed rules
  (whole-scalar env values render literally at route value positions in
  YAML routes; joined values with `$`/`{`/`}`/trailing `\` fail with a
  migration note; JSON routes and the splice/job paths keep today's
  behavior).
- `docs/src/yaml-dsl/step-verbs/basic.md`: minimal update to the same
  effect. `docs/src/languages/simple.md` needs no change.

## Test design (tests committed BEFORE code; one test per rule; each names its probe)

New integration tests (`tests/literal_placeholder_preserve.rs`), joined
fixtures authored fresh where no probe covers the joined shape:

- `rule1_whole_scalar_stays_literal` — extends `probe_4f`.
- `rule1_bare_log_keeps_backslashes` — extends `probe_9` (declared
  delta), plus whitespace-preserved and empty-value-loads rows (declared
  deltas).
- `rule1_default_selected_keeps_today` — extends `probe_3`/`probe_3b`
  (default exemption, both classes).
- `rule1_cap_boundary_16384_whole_scalar_loads` — NEW (replaces the
  stale `probe_9c` target: a WHOLE-scalar 16384-byte value loads);
  `rule1_overcap_whole_span_today_path` — extends `probe_8` (plain
  over-cap value loads as Literal; `$`-bearing over-cap value fails at
  `check_source_len`).
- `rule2_joined_dollar_value_load_error`, `rule2_joined_open_brace_load_error`
  (extends `probe_4e`), `rule2_joined_trailing_backslash_load_error`
  (extends `probe_2`), `rule2_joined_close_brace_load_error` — NEW
  fixtures; each asserts the error names position + spans and contains
  no value text (redaction row).
- `rule2_joined_clean_value_byte_identical` and
  `rule1_joined_interior_backslash` — NEW embedded-form fixtures
  (extend `probe_4c`'s facts to the joined shape).
- `rule2_empty_value_authored_assembly_unchanged` — NEW
  (`$$${env:EMPTY}{header.h}` keeps today's bytes; the declared
  authored-intent row).
- `rule4_escape_product_runtime_failure_unchanged` — `probe_4a`.
- `rule4_nested_leaf_byte_identical` — `probe_5` nested rows.
- `rule4_unprotected_positions_byte_identical` — `probe_6`.
- `rule4_splice_job_json_carrier_byte_identical` — NEW.
- `position_table_19_structs_alignment` — whole-span literal at each of
  the 19 containers + alignment pin (REST/MCP order preserved).
- canon pins `probe_1`/`probe_1b` (four-dollar fixture spelled with four
  dollars).
- `cargo test -p camel-language-simple` stays green (no change there).

## Known limitations (documented, out of scope)

- Authored escape products keep today's runtime failure.
- Joined values with metacharacters fail the load (migration: make the
  span the whole scalar) — including documents that today render via
  data-built escapes (`probe_9c` class). rc-seeu7 may render them later.
- Defaults keep every today-quirk (rc-seeu7).
- JSON successful loads and the splice/job paths keep today's behavior
  (rc-xn23m).
- Route-template materialization never runs env interpolation.
