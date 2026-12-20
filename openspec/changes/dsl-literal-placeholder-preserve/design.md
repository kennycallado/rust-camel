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
`.bless.json` was reset — no prior verdicts or caps are carried; this is
a fresh gate with a new 3-round budget.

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
  (`\`, `$`, `{header.h}`) assemble data-built escapes/slots today —
  rule 2 turns both into load errors.
- `probe_4c_windows_path_undoubled` / `probe_4d_default_trailing_backslash_resolves`:
  `C:\tmp` and `C:\` reach the wire correctly today — rule 2's
  interior-backslash pass and rule 1's whole-span literal keep them.
- `probe_8_over_length_slot_bearing_scalar_fails_today` /
  `probe_8b_over_length_plain_literal_loads_today` /
  `probe_9c_bare_log_cap_boundary_with_backslash_loads_today`: the 16 KiB
  cap sees today's bytes — rule 3 keeps the load/fail boundary
  byte-identical.
- `probe_9_bare_log_double_backslash_today` /
  `probe_9b_log_message_value_double_backslash_today`: the bare log
  (always Simple) collapses a substituted double backslash today; the
  gated `log.message` value mapping keeps it verbatim — rule 1's bare-log
  delta declares the change.
- `probe_4a_dollar_dollar_env_token`: the `$${env:X}` escape product
  still compiles and fails at runtime today — **unchanged in v1-c** (not
  a data span; see rule 4).
- `probe_5_gate_caller_inventory`: two `bare_string_value_source` call
  sites serve the six gate positions; bare sequences under `set_body`
  die in `SetBodyConfig` validation (no literal-array branch exists).

## The rule set (complete for v1)

### Rule 1 — whole-scalar span: pure data, bypasses Simple

At a protected position (the six gate positions — bare
`set_body`/`transform` string, `value:` wrapper form of
`set_body`/`transform`/`set_header`/`set_property`/
`set_header_if_absent`/`log.message`, plus the always-Simple bare `log:`
string and string-form `log.message`) where the authored scalar is
EXACTLY one `${env:…}` / `${arg:…}` token after canon `$$` reduction,
the lowered value source SHALL be `Literal` carrying the raw resolved
value. Nothing is escaped, nothing is decoded, and the text is never
compiled with Simple. This fixes `probe_4f`: an env value of
`${header.h}` renders as the literal text `${header.h}`.

- **Bare log delta:** for the always-Simple log forms, the literal
  message text keeps the value's backslashes. Today the always-Simple
  lowering collapses a substituted `\\` to one `\` on the wire
  (`probe_9`); under rule 1 the wire keeps `\\`. This is an intended,
  declared fidelity change (strictly more preserving; never a slot),
  pinned by a delta scenario.
- **Cap boundary (rule 3 interaction):** the bypass applies while the
  raw value is at or under the 16 KiB Simple source cap; an over-cap
  whole-scalar value keeps TODAY's path (gate → Simple →
  `check_source_len` failure), so the load/fail boundary stays
  byte-identical to today. A whole-scalar value of exactly 16384 bytes
  loads, exactly as today.
- **`${arg:…}` whole spans** follow the same rule on the job path's
  argument lookup; on the route path `${arg:…}` still fails closed as
  today (no substitution happens, so there is no span to classify).

### Rule 2 — joined span: value check, never adjacency analysis

At a protected position, an inserted span that sits next to authored
text or next to another span (i.e. it is not the whole scalar) follows
ONE rule on the resolved value itself:

- **Load error** if the value contains `$`, `{` or `}`, or ends in `\`.
  The error names the position and the span (verb and token name) and
  NEVER the value (redaction).
- **Otherwise today's bytes stay exactly.** A value with none of these
  characters cannot open, close, or escape a slot, so the raw insertion
  is as safe as today's — because it IS today's bytes.

Interior backslashes stay as they are today (`probe_4c`: `C:\tmp` keeps
working; `probe_4d`: `C:\` resolves). There is NO adjacency or parity
analysis: the rule reads only the value, which settles F1 (the
backslash-run boundary case cannot arise — a value ending in `\` is a
load error wherever it sits) and covers `probe_2` (values `\` and `$`)
and `probe_4e` (value `{header.h}`).

### Rule 3 — cap: today's bytes, today's guard

`check_source_len` runs on the same bytes it sees today: for a joined
span the assembled scalar is today's text; for a whole-scalar span the
raw value length decides (rule 1's cap boundary). The load/fail boundary
does not move — F2 (encoding growth flipping cap-boundary documents)
cannot arise because nothing grows.

### Rule 4 — unchanged (byte-identical)

- Defaults that hold authored escapes (`probe_3`/`probe_3b`): split-token
  selection and rejoined renders stay exactly as today (rc-seeu7 owns
  the token-aware default mask).
- Authored escape products (`$${env:X}` / `$${arg:X}`, `probe_4a`): not
  data spans — the product still compiles as a `lang:` slot and fails at
  runtime, exactly as today. The lvb scenario "escaped env literal
  becomes a slot and fails at runtime" stays VERBATIM.
- Nested literal leaves: never gated, never touched — a substituted
  value inside a nested object/array leaf keeps today's bytes
  (today it is already literal raw text).
- Unprotected positions (`to`/`from` URIs, route ids, selector fields,
  `throw.data`, endpoint and route-level `parameters` maps), the legacy
  whole-text splice, the `camel-cli` job path, and route-template
  materialization: byte-identical (rc-xn23m owns the first two paths'
  future protection).
- Canon `$$` behavior (`probe_1`/`probe_1b`): untouched.

## Implementation shape (camel-dsl)

- **Position classification** — the same state machine as the parked
  design, minus every decode/encode state: Off | Protected(Gated) |
  ProtectedAlwaysSimple | Verb* over the 19 step-container owner structs
  (the table is unchanged and carries over). It runs inside the
  interpolation tree walk (`interpolate_value` /
  `interpolate_json_value`), which already knows each scalar's position
  class, whether the authored scalar is exactly one token
  (`is_whole_scalar_env_token`), and the resolved value.
- **Rule 2 (joined, dirty value)** — raised in the walk: a new
  `TreeInterpolateError` variant carrying the position description and
  the span name (never the value), surfaced as a clear
  `CamelError::RouteError` at load. Values with no metacharacters pass
  through with today's bytes.
- **Rule 1 (whole span)** — the walk records the resolved values of
  protected whole-scalar spans (document order) in the load context it
  already feeds the parser (the `ScriptLoadContext`-style threading the
  verb lowerings already use for script files). The value-source gate
  (`bare_string_value_source`, both call sites) and the log-message
  lowering consult that list: a candidate value consumed there lowers to
  `Literal(value)` instead of the Simple branch. Whole-span values over
  the cap are NOT recorded (no bypass — today's path). Match is by
  value with consumption; the declared residual case — an AUTHORED slot
  source exactly equal to a pending whole-span value, traversed before
  it — classifies the authored slot as Literal (a fidelity quirk: the
  text renders literally; no slot is ever created from data). This is
  stated in the delta as a limitation.
- **Rule 3** — the cap constant is mirrored (comment-and-test pinned to
  Simple's `MAX_SOURCE_BYTES`) and only decides bypass eligibility;
  Simple's own guard is untouched.
- **Carriers** — the YAML and JSON tree walks share one implementation;
  the splice and job path never see the state machine (unchanged).

## Spec disposition

- `specs/dsl/spec.md` — ADD requirement "Substituted whole-span values
  stay literal data" (whole-scalar literal incl. the bare-log backslash
  delta; joined-dirty load errors; joined-clean byte-identity; interior
  backslash; cap boundary; canon pins; unchanged rows; the declared
  compat break and migration note).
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
  produced today's (unsafe) bytes. Migration: make the span the whole
  scalar. Recorded in the dsl delta.
- Every other lvb requirement is untouched.

## Docs disposition

- `docs/src/configuration/env-interpolation.md`: the route-value section
  and the "Literal `${...}` workaround" section state the landed rules
  (whole-scalar env/arg values render literally; joined values with
  `$`/`{`/`}`/trailing `\` fail with a migration note; `$${env:X}` keeps
  today's behavior; splice/job paths unchanged).
- `docs/src/yaml-dsl/step-verbs/basic.md`: minimal update to the same
  effect. `docs/src/languages/simple.md` needs no change.

## Test design (tests committed BEFORE code; one test per rule, each naming its probe)

- Rule 1: whole-scalar literal (`probe_4f`), bare-log backslash delta
  (`probe_9`), `${arg:…}` route-path fail-closed unchanged, cap boundary
  16384-byte whole-scalar value loads / over-cap fails as today
  (`probe_8`/`probe_8b`/`probe_9c`), `C:\` default resolves (`probe_4d`).
- Rule 2: joined `$` value, `{` value, `}` value, trailing-`\` value →
  four load errors naming position+span (`probe_2`, `probe_4e`); joined
  clean value byte-identical; interior backslash loads (`probe_4c`).
- Rule 3: cap boundary rows above.
- Rule 4: `probe_4a` unchanged (escape product runtime failure),
  `probe_3`/`probe_3b` unchanged, nested leaf byte-identical, splice/job
  byte-identical, URI/id/selector byte-identical (`probe_6`).
- Position table test over the 19 owner structs (whole-span literal at
  each gate position; unprotected rows unchanged).
- `cargo test -p camel-language-simple` stays green (no change there).

## Known limitations (documented, out of scope)

- Authored escape products keep today's runtime failure (rc-xn23m owns
  the job path and splice; a future change may revisit the escape
  product).
- Joined values with metacharacters fail the load (migration: make the
  span the whole scalar) — rc-seeu7 may render them later.
- The whole-span match-by-value consumption has the declared
  authored-equality residual case (fidelity quirk, never a data slot).
- Route-template materialization never runs env interpolation.
