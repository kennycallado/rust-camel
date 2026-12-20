# Design: dsl-step-inner-diagnostics

## Approach (v2 — narrowed per e_opus ruling 2026-12-20)

**Post-rejection diagnostic pass; the untagged derives stay authoritative.**
`RouteDslStep` and the ten payload enums keep `#[derive(Deserialize)]` +
`#[serde(untagged)]` exactly as today — they remain the sole acceptance
authority, so acceptance is byte-identical by construction (a guardrail test
pins ZERO diff to those derives). When the typed parse fails with the opaque
untagged error, the logging seams call a shared diagnostic helper in
`route_ast.rs` that re-reads the raw document, walks step-array positions,
and — only under the v1 rules below — appends a fixed-form, value-free cause
to the ENTIRE original message (canonical prefix and `at line X column Y`
location never truncated). In every other case the original message stands
verbatim.

1. **Provenance is an explicit seam parameter.** New crate-private enum
   `KeyProvenance { SourceAuthored, Substituted }` — a RENDERING policy for
   the suffix, unrelated to the scalar-path `ProvenancePath` of env repair.
   The full seam table below (## Hook points) decides the value: the
   direct uninterpolated string parsers and file loaders pass
   `SourceAuthored`; interpolated loaders, env paths, discovery, and
   template materialization pass `Substituted`. A `Substituted` cause is
   NAME-FREE and PATHLESS: the step kind from the fixed tag table
   (`script`) and the shape category (unknown-field / missing-field /
   invalid-type / duplicate-field) — it NEVER emits input-derived keys and
   never emits a positional path, so substituted secrets cannot reach any
   sink. A `SourceAuthored` cause MAY additionally name the field
   (escaped, bounded ≤64 chars, identifier-like), since the plain paths
   carry no interpolation. Rendering is fixed-form only — serde/Noyalib
   error text is NEVER copied (both replay grammars are recognized:
   Noyalib `unknown field: name`, serde ``unknown field `name` ``) and no
   `expected …` lists are echoed; invalid-type renders only a type
   descriptor plus an expected name from a fixed primitive set
   (number/string/boolean/object/sequence), else the expected clause is
   dropped. (Implementation note, Task-1.1 review: the governing closed set
   is the tasks.md renderer set — the real Noyalib labels mapping /
   unsigned integer / etc. — superseding this older primitive list;
   closed-set-only rendering holds either way, so no leak risk.) Payload
   VALUES (strings, numbers, booleans, chars) never render
   under either provenance.

2. **No nested attribution in v1.** The walker walks the FULL typed
   inventory of step-array positions (below) to DETECT nesting, but a
   failing position inside ANY nested step array (anything below top-level
   `routes[].steps[i]`) BLOCKS the suffix — the original message stands
   verbatim. Only failures at top-level `routes[].steps[i]` get a cause
   (the parent of a top-level step is the step itself; no child attribution
   is needed). Structural child attribution across nested paths is the
   follow-up bd `rc-krkst` (discovered-from: rc-tyv0r). Walked positions
   (19 typed wire paths over 17 distinct fields, each mapped to its
   route_ast.rs field and pinned by an inventory test): route-level
   `RouteDslRoute.steps` (:220), `RouteDslOnException.steps` (:432),
   `RouteDslCircuitBreaker.fallback` (:465), `RouteDslRestOperation.steps`
   (:1999) — note these route-level positions other than `routes[].steps`
   are TOP-LEVEL document positions but NOT `route.steps[i]`, so under the
   v1 rule a failure detected there is OUTSIDE the augmented surface: they
   are detection-only in v1 and BLOCK the suffix when failing; in-step
   nested positions: `LoopFullConfig.steps` (:556, renamed key `loop`),
   `FilterStep.filter` → `PredicateBlock.steps` (:1013-1044 — blocker-3
   correction: filter DOES carry a step array through PredicateBlock),
   `ChoiceData.when[]` → `PredicateBlock.steps` (:1044-1059) and
   `aggregate.completion_predicate` → `Option<PredicateBlock>` (:1225) —
   the shared `PredicateBlock` is why 17 fields yield 19 typed paths —
   `ChoiceData.otherwise` (:1061), `DoTryData.steps` (:1075),
   `CatchClauseData.steps` (:1095), `FinallyData.steps` (:1103),
   `SplitData.steps` (:1134), `MulticastData.steps` (:1278),
   `TransactedData.steps` (:1306), `IdempotentConsumerBody.steps` (:1568),
   `CacheConfig.on_miss` (:1643), `ThrottleData.steps` (:1827),
   `LoadBalanceData.steps` (:1850). `stream_cache`, `resequence` and
   `scatter_gather` have no step arrays (verified :1407-1426, :3129-3179,
   :1379-1390). The tag table is diagnostic-only: **46 authorable variants
   and 3 `skip_deserializing` arms** (pinned counts — SetHeaderIfAbsent,
   ContentNegotiation, ResponseMarshal); each authorable variant's unique
   required wire key enters the table (the `Loop` variant's key is the
   renamed `loop`; `set_header`/`marshal` also appear on inert skip arms
   which are excluded). Coverage, variant/arm counts, per-key uniqueness,
   skip-arm exclusion, and the position inventory are test-pinned — a
   hand-written table is not compiler-exhaustive.

3. **Lossy replay blocks.** The suffix is BLOCKED whenever (a) the raw
   duplicate-key scan finds a duplicate mapping key ANYWHERE — the check
   is FAIL-CLOSED in both formats: any duplicate detected, OR any node the
   scan cannot fully classify, counts as lossy and blocks (scan
   uncertainty MUST block — the existing JSON helper's
   `unwrap_or(false)` semantics, json.rs:218-222, is fail-open and is
   replaced by the fail-closed classification; the YAML side runs the
   equivalent classification over the parsed document with the same
   uncertainty-blocks rule), or (b) the replay classifies every walked
   position as PASS without deserialization-equivalent evidence (the
   authoritative rejection came from something replay cannot see —
   positional seq→struct and similar Content-only classes). Pinned
   fixture: a duplicate-key step followed by a malformed `script` step →
   verbatim original.

4. **Top-level attribution rule (v1).** Classification operates on a
   COMPLETE depth-bounded scan of the document — every step-array position
   AND every container (including the positional-sequence route/step forms
   JSON accepts) is either classified or counted UNVERIFIABLE; no early
   exit. A cause is appended ONLY when: exactly one top-level
   `routes[].steps[i]` position is classified RENDERABLE-FAIL (unique known
   tag, replay errored); EVERY other step-array position or container
   anywhere in the document — top-level or nested, mapping or positional —
   is RENDERABLE-PASS **with deserialization-equivalent evidence**, defined
   as follows. The CANDIDATE is the wrapper struct and its payload as ONE
   unit (the candidate replay covers the whole step mapping; wrapper and
   payload are never replayed separately, and nested step arrays inside
   the candidate are still checked separately under rule 2). For every
   OTHER position and the document shell, the evidence is a same-format
   `RouteDslRoutes` deserialize of the document after replacing ONLY the
   candidate step with a known-valid step, WITHOUT normalizing anything
   else; that replay must fully succeed, and it must be provably lossless
   — if losslessness cannot be proven, BLOCK. Mapping shape alone proves
   nothing; an unproven or lossy PASS blocks. Every UNVERIFIABLE position
   or container (including non-`steps` ones like `circuit_breaker.fallback`)
   BLOCKS; no nested-array position is failing (rule 2); and no lossy
   class fired (rule 3). Ancestor PASS is defined independently of the
   candidate: the enclosing containers are classified by the
   candidate-replaced document replay, never inherited from the
   candidate's own failed result. The appended text is
   ` — step key \`script\` rejected: <cause>` with the cause rendered per
   the provenance rules in (1), with these LITERAL expected suffixes
   pinned per provenance mode: SourceAuthored —
   ` — step key \`script\` rejected: unknown field \`lang\``;
   Substituted — ` — step key \`script\` rejected: unknown field`
   (name-free, pathless). Pinned fixtures: mixed positional/mapping routes
   (a positional first route must BLOCK, not let the walker blame a later
   mapping route), a non-renderable `circuit_breaker.fallback` step
   followed by a malformed main step (BLOCKED), a bad `script` in route 0
   followed by a second route whose known boolean field carries a wrong
   type (`sequential: "not-a-bool"` — the route-shell replay fails on a
   non-step field → NO suffix; `sequential` is a known `bool` field,
   route_ast.rs:214-226), malformed script plus a
   VALID sibling step (`{to: "mock:out"}` — route shell and `ToStep` pass
   independently, attainable in both formats → cause appended), and the
   lossy duplicate-key case (BLOCKED). A candidate step that itself carries
   any non-empty nested step container (`filter.steps`, `choice.when[].steps`,
   `otherwise.steps`, split/loop steps) has NO independent
   deserialization-equivalent evidence in v1 → BLOCKED (original error, no
   suffix); nested attribution is owned by rc-krkst. Suffix presence is
   scoped to ELIGIBLE final errors: on every eligible final return and its
   applicable YAML parse log, the literal name-free pathless diagnostic must
   be PRESENT (proving the hook ran — absence alone could pass with the hook
   never invoked) AND the sentinels absent; BLOCKED cases carry NO suffix
   and keep the original error byte-identical; quiet/probe paths return the
   exact original errors.

**Hook points (explicit seam list).** YAML logging seam: the
`DeserializeStageError::FromStr` branch of `parse_yaml_to_declarative_inner`
(yaml.rs:190-195; the helper runs before the `error!` log so log and
returned error carry the same augmentation) — reachable only from the
logging paths; the YAML quiet twin (`parse_yaml_for_probe`) maps stage
errors itself and bypasses naturally.
- **`SourceAuthored` (direct, uninterpolated):** `parse_yaml`,
  `parse_yaml_to_declarative`, `parse_yaml_with_threshold(_and_security)`,
  `parse_yaml_to_canonical` (yaml.rs:383-398), `parse_json`,
  `parse_json_to_declarative`, `parse_json_with_threshold(_and_security)`,
  `parse_json_to_canonical` (json.rs:521-532) — both canonical string
  parsers DO deserialize `RouteDslStep` and are wired as SourceAuthored —
  and `load_json_from_file` (json.rs:548-563, no interpolation).
- **`Substituted` (interpolated or machine-assembled):** `load_from_file`
  AND `load_from_file_with_env` (yaml.rs:2843-2873 — both enter
  interpolation even when the lookup returns None),
  `parse_routes_with_env` (yaml.rs:2959-2972 — its logging replay routes
  through a provenance-aware internal seam instead of raw
  `parse_yaml(&text)`, and the SAVED first error is augmented),
  `parse_json_routes_with_env` (json.rs:487-517 — ONLY the saved
  deserialization-stage `first_error` is augmented on the `Ok(None)`
  repair-failure path), YAML discovery (the logging replay whose error
  becomes `DiscoveryError::Yaml`, discovery.rs:931-942), JSON discovery
  (discovery.rs:996-1037 — saved first error on failure), and materialized
  template bodies (template/materializer.rs:283).
- **EXCLUDED / n/a:** speculative probe parses (quiet paths — message
  UNCHANGED there), REST extractor paths (yaml.rs:209-232), JSON template
  readers (template/json.rs:14-30), and `parse_canonical_json`
  (canonical.rs:6-14 — the separate canonical-contract parser never
  deserializes `RouteDslStep`, n/a).

**No-leak scope.** The guarantee covers the NEW appended suffix and the
in-crate call chains this change wires. Pre-existing error paths may
already echo keys (e.g. the transacted pre-scan, route_ast.rs:1343-1345);
remediation of those is out of scope.

**Q2 test-stage corrections.** `lang` is an UNKNOWN field, not a missing
one — `ScriptData` defaults every field (:1793-1806), and a
`source`-without-`language` case fails during LOWERING (yaml.rs:1313-1330),
not deserialization: that lowering message is pinned UNCHANGED by this
change. The matrix uses: `script: {lang: rhai}` (unknown-field cause),
`script: [{}]` (invalid list → shape category), and a required field in
another step (e.g. `throttle:` missing `max_requests` → missing-field
cause); the attainable positive pairs `script: {lang: rhai}` with a
sibling `{to: "mock:out"}` (route shell and `ToStep` pass independently,
route_ast.rs:214-220, 676-684, 1790-1806). Assertions are EXACT: the
literal expected suffix for each provenance mode (rule 4), the exact
unchanged probe-path errors, and sentinel absence (string, 16-digit
numeric, env-substituted key) in each Substituted return AND the captured
YAML log. The materialization disclosure fixture plants an
ALREADY-SUBSTITUTED key in the template body — the materializer
substitutes VALUES, not keys (template/materializer.rs:113-129) — and
asserts the sentinel reaches neither the materialization error nor any
log.

**Glossary note.** `KeyProvenance` is a RENDERING policy for the new
diagnostic suffix. It is unrelated to the existing scalar-path
`ProvenancePath` used by env repair (crates/camel-dsl/CONTEXT.md:111-135),
which deliberately excludes mapping keys.

**Acceptance invariant guardrail (Q2).** Zero diff to
`#[derive(Deserialize)]` / `#[serde(untagged)]` in route_ast.rs (snapshot
test on the derive attributes). Table test: a corpus's accept/reject set is
identical before and after — including duplicate JSON keys, positional
seq→struct steps, `LoopData` untagged payloads, and the quiet twin path.
No new dependencies; the `KeyProvenance` enum is crate-private; only
camel-dsl changes.

## Probe record (worktree @ d22fefe6f, `parse_yaml` seam)

| Input | Today's message |
|---|---|
| `script: {lang: rhai, source: "1"}` | `YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep at line 5 column 7` |
| `script: 42` / `set_header: 42` | same opaque message |
| `throttle: {max_requests: "x", period_secs: 1}` | same opaque |
| scalar step `- 42` | same opaque |
| authored `response_marshal:` (skip arm) | same opaque |
| `delay: {delay_ms: "x"}` (`DelayBody`) | same opaque |
| `loop: {counts: 3}` (`LoopData`) | same opaque |
| unknown key `- step_typo: {x: 1}` | same opaque |
| JSON `{"script":{"lang":"rhai"}}` | `JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 79` |
| `set_body: {nope: 1}` | already named by yaml.rs:2517 pre-scan |
| `transacted:` unknown key | already named by route_ast.rs:1327 pre-scan |

Sibling role audit: all ten payload enums are scalar-shorthand-or-config
unions nested INSIDE step structs; their inner errors currently vanish behind
the outer `RouteDslStep` wrapper. Specialized pre-scans stay as-is.

## Blessing history (audit trail)

- **Round 1 REJECTED** (hash f6123a59…): replay-first hand-written
  `Deserialize` flips acceptance — serde's private `Content` retains
  duplicate map entries (JSON `{"to":"a","to":"b"}` REJECTED by the derive,
  accepted last-wins by a Value replay) and supports positional seq→struct
  (`["direct:b"]` ACCEPTED by the derive, rejected by a Noyalib Value
  replay). Redesigned to the post-rejection pass.
- **Round 2 APPROVED-WITH-FIXES** (hash b4a102d4…): fixes applied —
  diagnostic-only tag table (pinned counts/uniqueness/skip-arm exclusion),
  value redaction, bare-attr/build gates, hook coverage.
- **Round 3 APPROVED-WITH-FIXES** (hash a1b878d4…): fixes applied — JSON
  quiet-path placement, exact typed inventory, UNVERIFIABLE-blocker
  attribution, key-provenance gating, sentinel pins.
- **Round 4 REJECTED (cap reached)** (hash 935ab8c6…): 4 blockers — key
  provenance must hold through actual call chains; JSON hook was inside the
  shared inner fn; `filter.steps` missing from inventory; nested attribution
  not provable by text-reference + lossy replay must block.
- **e_opus ruling 2026-12-20:** narrow in-place (this v2): explicit
  `KeyProvenance` parameter (blocker 1 closed by construction), NO nested
  attribution in v1 (blocker-4 attribution half → follow-up bd rc-krkst;
  blocker-3 inventory kept for detection), lossy replay blocks (blocker 4
  second half), explicit non-probe JSON adapter (blocker 2). Fresh spec
  gate with a fresh 3-round budget (741/758 pattern).
- **Fresh gate round 1 APPROVED-WITH-FIXES** (hash b5d04c36…): fixes
  applied — (1) complete depth-bounded scan with unverifiable CONTAINERS
  blocking (positional JSON routes can't be skipped to blame a later
  mapping route; dup-scan ordering pinned; mixed positional/mapping +
  fallback-then-main fixtures), (2) explicit seam list (SourceAuthored /
  Substituted / excluded; YAML env replay through a provenance-aware
  internal seam; JSON env/discovery saved deserialization-stage error on
  Ok(None); materializer.rs:283 wired; no-leak scope = new suffix +
  in-crate chains), (3) test-stage corrections (`lang` = unknown not
  missing; lowering-fail case pinned unchanged; exact suffix + numeric
  path assertions; one-bad-one-good positive case).
- **Fresh gate round 2 (re-bless 1) APPROVED-WITH-FIXES** (hash
  5b03b779…): fixes applied — (1) seam table corrected: `load_from_file`
  AND `load_from_file_with_env` are Substituted (both interpolate even
  with empty lookup, yaml.rs:2843-2873); `parse_*_to_declarative` and
  `parse_*_to_canonical` listed SourceAuthored; only `parse_canonical_json`
  n/a; (2) container PASS requires deserialization-equivalent evidence;
  ancestor PASS independent of candidate; fail-closed YAML duplicate
  check named; route-0-script + route-1-residue fixture pinned (no
  suffix); (3) attainable positive pinned both formats; literal
  per-provenance suffixes; already-substituted materialization key
  fixture; KeyProvenance glossary note.
- **Fresh gate round 3 (re-bless 2) APPROVED-WITH-FIXES** (hash
  c9b7f6de…): fixes applied — (1) `load_json_from_file` added as
  SourceAuthored; proposal seam wording aligned to the full table;
  (2) candidate = wrapper+payload as ONE unit; ancestor evidence =
  same-format `RouteDslRoutes` deserialize of the candidate-replaced
  document (only the candidate step swapped for a known-valid step, rest
  unnormalized), block when losslessness unprovable; duplicate-scan
  uncertainty MUST block (fail-closed, replacing the JSON
  `unwrap_or(false)` fail-open); (3) `sequential` corrected to a known
  bool field — fixture is `sequential: "not-a-bool"` (wrong type on a
  non-step field); Substituted final errors must carry the literal
  name-free suffix (hook-ran proof) AND sentinel absence; numeric-path
  requirements removed — Substituted cause is name-free AND pathless.
- **Fresh gate round 4 (re-bless 3, FINAL) REJECTED** (hash 8ad1647b…,
  cap reached — gate stopped, parked): 2 remaining blockers — (1)
  replacement evidence must be limited to positions OUTSIDE the candidate;
  the candidate's OWN nested positions (e.g. `filter.steps` under a
  candidate filter step that also has an unknown field — the wrapper replay
  can stop at the unknown field while the replacement replay never sees
  `filter.steps`, route_ast.rs:1013-1044) require independent,
  deserialization-equivalent evidence, else BLOCK; (2) suffix-presence
  assertions scoped to ELIGIBLE final errors only — the matrix includes
  BLOCKED and unchanged cases, so: exact name-free pathless suffix +
  sentinel absence on eligible final returns and applicable YAML logs, NO
  suffix on blocked cases, exact original errors on quiet/probe paths.
  Verified in round 4: seam table/proposal agree (load_json_from_file
  SourceAuthored), KeyProvenance = rendering policy, dup-scan uncertainty
  blocks both formats, sequential fixture correct, no numeric-path
  residue, validate valid.

