# Probe log — dsl-literal-placeholder-preserve (rc-luew6, part B v1, mission 778)

Runtime probe per e_opus ruling 777: every claim in `design.md` cites a
passing test below. The tests live in
`crates/camel-dsl/src/literal_placeholder_probe.rs` (camel-dsl `--lib`,
first commit, no blessing gate). Harness: the LANDED part-A
`camel-language-simple` decoder, today's `env_interpolation` tree walk,
today's `yaml.rs` `${}` value gate. Header `h=B` when a header is read.

Command: `cargo test -p camel-dsl --lib literal_placeholder_probe -- --nocapture --test-threads=1`
Result: **14 passed, 0 failed.**

## Q1 — route-file `$${header.h}` (canon question)

| test | input | substituted scalar | wire |
|---|---|---|---|
| `probe_1_route_file_dollar_dollar_header` | `$${header.h}` | `${header.h}` | **`B`** |
| `probe_1b_route_file_quadruple_dollar_is_dollar_plus_slot` | `$$$${header.h}` | `$${header.h}` | `$B` |

**Answer: `B` (whole slot).** The env pass reduces `$$` → `$` in both
carriers (`probe_7_splice_and_tree_walk_agree`: tree walk and legacy splice
produce identical products). **Canon `language-value-boundary` stays as
written** — no MODIFIED delta needed for the probe-1 question.

## Q2 — split opener

