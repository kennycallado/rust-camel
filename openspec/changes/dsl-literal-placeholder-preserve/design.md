# Design: dsl-literal-placeholder-preserve (part B, narrowed v1)

bd: rc-luew6. Split part B of e_opus ruling 773; part A
(`simple-template-escapes`) landed `c0960d1fb`, archived `0f768fabf`; its
template-mode escape grammar (`\\` → `\`, `\${` → literal `${` in literal
runs; slot content keeps today's grammar) is in the current canon and is
READ, not changed. Mechanism narrowed per ruling 777 after mission 777
parked at the spec-gate cap (4× REJECTED on a span-aware literal-run
protection with parity/provenance rules). Crate scope: **camel-dsl ONLY**.
No new dependencies; two workspace dev-dependencies
(`camel-language-simple`, `camel-language-api`) exist for the probe harness
only and are test-only.

## Probe findings (first commit `717fb6597`; full log in `probe-log.md`)

Every outcome below cites a passing probe test. Claims without a citation
were not used.

1. **Route-file `$${header.h}` evaluates the whole slot** —
   `probe_1_route_file_dollar_dollar_header`: substituted scalar
   `${header.h}`, wire `B`. Canon `language-value-boundary` (§"Simple
   expressions treat whole literals as raw text", the route-file paragraph)
   is **correct as written; no canon fix**. `probe_1b_...`: `$$$${header.h}`
   → `$B` (canon's second claim). `probe_7_splice_and_tree_walk_agree`: tree
   walk and legacy splice produce identical `$$` → `$` products.
2. **Split opener** — `probe_2_split_opener_inserted_slash_and_dollar`
   (`${env:S}${env:D}{unknown}`, S=`\`, D=`$`): substituted scalar
   `\${unknown}`; compiles TODAY and renders literal `${unknown}` via A's
   decoder — a data-assembled `${` on the wire. v1 defines this boundary as
   a load error.
3. **Split default** — `probe_3_default_with_authored_escape_unset_selects_split_token`:
   the default capture stops at the authored brace (selected token
   `\${header.h`), the authored `}` rejoins it to `\${header.h}`, wire
   literal `${header.h}`. `probe_3b_...` (lookup selected): wire `B}` (slot
   plus stray authored brace). v1 documents both and leaves them unchanged
   (rc-seeu7 owns the token-aware default mask).
4. **Proof inputs today** — `probe_4a` (escape product loads, fails at
   runtime), `probe_4b` (env `${foo}` fails at compile), `probe_4c`
   (`C:\tmp` → wire `C:\tmp` — already correct), `probe_4d`
   (`${env:NAME:-C:\}` → wire `C:\` — already correct), `probe_4e`
   (prefix-join `$$${env:NAME}` with `{header.h}` → **live slot**, wire
   `B`), `probe_4f` (whole-scalar value `${header.h}` → **live slot**, wire
   `B`), `probe_6` (unprotected `to:` URI, route id, `simple:` selector
   substituted verbatim).
5. **Gate callers** — `probe_5_gate_caller_inventory`: exactly two call
   sites reach `bare_string_value_source`
   (`literal_value_source` for bare `set_body`/`transform` values; the
   `parse_value_source` literal arm for every `value:`-style position
   including `log.message.value`); one gate serves YAML and JSON via the
   shared `route_dsl_to_declarative_route` lowering. Substituted plain
   values land `Literal` at all six positions; nested object leaves stay
   literal (never gated). **New finding:** a bare SEQUENCE under
   `set_body` never reaches the literal arm — serde's positional seq visit
   captures it as `SetBodyConfig { value: e0, language: e1, .. }` and the
   config validation rejects it. The -b design's "bare array bodies are
   literal-branch inputs" claim is FALSE at the deserializer level; the v1
   position table needs no Sequence branch under `set_body`/`transform`.

### The landed Simple decoder (read-only facts this design leans on)

`parse_template` (`crates/languages/camel-language-simple/src/parser.rs`):
outer-trims first; the whole-slot rule matches only a source whose first two
characters are `${`; then one left-to-right pass where, in LITERAL runs,
`\${` renders literal `${` and `\\` renders literal `\` (a lone `\` stays
verbatim), while an unescaped `${` opens a slot whose content keeps today's
grammar. `check_source_len` caps the source AS RECEIVED at
`MAX_SOURCE_BYTES = 16 * 1024`.

### The gate (yaml.rs, unchanged in v1)

`bare_string_value_source` (yaml.rs:2543): a top-level `Value::String`
containing `${` lowers to `ValueSourceDef::Expression { language: "simple",
source }`; everything else returns `ValueSourceDef::Literal(value)`
VERBATIM. The branch decision is therefore a deterministic function of the
assembled scalar text at a gated position: contains `${` → Simple; else →
Literal. v1 exploits this determinism instead of adding a gate-side decode.

## Chosen mechanism: per-span escaping + fail-closed join rule

### Protection scope — the gate state machine (protected positions)

Threaded through `interpolate_value` (YAML) and `interpolate_json_value`
(JSON) identically. State ∈ {Off, Protected, ProtectedAlwaysSimple,
ProtectedNested, VerbBody, VerbValue, VerbLog, VerbLogMessage} plus
per-mapping `step_scope: bool`. A
step-list key triggers step scoping ONLY when the mapping containing it was
entered as a recognized step container. The exhaustive owner table (19
`Vec<RouteDslStep>` fields; grep-verified at HEAD):

| owner struct | step-list key | route_ast.rs / mcp.rs line |
|---|---|---|
| RouteDslRoute | `steps` | route_ast.rs:220 |
| RouteDslOnException | `steps` | route_ast.rs:432 |
| RouteDslCircuitBreaker | `fallback` | route_ast.rs:465 |
| LoopFullConfig | `steps` | route_ast.rs:556 |
| PredicateBlock | `steps` | route_ast.rs:1044 |
| ChoiceData | `otherwise` | route_ast.rs:1061 |
| DoTryData | `steps` | route_ast.rs:1075 |
| CatchClauseData | `steps` | route_ast.rs:1095 |
| FinallyData | `steps` | route_ast.rs:1103 |
| SplitData | `steps` | route_ast.rs:1134 |
| MulticastData | `steps` | route_ast.rs:1278 |
| TransactedData | `steps` | route_ast.rs:1306 |
| IdempotentConsumerBody | `steps` | route_ast.rs:1568 |
| CacheConfig | `on_miss` | route_ast.rs:1643 |
| ThrottleData | `steps` | route_ast.rs:1827 |
| LoadBalanceData | `steps` | route_ast.rs:1850 |
| RouteDslRestOperation | `steps` | route_ast.rs:1999 |
| RouteDslMcpTool | `steps` | mcp.rs:205 |
| RouteDslMcpResource | `steps` | mcp.rs:505 |

MCP tool/resource step lists are real pipelines (`expand_mcp_into` lowers
them into consumer-shaped routes through the same gate). A step-list KEY
NAME alone proves nothing: `ThrowData.data`, endpoint `parameters`, and the
route-level `parameters` map carry verb-named keys as DATA and never step-scope.

State transitions (gated positions = the strings the gate lowers):

- Off (default). Inside a recognized container, a step-list key makes each
  element mapping step-scoped (its direct keys are verb-name candidates);
  step scope is per-mapping and cleared on every non-verb descent.
- step_scope AND key `set_body`/`transform`: STRING child → Protected;
  MAPPING child → VerbBody; SEQUENCE child → Off (probe finding: a bare
  sequence never parses as a literal body — it dies in `SetBodyConfig`
  validation, so there is no gate position to protect).
- step_scope AND key `set_header`/`set_property`: MAPPING child →
  VerbValue; other shapes → Off.
- step_scope AND key `log`: STRING child → ProtectedAlwaysSimple (the bare
  log string is ALWAYS lowered to Simple — never the literal branch);
  MAPPING child → VerbLog.
- VerbBody / VerbValue: key `value` → Protected; every other key → Off.
- VerbLog: key `message` → VerbLogMessage; every other key → Off.
- VerbLogMessage: STRING child → ProtectedAlwaysSimple (string-form
  `log.message` is always Simple, same as the bare log string); MAPPING
  child: key `value` → Protected; the selector keys (`source_file`,
  `simple`, `source`, `language`, `rhai`, `js`, `jsonpath`, `xpath`,
  `minijinja`) → Off.
- Protected: the GATED string position (bare or `value:` wrapper).
  ProtectedNested: any string deeper inside a Protected position's value
  (object/array literal leaves — never gated, always Literal).
- UNPROTECTED everywhere (byte-identical): destination URIs (`to`/`from`)
  and their `parameters` maps, the route-level `parameters` map, route ids,
  `key`/`name`, `level`, all selector fields, `throw.data`, and every other
  data field. Route-template materialization is excluded at the path level
  (the materializer never runs env interpolation — no reference in
  `template/`; interpolation is a discovery/load stage).

This table matches the gate decoder field for field: every Protected
position is a `bare_string_value_source` gate position (bare string,
`value:` wrapper, or always-Simple bare log string), and nothing else is
protected. The implementation carries a table test over all 19 owners.

### Scanner span classification (env_interpolation.rs)

`interpolate_string` already classifies every match; v1 makes the three
arms EXPLICIT span carriers at protected leaves:

- **arm 1 — authored escape spans** (`$${env:X}` / `$${arg:X}`): today the
  product `${ns:...}` is emitted raw and becomes a `lang:` slot (runtime
  failure, `probe_4a`). v1 emits the span ESCAPED (`\${ns:...}`) at
  protected positions, so the assembled scalar takes the Simple branch and
  A's decoder renders the literal `${env:NAME}` (proof 1).
- **arm 2 — authored `$$` products** (a single `$`): emitted RAW, never
  escaped, never join-checked (authored intent; canon `$${header.h}` → `B`
  and `$$$${header.h}` → `$B` stay byte-identical — probe_1/probe_1b).
- **arm 3 — data spans** (lookup values and selected defaults): escaped on
  their own (interior `\` doubled, `${` → `\${`).

### Encoding + join rule (per protected leaf)

Applied only at Protected/ProtectedNested leaves whose authored scalar
carries a token; all other scalars pass through byte-identical:

1. Scan the authored scalar with the shared scanner, building the output as
   (literal text | arm-1 span | arm-2 `$` | arm-3 span) segments. Text
   outside spans is copied verbatim.
2. **Join rule (fail-closed, clear load error)** — reject the load when
   (precision per the "Join-rule precision" section below):
   - an arm-3 span's content STARTS with `{` or `$` (unconditional);
   - the output immediately before ANY span (arm-1 or arm-3) ends with `\`
     or `$` — authored text or an arm-2 product (unconditional);
   - an arm-3 span's content ends with `\` AND the next emitted character
     is `{` or `$` (end-of-scalar and ordinary-text followers pass);
   - an arm-3 span's content ends with `$` AND the next emitted character
     is `{`.
   The error names the position (verb + key path) and the boundary
   character. This covers the split opener (probe_2: the S span ends in
   `\` directly before the D span's `$`), the prefix-join attack
   (probe_4e: the `{header.h}` span starts with `{` AND follows an arm-2
   `$`), and `\`-prefix joins. Arm-2 products are never rejected on their
   own; with no span following, `$$` behaves exactly as today.
3. **Encoding** — arm-1 spans: prefix the product with `\` (`${env:X}` →
   `\${env:X}`; the product never contains `\`). Arm-3 spans: double every
   interior `\` and turn every `${` into `\${`. Everything else verbatim.
4. **Decode (position-precise — three classes):**
   - **Protected (gated; the `bare_string_value_source` positions)** and
     the assembled scalar contains `${`: the gate takes the Simple branch;
     the LANDED decoder consumes `\${` and `\\` in literal runs. No
     yaml.rs change.
   - **Protected (gated)** and the assembled scalar contains NO `${`: the
     gate takes the Literal branch; the walk decodes its own insertions
     (`\\` → `\` within encoded spans) before writing the leaf. (With no
     `${` in the assembled text, no `\${` can exist — only backslash
     doublings need undoing.)
   - **ProtectedAlwaysSimple (bare `log:` string and string-form
     `log.message` — r2 finding carve-out):** these positions NEVER take
     the literal branch (`yaml.rs:1083-1113`: bare log strings always
     lower to Simple), so the walk NEVER decode-decodes them; the encoded
     assembled text is FINAL and Simple's decoder renders it, under the
     tier rule of the Length cap section (r3 finding): full encoding when
     it fits the cap, `${`-escape-only encoding next (backslashes keep
     TODAY's exact rendering), load error only when today could only have
     compiled a data slot. Substituted `${x}` renders literal (escaped
     opener decoded); substituted `\\` renders VERBATIM under tier 1 —
     a DECLARED fidelity improvement over today, where the always-Simple
     lowering collapses the doubled backslash to one on the wire
     (`probe_9_bare_log_double_backslash_today`: wire `a\b` today, `a\\b`
     under tier 1; strictly more preserving, never a live slot, pinned by
     a delta scenario). Tier 2 keeps today's exact rendering for
     cap-boundary scalars (`probe_9c_...` pins the loadable today-doc).
   - **ProtectedNested** (never gated): the walk decodes its own
     insertions fully (`\${` → `${`, `\\` → `\` within encoded spans)
     regardless of `${` presence.
   The walk knows exactly which characters it encoded, so authored `\`
   runs and authored `\\` are untouched — no compat break at any
   unprotected or authored position (the -b design's unconditional
   literal-branch decode, and its recorded `\\` decode break, do NOT
   exist in v1). The gated log.message VALUE mapping keeps today's exact
   behavior (`probe_9b_log_message_value_double_backslash_today`: Literal,
   both backslashes verbatim — unchanged).
5. **Length cap (r1 finding fix — NO raw re-run; r3 finding fix — tiers
   at always-Simple positions):** the escaped protected scalar that
   exceeds the 16 KiB Simple source cap reaches Simple's UNCHANGED
   `check_source_len` and fails to load there, exactly as an over-length
   slot-bearing scalar does today (`probe_8_over_length_slot_bearing_scalar_fails_today`).
   There is deliberately NO fallback to raw substitution: a raw re-run of
   a slot-bearing value re-creates the data slot the whole change exists
   to prevent (probe_4f's mechanism — the spec-bless r1 semantic blocker).
   Plain literals at GATED positions keep loading with no cap at all
   (`probe_8b_...`: the cap guards Simple sources only; the Literal branch
   never reaches it).
   At **ProtectedAlwaysSimple** positions the r3 finding applies: the
   full encoding (backslash doubling) can push a slot-free scalar that
   loads today past the cap (`probe_9c_...`: a raw 16384-byte bare log
   with an interior backslash loads today; doubling makes it 16385). The
   always-Simple tier rule therefore is:
   1. full encoding fits the cap → use it (exact fidelity — probe_9's
      declared verbatim-`\\` rendering);
   2. else, MINIMAL ODD-RUN-AWARE `${` ESCAPING: insert `\` before a
      data `${` only when the emitted output immediately before it ends
      with an EVEN (incl. zero) number of `\`; a data `${` already
      preceded by an odd `\` run is left alone (the data's own backslash
      escapes it, exactly as today). This keeps every substituted
      backslash on TODAY's exact rendering path (raw runs hit the same
      collapse rules they hit today; a data `\${` is never double-escaped
      into a live slot) while every un-escaped data `${` becomes literal;
      3. else → load error; today that document could only have loaded by
      compiling a data slot (the declared flipped class — true at BOTH
      position classes now).
   With the tiers, the only documents that newly fail are those whose
   raw form could only load by compiling a data slot; no slot-free
   today-loading document is rejected. Worked tier-2 cases: data `a\\b`
   → emitted raw → today's collapse renders `a\b` (exactly today's wire);
   data `x\${y}` → the `${` sits behind an odd `\` run → left untouched →
   literal `x\${y}` (exactly today's wire, never double-escaped into a
   slot); data `${y}` → even run → escaped → literal `${y}` (the
   protection; today a live slot).
6. **Legacy paths pass unprotected, byte-identical:** `interpolate_env_with`
   (whole-text splice), `interpolate_with_args` (job path), the JSON repair
   splice, and route-template materialization keep today's semantics
   (rc-xn23m owns extending protection to the first two).

### Typed-probe / provenance interplay (unaffected)

Whole-scalar provenance (`is_whole_scalar_env_token`) runs BEFORE
substitution on the authored scalar — unchanged. Clean integer/boolean
values never contain `\` or `${`, so typed-probe candidates and coercion
subsets are unaffected; escaped values are never clean-integer candidates.

### Worked cases (each cites its probe test)

- `$${env:NAME}` protected: arm-1 span escaped → assembled `\${env:NAME}`
  → Simple, not whole-slot → literal `${env:NAME}` (proof 1; v1 target of
  `probe_4a`).
- `$${header.h}` protected: NO span (arm-2 product + authored text) →
  assembled `${header.h}` → whole slot → wire `B` (canon; `probe_1`).
- `$$$${header.h}`: two arm-2 products → assembled `$${header.h}` → `$` +
  live slot → `$B` (canon; `probe_1b`).
- `$$${env:NAME}` with `{header.h}`: the data span starts with `{` and
  follows an arm-2 `$` → LOAD ERROR (proof 5; v1 target of `probe_4e`).
- `${env:S}${env:D}{unknown}` (S=`\`, D=`$`): the S span ends in `\`, the
  D span ends in `$` → LOAD ERROR (v1 target of `probe_2`).
- `Hello ${env:NAME}` with NAME=`${header.h}`: data span escaped →
  assembled `Hello \${header.h}` → literal `Hello ${header.h}` (v1 target
  of `probe_4f`; supersedes the canon scenario "env value equal to a slot
  becomes a slot").
- NAME=`C:\tmp`: data span `C:\tmp` has no join-forming boundary; assembled
  `C:\\tmp`; no `${` → Literal → walk decodes → wire `C:\tmp` (proof 3;
  `probe_4c` unchanged).
- `${env:N:-C:\}` unset: selected default `C:\` at TRUE end-of-scalar —
  provably inert trailing run, passes; walk decode keeps the single `\`
  (proof 4, `probe_4d` unchanged).
- `${env:S}${env:D}{unknown}`: the S span's trailing `\` is immediately
  followed by the D span's `$` (join-forming) → LOAD ERROR (v1 target of
  `probe_2`).
- bare `log: '${env:N}'` with N=`a\\b` (two backslashes, no `${`):
  ProtectedAlwaysSimple → escaped form final → Simple renders `a\\b`
  verbatim; today's always-Simple lowering collapses it to `a\b`
  (`probe_9_bare_log_double_backslash_today` — declared fidelity change).
  The `log: {message: {value: ...}}` mapping form keeps today's Literal
  behavior byte-identical (`probe_9b_...`).

### Join-rule precision (boundary-conditioned, still fail-closed)

The flat boundary list needs one precision so working forms are not newly
rejected; every case that can actually assemble `\${` or `${` under data
control remains a load error:

- **Arm-3 span ends in `\`:** reject only when the NEXT emitted character
  is `{` or `$` (that join alone can form `\${` or `\$`-material). At
  true end-of-scalar, or before ordinary text, the trailing `\` passes and
  the walk decode keeps the single `\` (proof 4: `${env:N:-C:\}` → `C:\`,
  `probe_4d`; `C:\tmp` interior runs are untouched, `probe_4c`).
- **Arm-3 span ends in `$`:** reject only when the next emitted character
  is `{` (the only `$`-join that can form a slot). A trailing `$` before
  ordinary text passes (`5$ off` stays `5$ off`).
- **Arm-3 span starts with `{` or `$`:** UNCONDITIONAL reject — the span
  sits directly against whatever authored text precedes it and the rule
  refuses to guess (`probe_4e`'s `{header.h}`).
- **Authored `\`/`$` run immediately before ANY span (arm-1 or arm-3):**
  UNCONDITIONAL reject — an authored lone `\`, `$`, or arm-2 `$$` product
  directly against a span is exactly the escape/slot-forming join
  (`\$$${env:X}`, `$$${env:NAME}`).

Authoring `\${env:NAME}` (A's masked opener, no span) keeps rendering
literal `${env:NAME}` — the authored `\` is consumed by A's decoder, and
arm-1 spans only arise from the `$${ns:...}` double-dollar form, whose
authored `\`-prefix join is rejected (declared; today that authored form
renders literal through the decoder, tomorrow it is a named load error).
`$$` with NO span following keeps today's behavior exactly (canon
`probe_1`/`probe_1b`).

### Error surface

New `TreeInterpolateError::JoinRule { position, detail }` variant (or an
equivalent named error on the string path) carrying the verb/key path and
the offending boundary; surfaced as a clear `CamelError::RouteError` at
load. The legacy splice path keeps its existing error shape (unprotected).

## Spec disposition

- `specs/dsl/spec.md` — ADD requirement "Route-value positions preserve
  substituted literal `${...}`" (the seven proofs, the join-rule
  rejections, the position table, byte-identity rows, JSON twin parity,
  length guard, bare-sequence rejection pin, canon `$${header.h}`
  preservation pins).
- `specs/language-value-boundary/spec.md` — MODIFIED ×2:
  1. "Environment and job-argument substitutions are trusted" — the
     deferral sentence replaced by the protection behavior at route-value
     positions; scenarios "env value equal to a slot becomes a slot" and
     "escaped env literal becomes a slot and fails at runtime" superseded
     IN PLACE (headers preserved, THEN blocks updated, supersession notes);
     the other two scenarios verbatim.
  2. "Bare top-level string value sources interpolate consistently" — the
     SHALL sentence scoped to AUTHORED `${...}` (a substituted
     `${...}` at a protected position now reaches the wire as literal
     text per the new dsl requirement); all 8 scenario headers and THENs
     verbatim.
- Every other lvb requirement (incl. "Simple expressions treat whole
  literals as raw text" — the canon the probe confirmed — and "Simple
  template expressions preserve literal text") is untouched.

## Docs disposition

- `docs/src/configuration/env-interpolation.md`: the route-value section
  states the landed behavior (substituted `${...}` and the `$${env:X}`
  escape stay literal at route value positions; ambiguous joins are load
  errors; splice/job paths keep today's semantics) and replaces the
  workaround note.
- `docs/src/yaml-dsl/step-verbs/basic.md`: minimal update to the same
  effect. `docs/src/languages/simple.md` (A's escape table) needs no
  change.

## Test design (v1; all in camel-dsl)

- Probe updates: `probe_4a`, `probe_4b`, `probe_4e`, `probe_4f` (and
  `probe_2`) get their v1 assertions (the proofs); the pre-change outputs
  live in `probe-log.md`. `probe_1`, `probe_1b`, `probe_3*`, `probe_4c`,
  `probe_4d`, `probe_5`, `probe_6`, `probe_7` keep today's (unchanged)
  behavior.
- New `tests/literal_placeholder_preserve.rs`: the seven proofs end-to-end
  (discover → compiled step → Simple evaluation or literal), join-rule
  rejections (S/D split, trailing `\` before `{`, trailing `$` before `{`,
  leading `{`, leading `$`, authored `\` run, arm-2 `$` run), walk-decode
  pins (window path single `\`, default `C:\`, nested object decode),
  byte-identity rows (selectors/URIs/ids, splice, materialization), JSON
  twin parity, over-length pins (slot-bearing rejection at the unchanged
  cap; plain literal keeps loading), always-Simple log pins (bare log
  verbatim `\\`; `log.message` value mapping byte-identical).
- Position table test over all 19 owner structs (each container → step →
  `set_body` with a substituted token → protected literal; plus the
  unprotected rows: `to`/`from` URIs, ids, `throw.data`, endpoint and
  route-level `parameters`, selector fields).
- Gate pins: `route_escape_yields_simple_slot_in_body`
  (tests/env_escape_regression.rs) updated to the protected literal wire
  value; bare-sequence rejection stays pinned by the probe.
- `cargo test -p camel-language-simple` stays green (regression witness;
  no code change there).

## Known limitations (documented, out of scope)

- Env defaults containing authored `\${` keep the probe-pinned split-token
  behavior (rc-seeu7: token-aware mask). Ambiguous joins that v1 rejects
  will be rendered instead of rejected by rc-seeu7.
- Job path and legacy splice keep today's semantics (rc-xn23m).
- Route-template materialization never runs env interpolation (structural
  exclusion, unchanged).
- A data span ending in `\`/`$` before `{`/`$`, or following an authored
  `\`/`$` run, is a load error (documented; rc-seeu7 renders it later).