## Plan gate (STAGE 2) — REJECTED at cap, parked

The e_opus-ruled STAGE 2 flow (openspec-task-authoring → tasks.md → r_glm
review → e_gpt plan bless, fresh budget) ran to its cap:

- **r_glm review round 1: FINDINGS** (3 Important: variant counts are
  49/3/46 not 46/43; discovery.rs missing from Files; quiet-path tests
  unreachable from tests/ → moved to `#[cfg(test)]` mods in yaml.rs/json.rs;
  3 minor) — all applied.
- **r_glm round 2: CLEAN.**
- **Plan bless round 1 APPROVED-WITH-FIXES** (hash 41f29a45…): 5 fixes
  applied (raw-span splice + native from_str replacement evidence; exhaustive
  type-label renderer + typed replay dispatch + no premature clippy gate;
  parser-owned typed-stage guards + exact replay inputs; single-failure
  sentinel fixtures + script:42 restored; containment: pins non-editable +
  six-file allowlist + cargo check).
- **Plan bless round 2 APPROVED-WITH-FIXES** (hash a598a0dd…): 5 fixes
  applied (decoded-KEY dup fixture, merge-key/tag/budget fail-closed,
  byte-span tracking, replay_step_tag reconciled, Noyalib error forms,
  owned Value twins, pipeline test moved, parser-owned-prefix guard +
  pre-scan counterexample pin, 3 fixtures per sink, impl-start containment).
