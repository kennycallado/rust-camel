## ADDED Requirements

### Requirement: Substituted whole-span values stay literal data

At a protected position (the bare `set_body`/`transform` string, the
`value:` wrapper form of `set_body`/`transform`/`set_header`/
`set_property`/`set_header_if_absent`/`log.message`, the bare `log:`
string, and string-form `log.message`), when the authored scalar is
exactly one `${env:…}` / `${arg:…}` token after canon `$$` reduction, the
lowered value source SHALL be a `Literal` carrying the raw resolved
value: the text SHALL NOT be compiled with Simple, and nothing SHALL be
escaped or decoded. A whole-scalar value at or under the 16 KiB Simple
source cap SHALL load as this literal; an over-cap whole-scalar value
SHALL keep today's path (gate → Simple → `check_source_len` failure), so
the load/fail boundary stays byte-identical to today. For the
always-Simple log forms, the literal message text SHALL keep the value's
backslashes verbatim (a declared fidelity change: today the always-Simple
lowering collapses a substituted double backslash to one). At a protected
position, an inserted span next to authored text or next to another span
SHALL fail the load when its resolved value contains `$`, `{` or `}` or
ends in `\`; the error SHALL name the position and the span and SHALL
NEVER name the value. A joined span whose value contains none of these
characters SHALL keep today's bytes exactly, interior backslashes
included. Authored `$${env:X}` / `$${arg:X}` escape products, defaults
that hold authored escapes, nested literal leaves, unprotected positions,
the legacy whole-text splice, the `camel-cli` job path, and
route-template materialization SHALL stay byte-identical to today.

**COMPATIBILITY BREAK (declared):** joined inserted values containing
`$`, `{`, `}`, or ending in `\` now fail the load where they previously
produced today's (unsafe) bytes. **Migration:** make the span the whole
scalar (author the token alone in the value position).

#### Scenario: proof 1 — a whole-scalar slot-shaped value stays literal data

- **GIVEN** an environment variable `NAME` whose value is `${header.h}`,
  header `h` equal to `B`, and a step `set_body: ${env:NAME}` (whole
  scalar)
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be the literal text `${header.h}` — the value
  bypasses Simple and no slot is compiled (supersedes the lvb scenario
  "env value equal to a slot becomes a slot"; pre-change evidence:
  `probe_4f_whole_scalar_slot_value`, wire `B`)

#### Scenario: proof 2 — an embedded slot-shaped value is a load error

- **GIVEN** an environment variable `NAME` whose value is `x${foo}y`, and
  a step `set_body: 'p${env:NAME}q'`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with an error naming the position and the
  span (the value contains `$`); the value text SHALL NOT appear in the
  error (pre-change evidence: `probe_4b_env_value_with_slot` failed at
  compile with the value visible in the parse error)

#### Scenario: proof 3 — the split opener is a load error

- **GIVEN** environment variables `S` = `\` and `D` = `$`, and a step
  `set_body: '${env:S}${env:D}{unknown}'`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with an error naming the position and the
  spans (both values are dirty: one ends in `\`, one contains `$`); no
  route compiles (pre-change evidence:
  `probe_2_split_opener_inserted_slash_and_dollar` assembled a data-built
  escape)

#### Scenario: proof 4 — the prefix join is a load error

- **GIVEN** an environment variable `NAME` whose value is `{header.h}`,
  header `h` equal to `B`, and a step `set_body: '$$${env:NAME}'`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with an error naming the position and the
  span (the value contains `{`); the header SHALL NOT be read
  (pre-change evidence: `probe_4e_prefix_join_attack` assembled a live
  slot, wire `B`)

#### Scenario: proof 5 — a joined clean value with an interior backslash keeps today's bytes

- **GIVEN** an environment variable `NAME` whose value is `C:\tmp`, and a
  step `set_body: 'p${env:NAME}q'`
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be `pC:\tmpq` with a single backslash —
  today's bytes (pre-change evidence:
  `probe_4c_windows_path_undoubled`; whole-scalar form pinned by the
  same probe)

#### Scenario: proof 6 — a whole-scalar default ending in one backslash resolves

- **GIVEN** a step `set_body: '${env:NAME:-C:\}'` with `NAME` unset
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be `C:\` (whole-scalar literal; pre-change
  evidence: `probe_4d_default_trailing_backslash_resolves`)

#### Scenario: proof 7 — the cap boundary does not move for whole-scalar values

- **GIVEN** a whole-scalar env value of exactly 16384 bytes, and the same
  route with a 16385-byte value
- **WHEN** both routes are loaded
- **THEN** the 16384-byte route SHALL load as a literal and the
  16385-byte route SHALL fail exactly as a >16 KiB slot-bearing scalar
  fails today (pre-change evidence:
  `probe_8_over_length_slot_bearing_scalar_fails_today`,
  `probe_8b_over_length_plain_literal_loads_today`,
  `probe_9c_bare_log_cap_boundary_with_backslash_loads_today`)

#### Scenario: the bare-log whole-scalar keeps backslashes (declared fidelity change)

- **GIVEN** an environment variable `NAME` whose value is `a\\b` (two
  consecutive backslashes), and a step `log: ${env:NAME}` (whole scalar)
- **WHEN** the route is loaded and the step runs
- **THEN** the message SHALL be `a\\b` with BOTH backslashes — today the
  always-Simple lowering collapses it to `a\b` (pre-change evidence:
  `probe_9_bare_log_double_backslash_today`); the gated `log.message`
  VALUE mapping keeps its verbatim behavior unchanged (pre-change
  evidence: `probe_9b_log_message_value_double_backslash_today`)

#### Scenario: canon dollar-dollar behavior is preserved

- **GIVEN** a step `set_body: '$${header.h}'` with header `h` equal to
  `B`, and a step `set_body: '$$${header.h}'` (exactly four authored
  dollars)
- **WHEN** both routes are loaded and run
- **THEN** the first body SHALL be `B` (whole slot; pre-change evidence:
  `probe_1_route_file_dollar_dollar_header`) and the second body SHALL be
  `$B` (`$` plus the live slot; pre-change evidence:
  `probe_1b_route_file_quadruple_dollar_is_dollar_plus_slot`)

#### Scenario: the authored escape product keeps today's runtime failure

- **GIVEN** a route source containing `set_body: "$${env:NAME}"` with
  `NAME` set
- **WHEN** the route is compiled and the step runs
- **THEN** the behavior SHALL be byte-identical to today: the escape
  product compiles as a `lang:` slot and fails at runtime (pre-change
  evidence: `probe_4a_dollar_dollar_env_token`; the lvb scenario "escaped
  env literal becomes a slot and fails at runtime" stays verbatim)

#### Scenario: joined clean values stay byte-identical

- **GIVEN** joined inserted values containing none of `$`, `{`, `}`, and
  not ending in `\` (plain words, paths with interior backslashes,
  numbers-in-text)
- **WHEN** the routes are loaded
- **THEN** the lowered artifacts SHALL be byte-identical to today
  (pre-change evidence: `probe_6_unprotected_positions_verbatim` for the
  unprotected rows)

#### Scenario: unprotected positions stay byte-identical

- **GIVEN** env-substituted values at a `to:` URI, a route `id`, a
  `simple:` selector, `throw.data`, an endpoint `parameters` map, and the
  route-level `parameters` map
- **WHEN** the routes are loaded
- **THEN** every substituted value SHALL appear verbatim, byte-identical
  to the pre-change build (pre-change evidence:
  `probe_6_unprotected_positions_verbatim`)

#### Scenario: nested literal leaves stay byte-identical

- **GIVEN** an environment variable `NAME` whose value contains `${`, and
  a step `set_body: {value: {msg: '${env:NAME}'}}`
- **WHEN** the route is loaded
- **THEN** the nested leaf SHALL keep today's bytes exactly (never gated,
  never bypassed; pre-change evidence:
  `probe_5_gate_caller_inventory`, nested rows)

#### Scenario: defaults with authored escapes keep today's behavior

- **GIVEN** the `probe_3` and `probe_3b` documents
  (`${env:N:-\${header.h}}` with `N` unset and with `N` set)
- **WHEN** the routes are loaded and run
- **THEN** the outcomes SHALL be byte-identical to today (pre-change
  evidence: `probe_3_default_with_authored_escape_unset_selects_split_token`,
  `probe_3b_default_with_authored_escape_lookup_selected`; rc-seeu7 owns
  the token-aware default mask)

#### Scenario: legacy splice and job path stay byte-identical

- **GIVEN** the same documents routed through the legacy whole-text splice
  (`interpolate_env_with`) and the `camel-cli` job path
  (`interpolate_with_args`)
- **WHEN** those paths run
- **THEN** their products SHALL be byte-identical to the pre-change build
  (protection reaches them via rc-xn23m, not this change)

#### Scenario: position table over all 19 step containers

- **GIVEN** a document carrying a whole-scalar env token under each of
  the 19 step-container owner structs (route, on_exception,
  circuit_breaker fallback, loop, when/otherwise, do_try, catch, finally,
  split, multicast, transacted, idempotent_consumer, cache on_miss,
  throttle, load_balance, REST operation, MCP tool, MCP resource,
  predicate block)
- **WHEN** the position table test runs
- **THEN** every container's whole-scalar value SHALL lower to a literal
  carrying the raw value, and the unprotected rows SHALL stay
  byte-identical

#### Scenario: the error never names the value

- **GIVEN** any rule-2 load failure (joined value containing `$`, `{`,
  `}`, or ending in `\`)
- **WHEN** the error is rendered
- **THEN** the message SHALL name the position and the span (verb and
  token) and SHALL NOT contain the resolved value text

#### Scenario: bare sequence under set_body keeps failing validation

- **GIVEN** a step `set_body:` followed by a YAML block sequence
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with the `SetBodyConfig` language/source
  validation error, exactly as today (pre-change evidence:
  `probe_5_gate_caller_inventory`)
