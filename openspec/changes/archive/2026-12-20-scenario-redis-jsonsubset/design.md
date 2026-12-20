# Design: scenario-redis-jsonsubset

## Probe findings (verified against worktree @ a47685c8e)

### Ownership map (order's crate attribution corrected)

- The redis scenario document grammar lives in **camel-integration-test**:
  - `crates/camel-integration-test/src/document.rs:1540` — the validate
    conversion dispatches `ScenarioTarget::Redis(target)` to
    `redis_expectation_from_value(&raw.expectation, index,
    target.r#type.schema())`.
  - `crates/camel-integration-test/src/document/redis_target.rs` —
    `redis_expectation_from_value` reuses `sql_expectation_from_value`
    (document/validate.rs), which parses every cell through
    `expectation_from_value`; `jsonSubset` is in `is_matcher_key`, so a
    `jsonSubset` cell parses to `Expectation::JsonSubset` — no redis-specific
    check. The document loads.
  - `crates/camel-integration-test/src/runner/redis_validate.rs` — `decide()`
    calls `camel_matchers::rows_match(rows, &snapshot.tuples, ...)`.
  - `crates/camel-integration-test/src/runner/redis_validate.rs`
    `redis_value_to_cell` — the RESP-to-cell value law: Nil→null, Int→number,
    UTF-8 string→string. Cells are scalars, **never objects**.