| test | input (S=`\`, D=`$`) | substituted | wire |
|---|---|---|---|
| `probe_2_split_opener_inserted_slash_and_dollar` | `${env:S}${env:D}{unknown}` | `\${unknown}` | literal `${unknown}` (compiles today; no header read) |

Today the data-assembled `\` + `${` lands as A's template escape and renders
literal text — but the `${` on the wire is DATA-ASSEMBLED. v1 defines the
outcome as a load error (fail-closed join rule: the inserted `S` span ends in
`\`, the inserted `D` span ends in `$`).

## Q3 — `${env:N:-\${header.h}}`

| test | N | substituted scalar | wire |
|---|---|---|---|
| `probe_3_default_with_authored_escape_unset_selects_split_token` | unset | `\${header.h}` | literal `${header.h}` |
| `probe_3b_default_with_authored_escape_lookup_selected` | `${header.h}` | `${header.h}}` | `B}` |

The default capture `[^}]*` stops at the authored brace, so the selected
default is the SPLIT token `\${header.h`; the authored trailing `}`
reassembles a complete escaped opener. With the lookup selected, the value
joins the authored brace into a stray literal `}` on the wire (`B}`).
rc-seeu7 owns the token-aware default mask; v1 documents and leaves this
unchanged.

## Q4 — the seven required proof inputs, today

| test | input | today's outcome | v1 target |
|---|---|---|---|
| `probe_4a_dollar_dollar_env_token` | `$${env:NAME}` | escape product `${env:NAME}` becomes a Simple slot; loads, then FAILS AT RUNTIME (standalone text: "No language resolver configured"; in a configured context the missing-language error fires) | literal `${env:NAME}` on the wire (proof 1) |
| `probe_4b_env_value_with_slot` | value `x${foo}y` via `${env:NAME}` | substituted text gates to Simple and FAILS AT COMPILE (`unrecognized token`) | stays literal (proof 2) |
| `probe_4c_windows_path_undoubled` | value `C:\tmp` | `Literal("C:\\tmp")` → wire `C:\tmp` — **already correct today** | preserved (proof 3) |
| `probe_4d_default_trailing_backslash_resolves` | `${env:NAME:-C:\}` unset | `Literal("C:\\")` → wire `C:\` — **already correct today** | preserved (proof 4) |
| `probe_4e_prefix_join_attack` | `$$${env:NAME}` with value `{header.h}` | substituted `${header.h}` → **LIVE slot assembled from data; header read, wire `B`** | load error via join rule (proof 5) |
| `probe_4f_whole_scalar_slot_value` | whole-scalar `${env:NAME}` with value `${header.h}` | **LIVE slot from data; wire `B`** (canon scenario "env value equal to a slot becomes a slot") | superseded: literal on the wire |
| `probe_6_unprotected_positions_verbatim` | `to:` URI, route id, `simple:` selector | substituted values appear VERBATIM (unprotected) | byte-identical (proof 6) |
| fixtures | single-quoted YAML fixtures throughout the probe module parse | ✓ | proof 7 (v1 test) |

## Q5 — `bare_string_value_source` callers vs the literal branch

`probe_5_gate_caller_inventory`. Two call sites exist
(`crates/camel-dsl/src/yaml.rs`): `literal_value_source` (bare
`set_body`/`transform` values, `SetBodyData::Literal`) and the
`parse_value_source` literal arm (every `value:`-style position). One gate
serves YAML and JSON (shared lowering `route_dsl_to_declarative_route`).

| authored position | substituted plain value | class |
|---|---|---|
| `set_body: '<token>'` | `plain` | Literal |
| `transform: '<token>'` | `plain` | Literal |
| `set_body: {value: <token>}` | `plain` | Literal |
| `set_header: {key, value: <token>}` | `plain` | Literal |
| `set_property: {name, value: <token>}` | `plain` | Literal |
| `log: {message: {value: <token>}}` | `plain` | Literal |
| nested object leaf `set_body: {value: {msg: <token>}}` | `plain` | Literal (never gated) |
| authored slot `set_body: 'Got ${header.h}'` | — | Expression(simple) |

**Probe finding (new):** a bare SEQUENCE under `set_body` never reaches the
literal arm — serde's positional seq visit captures it as
`SetBodyConfig { value: e0, language: e1, .. }` and the config validation
rejects it: `set_body: 'language' and 'source' must be set together`.
Bare arrays are NOT literal bodies through YAML block sequences today;
the v1 position table needs no Sequence branch under set_body/transform.

## Carrier parity

`probe_7_splice_and_tree_walk_agree`: the legacy whole-text splice and the
canonical tree walk produce the identical product (`$$` → `$`).

## Q6 — the 16 KiB Simple source cap (added after spec-bless round 1)

| test | input | outcome |
|---|---|---|
| `probe_8_over_length_slot_bearing_scalar_fails_today` | 16384-byte scalar + `${header.h}` (16395 bytes substituted) | fails to load TODAY via Simple's `check_source_len` — an over-length slot-bearing scalar is already a load error |
| `probe_8b_over_length_plain_literal_loads_today` | >16 KiB scalar, env token substituted to a non-slot value | loads TODAY as `Literal` — the cap guards Simple sources only |

Design consequence (r1 finding fix): an escaped protected scalar whose
form exceeds the cap reaches the SAME guard and fails the same way — no
raw re-run fallback exists (a raw re-run would re-create the data slot
that `probe_4f` pins). Scope correction (r3 finding): at GATED positions
the only flipped class is documents that today load ONLY by compiling a
data slot; at ALWAYS-SIMPLE positions the tier rule (design.md, Length
cap) keeps slot-free cap-boundary documents loading with today's exact
backslash rendering (`probe_9c` pins the today-doc), so no slot-free
today-loading document is newly rejected anywhere.

## Q7 — the always-Simple log forms (added after spec-bless round 2)

| test | position | value `a\\b` (two backslashes, no `${`) |
|---|---|---|
| `probe_9_bare_log_double_backslash_today` | bare `log:` string (always Simple) | wire `a\b` — the always-Simple lowering COLLAPSES the doubled backslash today |
| `probe_9b_log_message_value_double_backslash_today` | `log.message` VALUE mapping (gated) | `Literal("a\\b")` — never reaches Simple, both backslashes verbatim |

| `probe_9c_bare_log_cap_boundary_with_backslash_loads_today` | bare `log:`, raw substituted form exactly 16384 bytes, interior `\`, no `${` | LOADS today — the r3 tier rule keeps this class loading under v1 with today's exact backslash rendering |

Design consequence (r2 finding fix): the always-Simple positions are their
own decode class (`ProtectedAlwaysSimple`) — the walk never decode-decodes
them; the encoded form is final and Simple renders it under the tier rule.
Tier 1 (fits) changes the bare log class's substituted-`\\` rendering from
collapsed (`a\b`) to verbatim (`a\\b`) — a declared fidelity improvement,
pinned by a delta scenario. Tier 2 (cap boundary) keeps today's exact
rendering. The gated value-mapping form is unchanged.

## Indirect parse paths that reach the same gate (structural, no separate test)

JSON parse (`parse_json_to_declarative_inner` → same lowering), REST
lowering (`expand_rest_into`; `set_header_if_absent` values are
REST-generated, never authored), MCP lowering (`expand_mcp_into`), template
materialization (`parse_json_to_declarative_with_script_ctx` — no env walk
on that path), job path (`camel-cli` `interpolate_with_args` splice → parse).
Each keeps today's semantics under v1; byte-identity tests pin them.
