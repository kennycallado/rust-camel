## ADDED Requirements

### Requirement: Substituted whole-span values stay literal data

In YAML routes, at a protected position (the bare `set_body`/`transform`
string, the `value:` wrapper form of `set_body`/`transform`/
`set_header`/`set_property`/`log.message`, the bare `log:` string, and
string-form `log.message`), when the authored scalar is exactly one
lookup-resolved `${env:…}` substitution match, the lowered value source
SHALL be a `Literal` carrying the raw value (the sanitized substitution
output): the text SHALL NOT be compiled with Simple, and nothing SHALL
be escaped or decoded. Binding SHALL be by scalar occurrence — the walk
classifies every protected gate leaf in document order and the lowering
consumes the classifications in the same order — never by value.
A whole-scalar value at or under the 16 KiB Simple source cap SHALL load
as this literal; an over-cap whole-scalar value SHALL keep today's exact
path (a plain value lowers to Literal and loads; a `${`-bearing value
fails at Simple's unchanged `check_source_len`), so the load/fail
boundary stays byte-identical to today. A whole span whose value came
from a selected `:-` default SHALL keep today's path (defaults are
authored text). For the always-Simple log forms, the literal message
text SHALL keep the value's backslashes verbatim and its leading and
trailing whitespace, and an empty or whitespace-only value SHALL load as
an empty or whitespace-only literal (declared fidelity deltas over
today's always-Simple lowering, which collapses doubled backslashes,
outer-trims, and errors on empty sources). At a protected position, a
joined lookup-resolved span (authored text or another match beside it)
SHALL fail the load when its raw value contains `$`, `{` or `}` or ends
in `\`; the error SHALL name the position and every offending span and
SHALL NOT name any value. A joined span whose value contains none of
these characters — including an empty value — SHALL keep today's bytes
exactly, interior backslashes included: data contributes no slot-forming
characters, and any slot assembled from authored parts around such a
span is exactly today's authored-intent behavior. Authored
`$${env:X}` / `$${arg:X}` escape products, defaults that hold authored
escapes, nested literal leaves, unprotected positions, the legacy
whole-text splice, the JSON route carrier's splice-first successful
loads, the `camel-cli` job path, and route-template materialization
SHALL stay byte-identical to today.

**COMPATIBILITY BREAK (declared):** joined inserted values containing
`$`, `{`, `}`, or ending in `\` now fail the load where they previously
produced today's (unsafe) bytes — including documents that today render
via a data-built escape. **Migration:** make the span the whole scalar
(author the token alone in the value position).

#### Scenario: proof 1 — a whole-scalar slot-shaped value stays literal data

- **GIVEN** an environment variable `NAME` whose value is `${header.h}`,
  header `h` equal to `B`, and a step `set_body: ${env:NAME}` (whole
  scalar)
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be the literal text `${header.h}` — the value
  bypasses Simple and no slot is compiled (supersedes the lvb scenario
  "env value equal to a slot becomes a slot"; pre-change evidence:
  `probe_4f_whole_scalar_slot_value`, wire `B`)
- **TEST** `rule1_whole_scalar_stays_literal`

#### Scenario: occurrence binding is exact

- **GIVEN** a document where an AUTHORED slot `set_body: 'Got
  ${header.h}'` precedes a whole-scalar `set_body: ${env:NAME}` whose
  value equals the text of that authored source
- **WHEN** the route is loaded and both steps run with header `h` = `B`
- **THEN** the authored step SHALL stay a Simple slot (body `Got B`) and
  the substituted step SHALL be the literal raw value — the
  classification binds to each scalar occurrence, never to a value
- **TEST** `rule1_occurrence_binding_authored_slot_untouched`

#### Scenario: proof 2 — a joined slot-shaped value is a load error

- **GIVEN** an environment variable `NAME` whose value is `x${foo}y`, and
  a step `set_body: 'p${env:NAME}q'`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with an error naming the position and the
  span (the value contains `$`); the value text SHALL NOT appear in the
  error (pre-change evidence: `probe_4b_env_value_with_slot` pins the
  whole-scalar form compiling a slot from the substituted text)
- **TEST** `rule2_joined_dollar_value_load_error`

#### Scenario: proof 3 — the split opener is a load error naming both spans

