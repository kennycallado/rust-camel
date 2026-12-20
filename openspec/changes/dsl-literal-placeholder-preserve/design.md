# Design: dsl-literal-placeholder-preserve (part B)

bd: rc-luew6. Split part B of e_opus ruling 773; part A
(`simple-template-escapes`) landed `c0960d1fb`, archived `0f768fabf`, and its
escape grammar is in the current canon. Probe re-verified against the LANDED A
implementation and the current sources at main `0f768fabf` (line numbers from
that state). Reference artifacts from the withdrawn combined change (branch
`feature/dsl-literal-placeholder-preserve` @ `86b1f766a`) were used read-only;
ruling-773 scope for B applies: escape inserted env/arg text only; protected
positions match the gate decoder field for field; mask exactly the 3-character
`\${`; the literal branch decodes the escapes. Crate scope: **camel-dsl ONLY**
(A's `camel-language-simple` is landed; the grammar is read, not changed).

Re-bless history. Round 1: span-aware mechanism, per-mapping step scope,
VerbLogMessage, bare arrays. Round 2: raw trailing `\`-runs (main-parity),
event-stream seam classification across empty spans, escape-prefix rule for
trailing-`$` boundaries, exhaustive container-ownership table, scanner-side
lookup screening. Round 3 (this revision): (1) substitution ALSO fires inside
authored Simple slot content (the scanner is grammar-blind), where the
template-mode literal escapes do not apply — the mask and the encoding are
now LITERAL-RUN-ONLY with decoder-exact slot-region tracking (both
compile-failure probes become main-parity); (2) the escape-prefix rule is
qualified by provenance so the canon `$${header.h}` → `$` + live slot
behavior is preserved while data-assembled boundaries stay literal; (3) the
container table gains the MCP tool/resource step lists (lowered into real
routes) and RouteTemplate materialization is EXPLICITLY EXCLUDED (it never
runs env interpolation); (4) the glossary distinctions (shared bare-string
gate vs nested literal leaves vs always-Simple log strings; literal runs vs
slot contents) are kept explicit in the delta.

## Probe findings (re-verified at 0f768fabf)

### A's template decoder is landed and exact — and literal-run-scoped

`crates/languages/camel-language-simple/src/parser.rs` `parse_template`
(253-334): outer-trims FIRST; the whole-slot rule (`whole_slot_source`) runs
before escape processing and matches only a source whose first two chars are
`${`; then ONE left-to-right pass: in LITERAL runs, `\${` → literal `${`,
`\\` → literal `\`, a lone `\` stays verbatim, and an unescaped `${` opens a
slot whose content runs to the FIRST `}` (parser.rs:303 `find('}')`) and is
parsed by the slot grammar — the two literal-run escapes DO NOT APPLY inside
slot content (canon: "slot content keeps today's grammar"). Substitution can
fire INSIDE authored slots: the scanner (`env_regex`) is grammar-blind and
matches `${env:X}` anywhere, including inside a slot's braces or its quoted
strings. Two main-behavior probes pin this:
- `set_body: '${"${env:VALUE}"}'` with `VALUE` = `a\"b`: main substitutes
  inside the slot → `${"a\"b"}` → the slot's quoted string parses (escaped
  `\"`) and the route compiles.
- `set_body: '${"a\${env:VALUE}b"}'` with `VALUE` = `n`: the authored `\${`
  here is SLOT CONTENT (not a literal-run escape), the scanner interpolates
  the token after it → `${"a\nb"}` → compiles.
Both passes must therefore be slot-region aware; escaping or masking inside
a slot creates NEW compile failures (round-3 Critical, verified: rule E
emitting `${"a\\"b"}` fails `unclosed double-quoted string`; restoring a
masked `\${` inside a slot fails `nested slots are not allowed`).
`check_source_len` caps the source AS RECEIVED by Simple at
`MAX_SOURCE_BYTES = 16 * 1024` (parser.rs:9). There is NO escape for a lone
`$` (canon: `$$` is a non-escape) — the encoder's expressible vocabulary is
exactly: doubled interior `\`, escaped `\${`, verbatim everything else.
**Trim boundary (specified):** the template branch decodes Simple's TRIMMED
source; edge-whitespace loss is identical to today's slot path; the literal
branch is untrimmed. A test pins both sides.

### The gate (yaml.rs) — one decode point serves every literal branch

`bare_string_value_source` (yaml.rs:2543): a top-level `Value::String`
containing `${` lowers to `ValueSourceDef::Expression { language: "simple",
source }`; everything else returns `ValueSourceDef::Literal(value)` VERBATIM
(no decode today). Per the crate glossary (crates/camel-dsl/CONTEXT.md:64-74)
three decoder classes are served by this one function and stay distinct:
the SHARED bare top-level string gate, NESTED literal leaves (object/array
elements, never gated), and the ALWAYS-Simple bare log string. Call shapes:

- `literal_value_source` (yaml.rs:2484) — the bare `set_body` / `transform`
  child. Per `SetBodyData` (route_ast.rs:866-894): a mapping under these keys
  is ALWAYS a value-source config; the Literal branch is every NON-OBJECT
  type — string, number, boolean, **array**, null. A bare ARRAY is a valid
  literal body, so its string elements are literal-decoder inputs and the
  walk must protect them.
- `parse_value_source` (yaml.rs:2774, literal arm at 2825) — the `value:`
  wrapper form of set_body/transform, `set_header.value`,
  `set_property.value`, `set_header_if_absent.value` (REST lowering), and
  `log.message` expression mappings (`LogMessageData::Expr`: `value` beside
  the selector fields `language`, `source`, `source_file`, `simple`, `rhai`,
  `jsonpath`, `xpath`, `js`, `minijinja` — yaml.rs:1127-1138);
- object/array literals nested inside a `value:` subtree arrive inside the
  same `Literal(value)` (nested strings stay literal, gate or no gate).

Decoding inside `bare_string_value_source`'s literal arm covers the bare
top-level string without `${` and nested object/array literal string leaves —
exactly the "literal branch is the final decoder" sites. The Simple branch
needs no yaml.rs change: the landed decoder already consumes `\${`/`\\`.
Bare log STRING is ALWAYS Simple (yaml.rs:1103-1114); `set_header_if_absent`
is `#[serde(skip_deserializing)]` REST-generated (4284-4289) — never
authored, so NOT a protected walk position; its values contain no
walk-inserted escapes because interpolation runs on the authored document
before REST lowering.

### Step containers — the exhaustive AST ownership table (incl. MCP)

Every step list in the route AST is a `Vec<RouteDslStep>` under one of four
keys, each owned by a KNOWN struct (grep `Vec<RouteDslStep>` is exhaustive):

| owner struct (route_ast.rs / mcp.rs) | step-list key |
|---|---|
| RouteDslRoute (214) | `steps` (220) |
| RouteDslOnException (415) | `steps` (432) |
| RouteDslCircuitBreaker (459) | `fallback` (465) |
| LoopFullConfig (549) | `steps` (556) |
| PredicateBlock (1020) | `steps` (1044) |
| ChoiceData (1057) | `otherwise` (1061) |
| DoTryData (1074) | `steps` (1075) |
| CatchClauseData (1085) | `steps` (1095) |
| FinallyData (1101) | `steps` (1103) |
| SplitData (1120) | `steps` (1134) |
| MulticastData (1266) | `steps` (1278) |
| TransactedData (1301) | `steps` (1306) |
| IdempotentConsumerBody (1561) | `steps` (1568) |
| CacheConfig (1626) | `on_miss` (1643) |
| ThrottleData (1820) | `steps` (1827) |
| LoadBalanceData (1844) | `steps` (1850) |
| RouteDslRestOperation (1984) | `steps` (1999) |
| RouteDslMcpTool (mcp.rs:193) | `steps` (mcp.rs:201) |
| RouteDslMcpResource (mcp.rs:493) | `steps` (mcp.rs:501) |

The MCP tool and resource step lists are REAL pipelines: `expand_mcp_into`
(mcp.rs:694-722) lowers each tool/resource into a consumer-shaped
`RouteDslRoute` carrying the effective steps, appended to the parsed
routes — the same gate decodes them. They are reached through an MCP
block's `tools` / `resources` lists (`RouteDslMcp`, mcp.rs:124-133) and
MUST be recognized containers. A step-list KEY NAME alone proves nothing:
`ThrowData` (`throw` step, route_ast.rs:704-720) carries
`code`/`message`/`data` where `data` is an operator object whose keys are
arbitrary — a `steps` key there is diagnostic data (yaml.rs:1190-1207).
Endpoint `parameters` (`ToStep { to, parameters }`, yaml.rs:1039) and the
route-level `parameters` (yaml.rs:788) may likewise carry verb-named keys.

**RouteTemplate materialization is OUT OF SCOPE (explicit exclusion):** the
materializer (`template/materializer.rs:261-283`) resolves parameters,
substitutes them into the template's route bodies (`substitute_strings_in_json`
— typed whole-node substitution, NOT env interpolation), wraps and parses
via `parse_json_to_declarative_with_script_ctx` — this path NEVER runs
`env_interpolation` (no reference in `template/`; env interpolation is a
discovery/load stage, discovery.rs:15-16,644). Materialized bodies
therefore reach the gate UNPROTECTED and keep today's exact semantics; B
governs env/arg-interpolated documents only. Pinned by probe.

### The interpolation walk (env_interpolation.rs)

Scanner `interpolate_string` (258), regex `env_regex` (71-81): group 1 =
`$${env:X}` / `$${arg:X}` escape → emits `${env:X}` (one `$` stripped); group
2 = `$$` → `$`; group 3 = whole bare token (provenance); group 4/5/6 =
namespace / name / `:-default` (`[^}]*`). Namespace dispatch before lookup:
`arg:` consults the argument lookup only (route path fails closed). Lookup
results pass `sanitize_env_value` (93-103), which replaces ONLY
line/paragraph-break chars with space — backslashes and `${` survive
verbatim. Two carriers: the YAML/JSON **tree walk** (`interpolate_value`
434, `interpolate_json_value` 517; scalars with `has_env_token` are
scanned; mapping keys are interpolated and must never be protected) and the
legacy **whole-text splice** (`interpolate_env_with` 120, also the job path
via `interpolate_with_args` 136) — both stay unprotected. Whole-scalar
provenance (`is_whole_scalar_env_token` 411) runs BEFORE substitution —
unaffected by B. Module doc (46-58) documents the rc-luew6 deferral —
rewritten by B. The camel-lint SYNC mirrors ONLY the scanner — untouched.

### Consequence today (the failure classes B removes)

An escape product `${env:X}` compiles (delegate atom) and fails at RUNTIME
with `Language 'env' not found`; substituted-value content `${foo}` (bare
word) fails at COMPILE with `unrecognized token`; substituted-value content
`${header.h}` becomes a LIVE slot (canon scenario "env value equal to a slot
becomes a slot" — superseded by B). The old assertion
`route_escape_yields_simple_slot_in_body`
(`tests/env_escape_regression.rs:143`) pins the OLD raw product — updated by
B to the protected form and the literal wire value.

### Why the marker must be applied at interpolation time

Post-substitution, a scalar's text cannot distinguish authored `${...}`
(live-slot intent) from interpolation-inserted `${...}` (literal intent).
The scanner arms are the ONLY point where intent is known. Rejected
alternatives (unchanged): private-use sentinel swapped at the language seam,
`${'...'}` quoted-slot rewrite, output-only classification, field-blind
conversion everywhere.

## Chosen mechanism: SPAN-AWARE, LITERAL-RUN-SCOPED protection

The unit of protection is the ASSEMBLED scalar, restricted to LITERAL RUNS.
The walk masks authored escapes, runs the scanner with marked insertion
spans, then applies the template decoder's own scan order — slot regions
included — to the assembled result. Invariants:

- **INV-1 (no assembled slots from data):** after protection, no live slot
  exists whose opening `${` lies inside an inserted span or spans an
  inserted boundary in a literal run. Data cannot become or assemble a slot.
- **INV-2 (no new rejections, main-parity seams):** every seam main renders
  literal stays literal; every seam main renders live or failing stays live
  or failing. Protection never turns an accepted route into a rejected one.
  (Interior backslash doubling inside span content is the one declared
  fidelity change — strictly more escaping, never a rejection.)
- **INV-3 (authored escapes intact in literal runs):** authored masked
  `\${` render literal `${`; slot content keeps today's grammar untouched
  (canon), including `\${` and tokens inside slots.
- **Round-trip proof (literal-run span content):** data `a\${b}c` → encode
  → `a\\\${b}c` → decoder → `a\${b}c` ✓.

### camel-dsl (`env_interpolation.rs`) — the protected scalar path

Applied at each PROTECTED scalar with `has_env_token` (others pass through
untouched, byte-identical):

1. **Authored guard:** if the authored scalar contains any of U+E000 (mask
   placeholder PH), U+E001 (span-open SO), U+E002 (span-close SC) → skip
   protection (plain path, today's semantics).
2. **Mask (authored `\${`, decoder-order, LITERAL RUNS ONLY):** one
   left-to-right pass tracking slot regions exactly as the decoder does: in
   a literal run at each cursor — `\\` consumes BOTH backslashes unmasked
   (advance 2); `\${` at the cursor is replaced by PH (advance 3); an
   UNESCAPED `${` ENTERS A SLOT REGION: the cursor jumps past the FIRST `}`
   (inclusive, parser.rs:303 rule) with NOTHING masked inside — slot content
   keeps today's grammar, and the scanner keeps interpolating tokens inside
   slots (main behavior). Back to literal context after the region. `\$`
   pairs not followed by `{` and `\}` pairs are untouched; a `\${` inside a
   `:-default` span is masked and survives INTO the selected default product
   (a mask consumed by scanner selection — a lookup value chosen over a
   masked default — simply ceases to exist).
3. **Marked scan with lookup screening:** arm-1 emits SO + raw `${ns:...}` +
   SC; arm-2 emits SO + `$` + SC; arm-3 emits SO + sanitized value + SC.
   BEFORE emitting a span from LOOKUP-resolved text, the scanner screens it:
   a marker codepoint in the value ABORTS protection for the scalar (plain
   re-run = today's exact output) — data can never inject markers. Authored
   default products MAY carry PH (the surviving mask) and flow through.
4. **Post-pass (the seam rules, slot-region aware):** the marked assembled
   string is flattened into an EVENT STREAM of emitted characters and span
   boundaries — empty spans contribute nothing, adjacent characters are
   classified with their origin ACROSS empty spans. One left-to-right pass
   builds the output; authored events are copied verbatim; `run` = trailing
   `\` count of the output tail; and a SLOT-REGION tracker mirrors the
   decoder on the ASSEMBLED text: an unescaped authored `${` in literal
   context opens a region ending at the first `}` event (inclusive) — a
   raw-emitted `${` under the odd-run rule (below) is ESCAPED by the pending
   authored lone `\` and does NOT open a region. **Spans whose events fall
   inside a slot region are emitted RAW verbatim** — no rule E, no escape
   prefix, no leading-`${` rule (slot content keeps today's grammar; the
   assembled output is byte-identical to main). Only spans in LITERAL runs
   get the protection encoding:
   - **C starts with `${`:** if `run` is ODD → emit `${` verbatim (the
     authored lone `\` serves as the escape — byte-identical to main); if
     EVEN (incl. 0) → emit `\${` (main renders a live slot here — B renders
     the literal, the intended preservation). Then encode C[2..] by rule E.
   - **C ends with `$` AND the next emitted event is a `{` — with
     PROVENANCE:** the escape prefix fires when the boundary is NOT
     both-authored-intent: it fires if the `{` opens an INSERTED span (data
     side, regardless of the `$` origin), and it fires for a `{` authored
     ONLY when the final `$` belongs to a lookup-resolved value span (data
     `$`). A `$$`-product `$` followed by AUTHORED `{` gets NO prefix —
     the canon route-file behavior (`$${header.h}` → `$` plus the LIVE
     slot; `$$$${header.h}` renders `$` + slot) is preserved byte-for-byte.
     The inserted `\` is consumed by the resulting `\${` escape, so the
     value's `$` still renders — no data loss.
   - **Rule E (literal-run span interiors):** INTERIOR `\` (any backslash
     outside the span's trailing run) → `\\`; `${` → `\${`; everything else
     verbatim. **The TRAILING `\`-run of C is emitted RAW (undoubled)** —
     the main-parity seam rule: a value ending in `\` beside an authored
     `${...}` keeps main's exact outcome (odd run escapes the authored slot
     to literal — `SLASH`=`\` beside `${unknown}` stays literal and the
     route keeps compiling; beside `${header.h}` the header is NOT read; an
     even run keeps today's live-slot behavior). Interior doubling is the
     declared data-fidelity change (strictly more escaping, never a new
     rejection) and is self-consistent for interior seams (every escaped
     `${` carries one added `\` on an even doubled run → odd total → escape
     available).
   - After a span, `run` = trailing-`\` count of the emitted output.
5. **Restore:** every PH surviving anywhere in the output (authored literal
   positions, or inside emitted content via a selected default) is replaced
   by `\${`. Safety: the authored guard ensures authored text contributed
   none initially; the scanner-side screen ensures lookup data contributed
   none — every PH is a mask the walk itself inserted.
6. **Length guard:** if the protected output exceeds `MAX_SOURCE_BYTES`
   (16 KiB — a crate-private const in camel-dsl pinned by comment and test
   to Simple's `check_source_len`), re-run that scalar plainly: today's raw
   semantics instead of a NEW over-length rejection.

Worked cases (all verified against the decoder scan):

- `$${env:NAME}` whole scalar: span starts `${`, run 0 → `\${env:NAME}` →
  not whole-slot → literal `${env:NAME}` ✓ (proof 1).
- `\$${env:NAME}`: span starts `${`, run 1 ODD → raw `${env:NAME}` →
  assembled `\${env:NAME}` → literal — byte-identical to main ✓.
- `$$${env:NAME}` with NAME=`{header.h}`: arm-2 span `$` followed by an
  INSERTED `{` → prefix fires → `\` + `$` + `{header.h}` → `\${header.h}`
  literal — main rendered a LIVE slot; B hardens ✓.
- `$${header.h}` (authored slot after `$$`): arm-2 `$` followed by AUTHORED
  `{` → NO prefix (both-authored-intent) → assembled `$${header.h}` → `$` +
  LIVE slot → body `$` + header value — canon preserved ✓ (round-3
  Important, fixed).
- `$$${env:EMPTY}${env:N}` with EMPTY=`''`, N=`{header.h}`: the empty span
  is skipped in event classification; the arm-2 `$` sees the NEXT emitted
  char `{` (inserted) → prefix → literal ✓.
- `${env:SLASH}${unknown}` with SLASH=`\`: trailing run RAW → assembled
  `\${unknown}` → literal, route keeps compiling ✓; with `${header.h}` the
  header is NOT read ✓ (main-parity, both pins).
- `${env:A}{x}` with A=`y$`: data-`$` + authored `{` → prefix fires →
  `y\${x}` → wire `y${x}` literal — main assembled a live slot; B hardens ✓.
- `'${"${env:VALUE}"}'` with VALUE=`a\"b`: the token is inside the authored
  slot region → span emitted RAW → assembled `${"a\"b"}` → compiles like
  main ✓ (round-3 Critical probe 1, fixed).
- `'${"a\${env:VALUE}b"}'` with VALUE=`n`: the authored `\${` is INSIDE the
  slot region → NOT masked → the scanner interpolates `n` → assembled
  `${"a\nb"}` → compiles like main ✓ (round-3 Critical probe 2, fixed).
- `${env:NAME:-C:\}` unset: trailing run RAW → `C:\` → wire single `\` ✓
  (proof 4).
- NAME=`C:\tmp` via `p=${env:NAME}`: interior `\` doubled → `p=C:\\tmp` →
  literal branch decodes → `p=C:\tmp` ✓ (proof 3).
- NAME=`a\${b}c`: `a\\\${b}c` → decoder → `a\${b}c` ✓ (round-trip).
- `${env:N:-\${header.h}}` with N=`${header.h}` (lookup selected): the
  masked default is discarded — no fallback; the selected value is
  protected literal ✓. With N unset: the default product carries PH →
  restored → `\${header.h}` → literal, byte-identical to main ✓.
- Prefix join: authored `\${env:NAME}` with NAME=`${header.h}`: masked (in
  a literal run), no spans → restore → literal `${env:NAME}`, value never
  read ✓ (proof 5).
- PH immediately before a span (`\${${env:X}`, X=`${header.h}`): PH resets
  run to 0 → span emitted `\${...}` → restored → literal `${${header.h}`
  where main assembled a live slot ✓.

### Protected positions — gate-exact state machine (v4)

Threaded through `interpolate_value` and `interpolate_json_value`
(identically). State ∈ {Off, Protected, VerbBody, VerbValue, VerbLog,
VerbLogMessage}, plus per-mapping `step_scope: bool` and a container
discriminator. **A step-list key triggers step scoping ONLY when the
mapping containing it was ENTERED as a recognized step container** — the
exhaustive owner table above, INCLUDING the MCP tool/resource step lists
(entered via an MCP block's `tools` / `resources` lists). Container entry
is recognized by (parent-context, key) transitions along AST fields:
`routes` → route objects; `on_exceptions`; `circuit_breaker`; `when` (in a
choice); `choice` → ChoiceData; `do_try`; `catch`; `finally`; `loop`;
`split`; `multicast`; `transacted`; `throttle`; `load_balance`;
`idempotent_consumer`; `cache`; REST-operation containers; MCP blocks →
`tools` / `resources` lists; and the step-list keys themselves inside their
owners. EVERY OTHER descent — `throw` and its `data` object, endpoint
`parameters`, route-level `parameters`, value-source config objects,
predicate selector fields — sets container = Other, where a steps-family
key is DATA and never step-scopes.

- Off (default). Inside a RECOGNIZED container, a step-list key makes each
  element mapping step-scoped (its DIRECT keys are verb-name candidates);
  step scope is per-mapping and cleared on every non-verb-state descent.
- step_scope AND key `set_body` / `transform`: STRING child → Protected;
  SEQUENCE child → Protected (bare literal arrays are Literal-branch
  bodies); MAPPING child → VerbBody.
- step_scope AND key `set_header` / `set_property`: MAPPING child →
  VerbValue; other shapes → Off.
- step_scope AND key `log`: STRING child → Protected (bare log is always
  Simple); MAPPING child → VerbLog.
- VerbBody: key `value` → Protected; every other key → Off.
- VerbValue: key `value` → Protected; every other key → Off.
- VerbLog: key `message` → VerbLogMessage; every other key (`level`, ...) →
  Off.
- VerbLogMessage: STRING child → Protected; MAPPING child: key `value` →
  Protected; the selector keys `source_file`, `simple`, `source`,
  `language`, `rhai`, `js`, `jsonpath`, `xpath`, `minijinja` → Off.
- Protected: sticky — every string in the subtree is protected; nested
  maps/arrays keep it without further key checks.
- UNPROTECTED everywhere (byte-identical): destination URIs (`to`/`from`) +
  their `parameters` maps, the route-level `parameters` map, route ids,
  `key`/`name`, `level`, all selector fields, `throw.data` and every other
  data field, and every non-value field. ROUTE-TEMPLATE MATERIALIZATION is
  excluded at the path level (no env walk on that path — today's semantics).
- This table matches the gate decoder field for field (the glossary's three
  decoder classes: the shared bare top-level string gate, nested literal
  leaves, and the always-Simple bare log string).

**Semantic decision (value-carried tokens):** ALL `${...}` content inserted
by a substitution into a LITERAL RUN is escaped, including shapes that
today form live slots. This supersedes canon scenario "env value equal to a
slot becomes a slot" — header preserved with a supersession note.
Config-driven slot injection via env values is retired; dynamic
destinations keep `routing_slip`/`recipient_list`. **Compat notes (post-A
accurate):** authored `\${slot}` renders literally since A — B never breaks
it (and never masks inside slots). An authored lone backslash before an
escape product or a substituted value keeps today's exact rendering.
Authored `\\` in a gated top-level literal value-source string now decodes
to one `\` (literal-branch compat break, recorded in the lvb delta).

**Legacy paths pass unprotected:** `interpolate_env_with`, the JSON repair
splice, and `interpolate_with_args` keep today's byte-identical semantics
(bd follow-up owns extending protection there). ROUTE-TEMPLATE
MATERIALIZATION keeps today's semantics (explicit exclusion above). Module
doc section "Route-surface `${}` gate" is rewritten.

### camel-dsl (`yaml.rs`) — the literal branch decodes

`bare_string_value_source`'s literal arm decodes the two template escapes
wherever the literal is the final decoder: a top-level string WITHOUT `${`
(incl. a backslash-only substituted value), and nested object/array literal
string leaves recursively (both escapes), including bare ARRAY bodies under
set_body/transform. Non-string leaves are untouched. A top-level string
containing `\${` takes the Simple branch, where the LANDED decoder consumes
the escape — no yaml.rs change there.

### Typed-probe / provenance interplay (verified safe)

The whole-scalar provenance check runs BEFORE substitution on the authored
scalar — unaffected. Clean-integer/boolean values never contain `${` or `\`,
so typed-probe candidates and coercion subsets are unaffected.

## Spec disposition

Rebased onto the CURRENT canon (`openspec/specs/` at `0f768fabf`); every
existing scenario header of the CURRENT canon is preserved verbatim; only
the two superseded scenarios' THEN blocks change (headers kept,
supersession notes added).

- `specs/dsl/spec.md` — ADD requirement "Route-value positions preserve
  substituted literal `${...}`" (31 scenarios: the wire proofs; assembled-
  seam regressions incl. the empty-span case and the canon `$${header.h}`
  live pin; slot-content probes (substitution inside a quoted slot compiles
  like main, authored `\${` inside a slot keeps interpolating); trailing-
  `\` main-parity pins (unknown-atom + valid-header); default-with-
  trailing-backslash; trailing-`$` hardening; set_header/log/selector/
  endpoint-parameter/throw-data differentials (YAML + JSON); MCP tool path
  protected (YAML + JSON); route-template materialization exclusion pin;
  bare array; URIs; authored unknown slot; nested literal decode; log
  positions; length guard; splice/job legacy).
- `specs/language-value-boundary/spec.md` — MODIFIED ×4:
  1. "Simple template expressions preserve literal text" — adds the linkage
     sentence (decoder = exact inverse of the env-walk's encoder for span
     content in literal runs). All 17 scenarios verbatim.
  2. "Simple expressions treat whole literals as raw text" — the closing
     provenance sentence names the walk-inserted path. All 3 scenarios
     verbatim (incl. the route-file `$$` → `$` + live-slot canon B keeps).
  3. "Bare top-level string value sources interpolate consistently" — the
     interpolation-inserted exception (length-guard caveat) and the
     literal-branch decodes. All 8 scenarios verbatim.
  4. "Environment and job-argument substitutions are trusted" — the deferral
     replaced by the protection behavior; 2 scenarios superseded with
     preserved headers and supersession notes; the other two verbatim.

`skip_specs` is NOT used: the canon requirements govern this behavior.

## Docs disposition

- `docs/src/configuration/env-interpolation.md`: the escape/behavior table
  and the route-value interaction section now state the landed behavior
  (escapes and substituted `${...}` stay literal in route value positions;
  slot content keeps today's grammar; RouteTemplate materialization and the
  legacy splice/job paths keep today's semantics).
- `docs/src/yaml-dsl/step-verbs/basic.md`: §"Value sources and `${}`
  interpolation" — minimal update to the same effect.
- `docs/src/languages/simple.md` (A's escape table) needs NO further change.

## Test design (probe-pinned seams; all seven ruling-773 proofs)

- **camel-dsl unit tests** (`env_interpolation.rs` tests + new
  `tests/literal_placeholder_preserve.rs` integration):
  - Proof 1 (wire): `set_body: '$${env:NAME}'` — discover through
    `discover_routes_with_threshold_security_and_env`, evaluate the lowered
    `ValueSourceDef` with `SimpleLanguage::create_expression`, assert body
    text `${env:NAME}`.
  - Proof 2: env value `x${foo}y` through `${env:NAME}` stays literal.
  - Proof 3: `NAME=C:\tmp` wire has a single `\`.
  - Proof 4: `${env:NAME:-C:\}` resolves to `C:\`.
  - Proof 5: prefix join pins — authored `'\${env:NAME}'` beside a
    slot-shaped value renders literal; `'\$${env:NAME}'` byte-identical to
    main; `'$$${env:NAME}'` with NAME=`{header.h}` literal, no slot;
    `'$$${env:EMPTY}${env:N}'` with EMPTY=`''` N=`{header.h}` literal, no
    slot; SLASH=`\` beside `${unknown}` keeps compiling (wire literal) and
    beside `${header.h}` (value `x\`) the header is NOT read; canon
    `'$${header.h}'` → body `$B` (live slot preserved).
  - Proof 6 (differential): unprotected selectors/URIs/ids byte-identical —
    `source_file`, `simple`, `rhai`, header `key`, log `level`, log message
    expression selectors, endpoint parameters named `set_body`, `throw.data`
    diagnostic `steps`, `to:` URIs, route ids (table test, YAML + JSON).
  - Proof 7 (fixtures): every YAML fixture single-quoted and parses.
  - Slot-content probes through expression creation: `'${"${env:VALUE}"}'`
    with VALUE=`a\"b` compiles (quoted slot content untouched);
    `'${"a\${env:VALUE}b"}'` with VALUE=`n` compiles (authored `\${` inside
    a slot keeps interpolating).
  - Path pins: MCP tool path `set_body: '$${env:NAME}'` protected literal
    (YAML + JSON); route-template materialized body keeps today's semantics
    (exclusion pin).
  - Walk pins: positions per table (incl. MCP tool/resource subtrees);
    `\\${env:X}` pair NOT masked; `\$5` untouched; round-trip `a\${b}c`;
    trailing-`\` raw-run main-parity; trailing-`$` + `{` hardening;
    masked-default selection (no fallback) and restore via the product;
    lookup value containing a marker aborts to raw; length-guard skip;
    JSON twin parity; splice/job-path byte-identical; trim-boundary parity.
  - Gate pins (yaml.rs): nested object literal `{msg: '$${env:X}'}` decodes;
    authored `\\` in a literal decodes (compat break pinned).
  - Semantic-change guard: `Hello ${env:NAME}` with `NAME=${header.h}`
    renders the literal `Hello ${header.h}` (supersedes the canon scenario
    deliberately).
  - Authored unknown slot: `set_body: "x${foo}y"` still fails at expression
    creation (`unrecognized token`).
  - Update `route_escape_yields_simple_slot_in_body`
    (`tests/env_escape_regression.rs:143`) to the protected product and the
    literal wire value.
- **camel-language-simple**: NO code change; its lane stays green as the
  regression witness for the decoder B leans on.

## Known limitations (documented, out of scope)

- Job path (`camel-cli/src/commands/job/document.rs`, whole-text splice):
  escape products keep today's `lang:` slot failure → bd follow-up
  (discovered-from rc-luew6, blocked on B).
- RouteTemplate materialization (`template/materializer.rs`): no env walk on
  that path — materialized bodies keep today's gate semantics (explicit
  exclusion, pinned).
- Cache `key` and `throw.message` keep today's WALK semantics; the landed
  template grammar still applies to their authored Simple sources.
- Predicate sources keep today's semantics (no template-mode escape in
  predicate mode — A's canon pins this).
- Authored `\\` in a gated top-level literal value-source string now
  decodes to one `\` (compat break, recorded in the lvb delta).
- Authored-`$$`+authored-`{` assembly keeps today's live-slot behavior
  (operator intent, canon).
- Interior backslash runs of a substituted value render verbatim (data
  fidelity) where main's decoder collapses `\\` → `\` — a declared change,
  strictly more escaping, never a new rejection.