- **Plan bless round 3 (FINAL) REJECTED** (hash b41fe5f1…): cap reached.
  5 remaining items — see the park report. All are mechanical; the
  mechanism itself survived every round unchanged.
  replacement evidence must be limited to positions OUTSIDE the candidate;
  the candidate's OWN nested positions (e.g. `filter.steps` under a
  candidate filter step that also has an unknown field — the wrapper replay
  can stop at the unknown field while the replacement replay never sees
  `filter.steps`, route_ast.rs:1013-1044) require independent,
  deserialization-equivalent evidence, else BLOCK; (2) suffix-presence
  assertions scoped to ELIGIBLE final errors only — the matrix includes
  BLOCKED and unchanged cases, so: exact name-free pathless suffix +
  sentinel absence on eligible final returns and applicable YAML logs, NO
  suffix on blocked cases, exact original errors on quiet/probe paths.
  Verified in round 4: seam table/proposal agree (load_json_from_file
  SourceAuthored), KeyProvenance = rendering policy, dup-scan uncertainty
  blocks both formats, sequential fixture correct, no numeric-path
  residue, validate valid.

## Affected crates

- camel-dsl: `route_ast.rs` (diagnostic helper: `KeyProvenance`, tag table,
  walker, replay classifier, fixed-form renderer), seam wiring in `yaml.rs`
  + `json.rs` (message augmentation only, provenance parameter at each
  seam), message-pinning test assertions where the improved message now
  flows (`env_int_probe.rs`, `yaml.rs` — pins keep their canonical-prefix
  grep), new tests incl. the acceptance-invariant table test and the
  provenance sentinel tests.

