## ADDED Requirements

### Requirement: Route-value positions preserve substituted literal `${...}`

At protected route-value positions (the bare `set_body`/`transform` string,
the `value:` wrapper form of `set_body`/`transform`/`set_header`/
`set_property`/`set_header_if_absent`/`log.message`, and the bare `log:`
string — the positions the `${}` value-source gate lowers), the env/arg
interpolation walk SHALL escape every inserted span on its own (each `\`
doubled, each `${` turned into `\${`; the `$${env:X}`/`$${arg:X}` escape
product likewise escaped) so that a substituted `${...}` token and the
escape product reach the Exchange as literal text — never a live template
slot. The Simple-branch decode SHALL be performed by the landed
`camel-language-simple` template decoder; the literal branch and nested
literal leaves SHALL be decoded by the interpolation walk itself, exactly
reversing its own insertions. Authored text SHALL NOT be decoded or
rewritten at any position. The join rule SHALL fail the load with a clear
error when a data span starts with `{` or `$`, when an authored `\` or `$`
run (including a `$$` escape product) immediately precedes any inserted
span, when a data span ends with `\` and the next emitted character is `{`
or `$`, or when a data span ends with `$` and the next emitted character
is `{`. A protected scalar whose escaped form exceeds the 16 KiB Simple
source cap SHALL fail to load at Simple's unchanged `check_source_len`
(no raw-substitution fallback: a raw re-run would compile a data slot).
At GATED positions the only newly-rejected class is documents that today
load ONLY by compiling a data slot. The always-Simple log positions (the
bare `log:` string and string-form `log.message`) SHALL keep the encoded
assembled text as the final Simple source under a three-tier cap rule:
the full encoding when it fits the 16 KiB cap (substituted `\\` renders
verbatim — a declared fidelity change over today's collapse, pinned by
scenario); else MINIMAL ODD-RUN-AWARE `${` ESCAPING when the result fits
(a data `${` is escaped only when the output before it ends with an even
number of `\`; substituted backslashes keep today's exact rendering, a
data `\${` is never double-escaped, and no slot-free today-loading
document is rejected); else a load error (today that document could only
have loaded by compiling a data slot). The walk SHALL NOT decode its
insertions at always-Simple positions, and a substituted `${...}` SHALL
still render literal there. Route-file `$${header.h}` SHALL keep
evaluating the whole
`${header.h}` slot (canon), and `$$$${header.h}` SHALL keep rendering `$`
plus the live slot. Protected positions SHALL match the value-source gate
field for field across all 19 step-container owner structs; every
unprotected position (destination URIs, route ids, selector fields,
`throw.data`, endpoint and route-level `parameters` maps), the legacy
whole-text splice, the `camel-cli` job path, and route-template
materialization SHALL stay byte-identical. A bare sequence under
`set_body`/`transform` SHALL keep failing `SetBodyConfig` validation
(today's load error; no literal-array branch exists to protect).

#### Scenario: proof 1 — the dollar-dollar env escape stays literal on the wire

- **GIVEN** an environment variable `NAME` (any value) and a step
  `set_body: '$${env:NAME}'`
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be the literal text `${env:NAME}`; no slot is
  compiled and no `Language 'env'` failure occurs (supersedes the lvb
  scenario "escaped env literal becomes a slot and fails at runtime";
  pre-change evidence: `probe_4a_dollar_dollar_env_token`)

#### Scenario: proof 2 — an env value containing `${x}` stays literal

- **GIVEN** an environment variable `NAME` whose value is `x${foo}y`, and
  a step `set_body: '${env:NAME}'`
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be the literal text `x${foo}y` (pre-change
  evidence: `probe_4b_env_value_with_slot` failed at compile)

#### Scenario: proof 3 — a Windows path reaches the wire undoubled

- **GIVEN** an environment variable `NAME` whose value is `C:\tmp`, and a
  step `set_body: '${env:NAME}'`
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be `C:\tmp` with a single backslash (pre-change
  evidence: `probe_4c_windows_path_undoubled`; behavior unchanged)

#### Scenario: proof 4 — a default ending in a single backslash resolves

- **GIVEN** a step `set_body: '${env:NAME:-C:\}'` with `NAME` unset
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be `C:\` (pre-change evidence:
  `probe_4d_default_trailing_backslash_resolves`; the trailing run at
  true end-of-scalar is provably inert and passes the join rule)

#### Scenario: proof 5 — the prefix-join attack cannot build a live slot

- **GIVEN** an environment variable `NAME` whose value is `{header.h}`,
  header `h` equal to `B`, and a step `set_body: '$$${env:NAME}'`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with the join-rule error (the data span
  starts with `{` and follows a `$$` escape product); the header SHALL NOT
  be read (pre-change evidence: `probe_4e_prefix_join_attack` assembled a
  live slot, wire `B`)

#### Scenario: proof 6 — unprotected positions stay byte-identical

- **GIVEN** env-substituted values at a `to:` URI, a route `id`, a
  `simple:` selector, `throw.data`, an endpoint `parameters` map, and the
  route-level `parameters` map
- **WHEN** the routes are loaded
- **THEN** every substituted value SHALL appear verbatim in the lowered
  artifact, byte-identical to the pre-change build (pre-change evidence:
  `probe_6_unprotected_positions_verbatim`)

#### Scenario: proof 7 — YAML fixtures are single-quoted and parse

- **GIVEN** every YAML fixture in the change's test corpus
- **WHEN** the fixtures are parsed
- **THEN** each scalar carrying `${` or `\` SHALL be single-quoted and the
  document SHALL parse

#### Scenario: whole-scalar slot value is superseded

- **GIVEN** an environment variable `NAME` whose value is `${header.h}`,
  header `h` equal to `B`, and a step `set_body: ${env:NAME}` (whole
  scalar)
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be the literal text `${header.h}` (supersedes
  the lvb scenario "env value equal to a slot becomes a slot"; pre-change
  evidence: `probe_4f_whole_scalar_slot_value`, wire `B`)

#### Scenario: split opener is a load error

- **GIVEN** environment variables `S` = `\` and `D` = `$`, and a step
  `set_body: '${env:S}${env:D}{unknown}'`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with the join-rule error (the `S` span ends
  with `\` directly before the `D` span's `$`); no route compiles
  (pre-change evidence: `probe_2_split_opener_inserted_slash_and_dollar`
  assembled a data-built escape, wire literal `${unknown}`)

#### Scenario: data span starting with `$` is a load error

- **GIVEN** an environment variable `NAME` whose value is `${env:X}`, and
  a step `set_body: 'p${env:NAME}'`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with the join-rule error (the data span
  starts with `$` against authored `p`)

#### Scenario: data span ending with `$` before `{` is a load error

- **GIVEN** an environment variable `NAME` whose value is `5$`, and a step
  `set_body: '${env:NAME}{x}'`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with the join-rule error; the slot `{x}`
  SHALL NOT be assembled from data

#### Scenario: data span ending with `$` before ordinary text passes

- **GIVEN** an environment variable `NAME` whose value is `5$`, and a step
  `set_body: '${env:NAME} off'`
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be the literal text `5$ off`

#### Scenario: authored backslash run before a span is a load error

- **GIVEN** a step `set_body: '\$$${env:NAME}'` (authored lone backslash
  before a `$$` escape product and a token)
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with the join-rule error (authored `\`
  immediately preceding an inserted span)

#### Scenario: canon dollar-dollar header behavior is preserved

- **GIVEN** a step `set_body: '$${header.h}'` with header `h` equal to
  `B`, and a step `set_body: '$$${header.h}'` (four authored dollars)
- **WHEN** both routes are loaded and run
- **THEN** the first body SHALL be `B` (whole slot; pre-change evidence:
  `probe_1_route_file_dollar_dollar_header`) and the second body SHALL be
  `$B` (`$` plus the live slot; pre-change evidence:
  `probe_1b_route_file_quadruple_dollar_is_dollar_plus_slot`)

#### Scenario: nested literal leaves decode inserted spans

- **GIVEN** an environment variable `NAME` whose value is `${header.h}`,
  and a step `set_body: {value: {msg: '${env:NAME}'}}`
- **WHEN** the route is loaded and the step runs
- **THEN** the nested literal leaf SHALL be the literal string
  `${header.h}` (never gated, decoded by the walk; pre-change evidence:
  `probe_5_gate_caller_inventory`, nested rows)

#### Scenario: position table matches the gate over all 19 step containers

- **GIVEN** a document carrying a `set_body` with a substituted token
  under each of the 19 step-container owner structs (route, on_exception,
  circuit_breaker fallback, loop, when/otherwise, do_try, catch, finally,
  split, multicast, transacted, idempotent_consumer, cache on_miss,
  throttle, load_balance, REST operation, MCP tool, MCP resource,
  predicate block)
- **WHEN** the position table test runs
- **THEN** every container's substituted token SHALL be protected
  (literal on the wire), matching the value-source gate field for field

#### Scenario: JSON twin parity

- **GIVEN** the same protected route authored once in YAML and once in
  JSON with a substituted token in `set_body`
- **WHEN** both are loaded
- **THEN** both SHALL render the literal text on the wire (one state
  machine serves both carriers)

#### Scenario: over-length protected scalar fails at the unchanged Simple cap

- **GIVEN** an environment variable whose value makes a protected scalar's
  escaped form exceed the 16 KiB Simple source cap while containing a
  `${...}` token
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with the over-length error from Simple's
  unchanged `check_source_len` (pre-change evidence:
  `probe_8_over_length_slot_bearing_scalar_fails_today` — the same guard
  already rejects over-length slot-bearing scalars today); there is NO
  raw-substitution fallback, because a raw re-run would compile a data
  slot (`probe_4f`'s mechanism; spec-bless r1 finding)

#### Scenario: plain literals keep loading at both position classes

- **GIVEN** a protected scalar past 16 KiB whose substituted value
  contains no `${`, authored at (a) a gated Literal position (`set_body`)
  and (b) an always-Simple position (bare `log:`) whose raw form sits at
  the cap with an interior backslash (pinned by
  `probe_8b_over_length_plain_literal_loads_today` and
  `probe_9c_bare_log_cap_boundary_with_backslash_loads_today`)
- **WHEN** the routes are loaded
- **THEN** (a) SHALL load as a Literal with the walk-decoded value, no cap
  involved; (b) SHALL still load under tier 2 with the substituted
  backslashes rendering exactly as today; no slot-free today-loading
  scalar SHALL be newly rejected at either class

#### Scenario: legacy splice and job path stay byte-identical

- **GIVEN** the same documents routed through the legacy whole-text splice
  (`interpolate_env_with`) and the `camel-cli` job path
  (`interpolate_with_args`)
- **WHEN** those paths run
- **THEN** their products SHALL be byte-identical to the pre-change build
  (protection reaches them via rc-xn23m, not this change)

#### Scenario: bare sequence under set_body keeps failing validation

- **GIVEN** a step `set_body:` followed by a YAML block sequence
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with the `SetBodyConfig` language/source
  validation error, exactly as today (pre-change evidence:
  `probe_5_gate_caller_inventory`)

#### Scenario: always-Simple log positions keep the encoded form as final source

- **GIVEN** an environment variable `NAME` whose value is `a\\b` (two
  consecutive backslashes, no `${`), a step `log: '${env:NAME}'`, and a
  step `log: {message: {value: '${env:NAME}'}}`
- **WHEN** both routes are loaded and run
- **THEN** the bare log string SHALL render `a\\b` verbatim (two
  backslashes — declared fidelity change; today the always-Simple
  lowering collapses it to `a\b`, pinned by
  `probe_9_bare_log_double_backslash_today`), while the
  `log.message` VALUE mapping SHALL keep the literal `a\\b` byte-identical
  to today (pinned by `probe_9b_log_message_value_double_backslash_today`);
  no log form may compile a data slot

#### Scenario: always-Simple cap boundary keeps loading with today's rendering

- **GIVEN** a bare log whose raw substituted form is exactly 16384 bytes,
  carries an interior backslash, and contains no `${` (pinned by
  `probe_9c_bare_log_cap_boundary_with_backslash_loads_today`)
- **WHEN** the route is loaded and run under v1
- **THEN** the route SHALL still load (tier 2: the `${`-escape-only
  encoding fits the cap), the substituted `${...}` protection SHALL
  hold, and the substituted backslashes SHALL render exactly as they do
  today; no slot-free today-loading document SHALL be newly rejected at
  an always-Simple position

#### Scenario: route-template materialization keeps today's semantics

- **GIVEN** a route template whose materialized body carries a
  substituted-looking token
- **WHEN** the template is materialized
- **THEN** the behavior SHALL be byte-identical to the pre-change build
  (materialization never runs env interpolation)