- `camel-cli` is the CLI shell only (`commands/test/scenario.rs` selects the
  boot path and calls `camel_integration_test::run_scenario_document`).
  `camel-cli/src/commands/test/document.rs` is the mock-testkit document
  (bodies/headers) — a different document type. **No implementation of either
  option exists in camel-cli alone.** The change therefore lands in
  camel-integration-test (narrower than the order's camel-matchers fallback;
  recorded as a probe-proven deviation from the order's crate list).
- camel-matchers (`expectation_matches`/`json_subset`) is shared by sql,
  surreal, redis, partner, and message expectations — a matcher-level "support"
  change would be a cross-target semantic change.

### The silent failure mechanics

`json_subset(pattern, actual)` (camel-matchers lib.rs:512): object-pattern vs
non-object actual falls to `_ => pattern == actual` → false. A redis cell is
always non-object, so a `jsonSubset` cell is always false → the poll expires
with the cell-free mismatch detail ("expected 1 rows (ordered), actual 1 rows")
which names no cell and no reason — the bd's "silently never matches".
Redis is unique in this: sql cells can hold objects (blobs parse as JSON first,
`runner/sql_validate.rs` row-to-tuple law) and surreal projects objects
directly (`surreal_value_to_cell`), so `jsonSubset` cells are meaningful in
those grammars and stay untouched.

### Docs state (rc-bdgwt correction, must stay aligned)

- `docs/src/testing/scenario-redis.md:92`: "Redis cells are strings or numbers,
  never JSON objects. A `jsonSubset` cell therefore loads without error but
  never matches." — describes the defect; needs the load-time-rejection wording.
- `docs/src/testing/scenario-sql.md:78` / `scenario-surreal.md:86` table rows
  list `jsonSubset` as a cell verb — correct there: sql cells can decode JSON
  blobs into objects and surreal projects objects, so `jsonSubset` cells are
  meaningful in those grammars. Not touched by this change.

### Other matchers on redis cells (typing-philosophy check)

`equals` on a string cell compares the JSON text as a string (works);
`contains`/`regex`/`startsWith`/`endsWith` stringify the cell and match (work);
`ignore` matches any cell. Every scalar verb treats cells as text and can
match. `jsonSubset` is the only verb whose payload semantics require an
**observed object**, which the redis value law can never produce — a category
error of the same family as "`jsonSubset` applies to bodies only" (camel-cli
header grammar) and `reject_absent` (path-scoped `absent` rejected in
sql/surreal/redis row cells at load). A `jsonSubset` redis cell is statically
known never to match.

## Decision — Option B: reject at parse time

Recorded as `decision_for_bd`: **reject at document-load time**.

Rationale:

1. **Fail-closed and simple**: a dead assertion becomes a load-time
   `doc-validation` error (exit 2) instead of a runtime generic mismatch. The
   repo canon already mandates this posture: integration-tier "Load-time
   document validation" — "The scenario document loader SHALL reject
   statically-detectable document defects at load time with exit 2, before
   partner binding or boot". A `jsonSubset` redis cell is statically
   known never to match: no redis cell can ever be an object.
2. **Typing philosophy**: the redis value law is a closed scalar set
   (null/int/string). The expectation grammar for rows is cell-shaped; a verb
   requiring an observed object is incoherent with the projection, exactly like
   `absent` (rejected in row cells by `reject_absent`) and like `jsonSubset`
   outside bodies in the mock-testkit header grammar.
3. **Support (Option A) rejected**: parsing JSON out of string cells either
   changes `expectation_matches` globally (camel-matchers is shared by sql,
   surreal, partner, message expectations — cross-target semantic change,
   wider than the whole mission) or needs a redis-only projection hack in
   `redis_validate.rs` with new plumbing for the "non-JSON must fail with a
   clear message" requirement — the redis mismatch detail is cell-free by
   design (never renders values), so a clear per-cell message would need a new
   diagnostic channel. Option A also muddies semantics (a hash value that
   happens to look like JSON would silently change meaning).
4. **Remedy is natural**: `equals: "{\"k\": \"1\"}"` (the JSON text),
   `contains`, or `regex` against the cell string — the error names it.

### The rejection

Site: `redis_expectation_from_value` (document/redis_target.rs), as a
**pre-parse** check that runs BEFORE `super::validate::sql_expectation_from_value`:
walk the raw expectation node's `rows` (array of row arrays of cells); if a
cell is an object with exactly one key `jsonSubset` — whatever the payload,
including a null or non-object payload, which the shared parser would
otherwise reject earlier with the generic "`jsonSubset` must be an object"
and no coordinates — return

```
redis expectation: row {row_index} cell {cell_index}: `jsonSubset` never
matches a redis cell — cells hold strings, numbers, or null, never JSON
objects; match the JSON text with `equals`, `contains`, or `regex`
```

as `DocError::Validation { index, message }` (exit 2, `doc-validation` class,
same as the sibling load-time errors). The message names the action index (via
the DocError field), the row and cell position, and all three remedy verbs.
The check mirrors the dual grammar's sole-key rule, so multi-key objects
(literal `equals` maps that happen to contain a `jsonSubset` key) are not
affected. `bound`-only expectations carry no cells — nothing to check.
`columns` / `unordered` / `ttl` unchanged.

### Tests (executable)

In `document/redis_target.rs` `mod tests` (parse-level, no infra):

1. `redis_json_subset_cell_is_load_error` — hash-type redis validate with
   `rows: [[{jsonSubset: {k: "1"}}, "v"]]` → parse fails, Validation at index
   0, message names `jsonSubset`, `row 0`, and the remedy verbs.
2. `redis_json_subset_null_payload_names_coordinates` — valid-width hash
   target with `rows: [[{equals: "f"}, {jsonSubset: null}], ...]` where the
   `jsonSubset: null` cell sits at row 1, cell 1 → parse fails,
   `DocError::Validation` naming the action index (0), `row 1`, `cell 1`, and
   all three remedy verbs (`equals`, `contains`, `regex`) — proves the
   pre-parse detection owns the null-payload form the shared parser would
   report without coordinates.
3. `redis_json_subset_bound_only_loads` — same target with `count: 1` → loads
   (bound expectations carry no cells).
4. `redis_scalar_cell_matchers_still_load` — `rows: [["f", {equals:
   "{\"k\": \"1\"}"}]]` → loads (the remedy path is grammatical).
5. `redis_json_subset_names_row_and_cell` — list-type target with two rows,
   jsonSubset in row 1 cell 0 → message names `row 1` and `cell 0`.

Partner-body control (existing, must stay green, untouched grammar):
`expect_reply_json_subset_on_direct_body` (tests/direct_reply_test.rs) proves
`jsonSubset` still works where objects are observable.

Runner-level behavior needs no new tests: the runner never sees a JsonSubset
redis cell anymore (parser rejects); existing redis_validate tests have no
jsonSubset cases (verified by grep — only `Equals` cells).

### Spec disposition (canon check)

`openspec/specs/integration-tier/spec.md` **owns** the redis validate grammar:
"### Requirement: Redis state assertion" (line 2273) states the expectation
"SHALL reuse the SQL state assertion grammar exactly: ... `rows` tuples through
the shared dual matcher grammar". The shared grammar parses `jsonSubset`, so
canon currently blesses the parse — and the rejection is a redis-specific
deviation that MUST be canonized. **MODIFIED delta** on that requirement: the
reuse clause becomes "with the Redis-specific exception below", the rejection
sentence is added, and one new scenario ("a jsonSubset cell is a load error")
joins the 53 existing scenarios, preserved verbatim. Not `skip_specs`.

### Docs disposition

`docs/src/testing/scenario-redis.md` — replace line 92's silent-behavior
sentence with the load-time rejection rule (and its remedy). No other docs
state redis-cell jsonSubset behavior. (`scenario-sql.md` / `scenario-surreal.md`
list the verb in cell tables — correct there, since their cells can hold
objects; not touched.)

### Blast radius / crate note for the park report

- Crates touched: **camel-integration-test** only (grammar + parse tests) and
  docs. The order's crate list (camel-cli / camel-matchers) was based on the
  assumption the redis grammar lives in camel-cli; the probe disproved it. No
  camel-cli or camel-matchers code change is needed or made.
- Gates: `cargo test -p camel-integration-test` (lane row exists), workspace
  clippy via `scripts/gates-local.sh`, fmt, `openspec validate`. Plus the
  order's camel-cli gates (`cargo test -p camel-cli --lib commands::test::`,
  camel-cli lane row, `clippy -p camel-cli`) as evidence the CLI shell is
  unaffected. `GATES_REQUIRE_INFRA` not set (no Docker mandate in the order;
  the redis live lane stays CI's).
- Disk: /home/shared 58 G free (> 15 G threshold, target + TMPDIR live there);
  / (repo side) 4 G free — no builds run on the repo side; recorded per order.