## Architecture boundaries

DSL layer only (parse-time AST diagnostics). No Runtime/Components/Services/
Languages/Functions surface touched. No mission-364 policy change; no new
capabilities; no acceptance change (rc-tyv0r scope). No public API change
(the `KeyProvenance` enum is crate-private).

## Alternatives considered

- **Replay-first hand-written `Deserialize`** (round 1): REJECTED at the
  blessing gate — buffering via format Values cannot reproduce serde's
  private `Content` semantics (duplicate keys, positional structs).
- **Ruling-close without a fresh gate** (option b): REJECTED by the e_opus
  ruling — blockers 1 and 4 change the mechanism and were never reviewed.
- **Nested structural attribution in v1**: REJECTED by the ruling as too
  much mechanism for a p3 diagnostics change → bd rc-krkst.
- **Per-key raw pre-scans for every step struct** (extend the transacted/
  set_body pattern): hand-maintained scanner per struct, duplicates
  deny_unknown_fields knowledge, misses wrong-type errors. Rejected.
- **Fork/patch the untagged derive**: out of repo, single-crate constraint.
  Rejected.

## Spec disposition

`skip_specs: true` in `.openspec.yaml`. Canon `openspec/specs/dsl/spec.md`
pins no normative requirement on untagged step-error wording (the two "did
not match" mentions at :586/:744 REQUIRE env-unset errors to name the
variable — untouched by this change, env interpolation is independent of the
step enum). Diagnostics-quality only; no delta specs.