- **GIVEN** environment variables `S` = `\` and `D` = `$`, and a step
  `set_body: '${env:S}${env:D}{unknown}'`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with an error naming the position and BOTH
  offending spans (one value ends in `\`, one contains `$`); no route
  compiles (pre-change evidence:
  `probe_2_split_opener_inserted_slash_and_dollar` assembled a
  data-built escape)
- **TEST** `rule2_joined_trailing_backslash_load_error`

#### Scenario: proof 4 — the prefix join is a load error

- **GIVEN** an environment variable `NAME` whose value is `{header.h}`,
  header `h` equal to `B`, and a step `set_body: '$$${env:NAME}'`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with an error naming the position and the
  span (the value contains `{`); the header SHALL NOT be read
  (pre-change evidence: `probe_4e_prefix_join_attack` assembled a live
  slot, wire `B`)
- **TEST** `rule2_joined_open_brace_load_error`

#### Scenario: proof 5 — a joined clean value with an interior backslash keeps today's bytes

- **GIVEN** an environment variable `NAME` whose value is `C:\tmp`, and a
  step `set_body: 'p${env:NAME}q'`
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be `pC:\tmpq` with a single backslash —
  today's bytes (extends `probe_4c_windows_path_undoubled`, which pins
  the whole-scalar form, to the joined shape)
- **TEST** `rule1_joined_interior_backslash_byte_identical`

#### Scenario: proof 6 — a whole-scalar default ending in one backslash resolves

- **GIVEN** a step `set_body: '${env:NAME:-C:\}'` with `NAME` unset
- **WHEN** the route is loaded and the step runs
- **THEN** the body SHALL be `C:\` — a default-selected whole span keeps
  today's path (defaults are authored text) (pre-change evidence:
  `probe_4d_default_trailing_backslash_resolves`)
- **TEST** `rule1_default_selected_whole_span_keeps_today`

#### Scenario: proof 7 — the cap boundary does not move

- **GIVEN** a whole-scalar env value of exactly 16384 bytes, and the
  same route with a 16385-byte plain value, and a 16385-byte value
  containing `${`
- **WHEN** the three routes are loaded
- **THEN** the 16384-byte route SHALL load as a literal; the 16385-byte
  plain route SHALL load as a literal (today's path: plain gated values
  never reach Simple's cap); the `${`-bearing over-cap route SHALL fail
  at Simple's unchanged `check_source_len`, exactly as a >16 KiB
  slot-bearing scalar fails today (pre-change evidence:
  `probe_8_over_length_slot_bearing_scalar_fails_today`,
  `probe_8b_over_length_plain_literal_loads_today`)
- **TEST** `rule1_cap_boundary_16384_whole_scalar_loads` and
  `rule1_overcap_whole_span_today_path`

#### Scenario: the bare-log whole-scalar keeps backslashes and whitespace (declared fidelity change)

- **GIVEN** an environment variable `NAME` whose value is `a\\b` (two
  consecutive backslashes), a step `log: ${env:NAME}` (whole scalar), and
  a whole-scalar value of `  padded  `
- **WHEN** the routes are loaded and the steps run
- **THEN** the message SHALL be `a\\b` with BOTH backslashes (today the
  always-Simple lowering collapses it to `a\b` — pre-change evidence:
  `probe_9_bare_log_double_backslash_today`), and the padded message
  SHALL keep its leading and trailing whitespace and an empty value
  SHALL load as an empty literal (today Simple outer-trims and errors on
  empty sources); the gated `log.message` VALUE mapping keeps its
  verbatim behavior unchanged (pre-change evidence:
  `probe_9b_log_message_value_double_backslash_today`)
- **TEST** `rule1_bare_log_keeps_backslashes`

#### Scenario: canon dollar-dollar behavior is preserved

- **GIVEN** a step `set_body: '$${header.h}'` with header `h` equal to
  `B`, and a step `set_body: '$$$${header.h}'` (exactly four authored
  dollar characters before `{header.h}`)- **WHEN** both routes are loaded and run
- **THEN** the first body SHALL be `B` (whole slot; pre-change evidence:
  `probe_1_route_file_dollar_dollar_header`) and the second body SHALL be
  `$B` (`$` plus the live slot; pre-change evidence:
  `probe_1b_route_file_quadruple_dollar_is_dollar_plus_slot`)
- **TEST** `rule4_canon_dollar_dollar_pins`

#### Scenario: the authored escape product keeps today's runtime failure

- **GIVEN** a route source containing `set_body: "$${env:NAME}"` with
  `NAME` set
- **WHEN** the route is compiled and the step runs
- **THEN** the behavior SHALL be byte-identical to today: the escape
  product compiles as a `lang:` slot and fails at runtime (pre-change
  evidence: `probe_4a_dollar_dollar_env_token`; the lvb scenario "escaped
  env literal becomes a slot and fails at runtime" stays verbatim)
- **TEST** `rule4_escape_product_runtime_failure_unchanged`

#### Scenario: joined clean values stay byte-identical

- **GIVEN** joined inserted values containing none of `$`, `{`, `}`, and
  not ending in `\` (plain words, paths with interior backslashes,
  numbers-in-text)
- **WHEN** the routes are loaded
- **THEN** the lowered artifacts SHALL be byte-identical to today
- **TEST** `rule2_joined_clean_value_byte_identical`

#### Scenario: an empty joined value keeps today's authored assembly

- **GIVEN** an environment variable `EMPTY` whose value is empty, and a
  step `set_body: '$$${env:EMPTY}{header.h}'` with header `h` = `B`
- **WHEN** the route is loaded and the step runs
- **THEN** the bytes SHALL be exactly today's (the empty value
  contributes nothing; the assembled slot is authored intent):
  the body SHALL be `B`
- **TEST** `rule2_empty_value_authored_assembly_unchanged`

#### Scenario: unprotected positions stay byte-identical

- **GIVEN** env-substituted values at a `to:` URI, a route `id`, a
  `simple:` selector, `throw.data`, an endpoint `parameters` map, and the
  route-level `parameters` map
- **WHEN** the routes are loaded
- **THEN** every substituted value SHALL appear verbatim, byte-identical
  to the pre-change build (pre-change evidence:
  `probe_6_unprotected_positions_verbatim`)
- **TEST** `rule4_unprotected_positions_byte_identical`

#### Scenario: nested literal leaves stay byte-identical

- **GIVEN** an environment variable `NAME` whose value contains `${`, and
  a step `set_body: {value: {msg: '${env:NAME}'}}`
- **WHEN** the route is loaded
- **THEN** the nested leaf SHALL keep today's bytes exactly (never gated,
  never bypassed; pre-change evidence:
  `probe_5_gate_caller_inventory`, nested rows)
- **TEST** `rule4_nested_leaf_byte_identical`

#### Scenario: defaults with authored escapes keep today's behavior

- **GIVEN** the `probe_3` and `probe_3b` documents
  (`${env:N:-\${header.h}}` with `N` unset and with `N` set)
- **WHEN** the routes are loaded and run
- **THEN** the outcomes SHALL be byte-identical to today (pre-change
  evidence: `probe_3_default_with_authored_escape_unset_selects_split_token`,
  `probe_3b_default_with_authored_escape_lookup_selected`; defaults are
  authored text — rc-seeu7 owns their quirks)
- **TEST** `rule1_default_selected_authored_escape_unchanged`

#### Scenario: out-of-scope carriers stay byte-identical

- **GIVEN** the same documents routed through the legacy whole-text
  splice (`interpolate_env_with`), the `camel-cli` job path
  (`interpolate_with_args`), a successful JSON load
  (`parse_json_routes_with_env`, which splices first), and a route
  template's materialized body
- **WHEN** those paths run
- **THEN** their products SHALL be byte-identical to the pre-change build
  (rc-xn23m owns extending the splice and job paths)
- **TEST** `rule4_out_of_scope_carriers_byte_identical`

#### Scenario: position table over all 19 step containers with alignment

- **GIVEN** a document carrying a whole-scalar env token under each of
  the 19 step-container owner structs (route, on_exception,
  circuit_breaker fallback, loop, when/otherwise, do_try, catch, finally,
  split, multicast, transacted, idempotent_consumer, cache on_miss,
  throttle, load_balance, REST operation, MCP tool, MCP resource,
  predicate block)
- **WHEN** the position table test runs
- **THEN** every container's whole-scalar value SHALL lower to a literal
  carrying the raw value, the walk's leaf classifications SHALL align
  with the lowering's traversal order (REST and MCP expansions preserve
  document order), and the unprotected rows SHALL stay byte-identical
- **TEST** `position_table_19_structs_alignment`

#### Scenario: the error never names a value

- **GIVEN** any rule-2 load failure (joined value containing `$`, `{`,
  `}`, or ending in `\`)
- **WHEN** the error is rendered
- **THEN** the message SHALL name the position and every offending span
  (verb and token; both spans when both are dirty) and SHALL NOT contain
  any resolved value text
- **TEST** `rule2_error_redaction` (asserted inside each rule-2 error
  test)

#### Scenario: bare sequence under set_body keeps failing validation

- **GIVEN** a step `set_body:` followed by a YAML block sequence
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with the `SetBodyConfig` language/source
  validation error, exactly as today (pre-change evidence:
  `probe_5_gate_caller_inventory`)
- **TEST** `rule4_bare_sequence_rejection_unchanged`
