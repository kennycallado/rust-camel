# Tasks: docs-on-exception-mock-rows

Two docs tasks, single delivery phase. Every sentence added must match the
blessed design (`.bless.json` hash
`sha256:1c9a398b446cb910c700257c26c835aa3548712f3282a90fb5bcd61da015a95e`);
re-read the cited code lines before editing. No Rust files are touched, so
`cargo fmt`/`clippy` are N/A for both tasks — the Tests/Acceptance commands
are the verification surface.

## YAML DSL docs

### Task 1.1: Add the `code` row to the OnException clause table (rc-duu46)

**Files:**
- `docs/src/yaml-dsl/route-level-config.md` (modified)

**Steps:**
1. Re-read `crates/camel-dsl/src/route_ast.rs:415-439` (`RouteDslOnException`,
   `code` declared first, doc comment line 416) and
   `crates/camel-dsl/src/compile.rs:1083` (exact `code` equality on
   `CamelError::Business`, primary error) to confirm the row text.
2. In `docs/src/yaml-dsl/route-level-config.md`, "OnException clause" table
   (currently lines 33-42), insert exactly this line as the FIRST field row,
   before the `kind` row (matching struct field order):
   `| `code` | string | no | Restricts the clause to a business error whose `code` equals this value |`
3. Confirm the table now lists exactly the nine `RouteDslOnException` fields
   in struct order: `code`, `kind`, `message_contains`, `status_range`,
   `retry`, `steps`, `handled`, `continued`, `handled_by`. Do NOT add a
   `business_kind` row (not an OnException field; `throw` carries `kind`,
   `business_kind` is a `doTry` catch matcher — `route_ast.rs:702-708,1040-1047`).
4. Change nothing else in the file (the task commit must add exactly one
   line and delete none — machine-checked by `task-local-diff-scope` below).
5. Commit with a path-limited commit, so unrelated staged changes cannot
   enter:
   `git commit -m "docs(yaml-dsl): add on-exception code field row" -m "Bd: rc-duu46" -- docs/src/yaml-dsl/route-level-config.md`

**Tests:** (executable spec — name, arrange, act, assert)
- `on-exception-table-has-code-row`: arrange = edited file → act =

  ```
  grep -cxF '| `code` | string | no | Restricts the clause to a business error whose `code` equals this value |' docs/src/yaml-dsl/route-level-config.md
  ```

  → assert stdout exactly `1`, exit 0. `-x` pins the whole line: the
  blessed row byte-for-byte; appended text on the same line fails.
  `expected` before the edit: stdout `0`, exit 1 (drives the edit).
- `on-exception-table-field-count`: arrange = edited file → act =

  ```
  sed -n '/^## OnException clause/,/^## Circuit breaker/p' docs/src/yaml-dsl/route-level-config.md | grep -c '^| `'
  ```

  → assert stdout exactly `9`, exit 0. Fails if any row is added or
  removed.
- `on-exception-table-field-order`: arrange = edited file → act =

  ```
  sed -n '/^## OnException clause/,/^## Circuit breaker/p' docs/src/yaml-dsl/route-level-config.md | grep -o '^| `[a-z_]*`'
  ```

  → assert stdout is EXACTLY these nine lines in this order (catches
  renames such as `handled_by` → `business_kind`, reordering, and
  additions — each is a wrong edit):

  ```
  | `code`
  | `kind`
  | `message_contains`
  | `status_range`
  | `retry`
  | `steps`
  | `handled`
  | `continued`
  | `handled_by`
  ```
- `no-business-kind-row`: arrange = edited file → act =
  `grep -c business_kind docs/src/yaml-dsl/route-level-config.md`
  → assert stdout `0`, exit 1 (negative grep: the term must not appear).
- `task-local-diff-scope`: arrange = task committed per step 5 → act =

  ```
  git diff --name-only HEAD^..HEAD
  git diff --numstat HEAD^..HEAD
  ```

  → assert the first command's stdout is exactly
  `docs/src/yaml-dsl/route-level-config.md` (one line), and the second's
  is exactly `1<TAB>0<TAB>docs/src/yaml-dsl/route-level-config.md` —
  one line added, zero deleted. A wrong extra edit cannot hide.
- `mdbook-test`: arrange = worktree at task HEAD → act =
  `cd docs && mdbook test` → assert exit code 0.

**Acceptance:**
- All tests above pass with the stated stdout/exit statuses; the field
  list matches the nine `RouteDslOnException` fields in struct order.
- `git diff HEAD^..HEAD` shows the task's commit touching only
  `docs/src/yaml-dsl/route-level-config.md`, adding exactly one line and
  deleting none.
- `cd docs && mdbook test` exits 0.
- `cargo xtask lint-doc-links` exits 0.

- [x] 1.1

## Testing and component docs

### Task 2.1: Introduce the mock `anyOrder` URI parameter and fix mock.md's stale URI section (rc-uqgz3)

**Files:**
- `docs/src/testing/camel-test.md` (modified)
- `docs/src/components/mock.md` (modified)

**Steps:**
1. Re-read the verified implementation before writing:
   `crates/components/camel-mock/src/assert.rs:463-465` (body checks gated
   on registered expectations), `:481-486` (count equality guard),
   `:488-508` (anyOrder removal-list loop), `:500-506` (`BodyNotFound`
   production; `expected` from `expectation_display` at `:503`,
   `jsonSchema` candidate from `json_schema_diagnostic` at `:505`),
   `:307-321` (Display text), `:513-521` (ordered exact-body branch — no
   note) and `:523-535` + `:176-178` (ordered `BodyMatcherFailed` —
   `verdict_note` appended as ` (<note>)`);
   `crates/components/camel-mock/src/lib.rs:194` (URI
   format), `:350-360` (param parse; `expectedCount` has no component
   fallback), `:365-389` (first-creation-wins, `any_order` binds only on
   the vacant-create path).
2. In `docs/src/testing/camel-test.md`, insert EXACTLY this paragraph after
   the `sequence` paragraphs (currently ending at line 90) and before the
   `## JSON Schema assertions` heading (currently line 92), as its own
   paragraph separated by blank lines:

   "`bodies` match in receive order by default. A route that sends to `mock:<name>?anyOrder=true` creates that endpoint in unordered matching mode when this URI first creates it: when body expectations are registered, the received count must equal the expected count, and each expectation consumes the first matching unconsumed received body in declaration order. Matching is not positional, but arrival order can change the result when matchers overlap: expectations `exists` then `equals "x"` fail against arrivals `"x"`, `"y"` and pass against `"y"`, `"x"`. An unsatisfied expectation fails with `MockEndpoint '<name>': expected body <expected> not found in received exchanges (anyOrder mode) (received <n> exchanges)` — that diagnostic carries no `equals` variant-mismatch note; the `body is JSON, expected text` notes under Reply assertions belong to ordered matcher failures and `expectReply` rows. `anyOrder` takes `true` or `false`, defaults to `false`, overrides the component-level `any_order` config, and binds only at the first creation of the endpoint (`camel-component-mock`, `crates/components/camel-mock`)."

3. In `docs/src/components/mock.md` `## URI` section: replace the URI format
   block (currently lines 55-57, contents ``mock:<name>``) with:
   ``mock:<name>[?retain=N&copy=true|false&failFast=true|false&expectedCount=N&anyOrder=true|false]``
   (the format documented at `lib.rs:194`, byte-identical modulo the
   `<name>` placeholder — the page's placeholder convention, vs the
   literal example name in the doc comment). The Segment
   table below stays unchanged.
4. In the same section, replace line 63 in its entirety ("The Mock has no
   query parameters. Every behavior is controlled through the Rust API on
   `MockComponent` and `MockEndpointInner`.") with EXACTLY:

   "Query parameters set per-endpoint behavior: omitted `retain`, `copy`, `failFast`, and `anyOrder` fall back to the [`MockConfig`](#mockconfig) defaults; omitted `expectedCount` has no component fallback. Parameters bind at the first creation of an endpoint — a later `mock:` URI with different parameters does not reconfigure it. See [Endpoint expectations](../testing/camel-test.md#endpoint-expectations) for `anyOrder` matching."

5. Change nothing else in either file. Do not document
   `retain`/`copy`/`failFast`/`expectedCount` semantics (out of scope).
6. Commit with a path-limited commit, so unrelated staged changes cannot
   enter:
   `git commit -m "docs(testing): document mock anyOrder parameter" -m "Bd: rc-uqgz3" -- docs/src/testing/camel-test.md docs/src/components/mock.md`

**Tests:** (executable spec — name, arrange, act, assert)
- `anyorder-paragraph-byte-exact`: arrange = edited `camel-test.md`; the
  plan file lives at
  `openspec/changes/docs-on-exception-mock-rows/tasks.md` in the worktree
  → act =

  ```
  paragraph=$(grep '^   "`bodies` match in receive order by default.' openspec/changes/docs-on-exception-mock-rows/tasks.md | sed 's/^   "//; s/"$//')
  grep -cxF -- "$paragraph" docs/src/testing/camel-test.md
  ```

  → assert stdout exactly `1`, exit 0. `-x` pins the WHOLE line: appended
  or truncated text on the same line fails; reading the literal paragraph
  from the plan removes transcription drift (no placeholder in the
  command).
- `anyorder-paragraph-anchored`: arrange = edited `camel-test.md` → act =

  ```
  paragraph=$(grep '^   "`bodies` match in receive order by default.' openspec/changes/docs-on-exception-mock-rows/tasks.md | sed 's/^   "//; s/"$//')
  p=$(grep -nxF -- "$paragraph" docs/src/testing/camel-test.md | cut -d: -f1)
  sed -n "$((p-2))p" docs/src/testing/camel-test.md
  sed -n "$((p-1))p" docs/src/testing/camel-test.md
  sed -n "$((p+1))p" docs/src/testing/camel-test.md
  sed -n "$((p+2))p" docs/src/testing/camel-test.md
  ```

  → assert the four output lines in order: p-2 starts `The assertion
  projects the arrivals` (the actual preceding paragraph — the second
  `sequence` paragraph; `mock:probe-a` sits two paragraphs further back,
  so it must NOT be the asserted fragment); p-1 is blank; p+1 is blank;
  p+2 is exactly `## JSON Schema assertions`. Fails on any insertion
  point other than between the `sequence` paragraphs and the heading.
- `bodynotfound-diagnostic-shape`: arrange = edited `camel-test.md` →
  act =

  ```
  grep -cF "MockEndpoint '<name>': expected body <expected> not found in received exchanges (anyOrder mode) (received <n> exchanges)" docs/src/testing/camel-test.md
  ```

  → assert stdout exactly `1`, exit 0 (fixed parts byte-identical to
  `assert.rs:307-321` modulo the `<...>` placeholders; fails if
  `MockEndpoint` or any fixed fragment is misrendered).
- `mock-uri-block-exact`: arrange = edited `mock.md` → act (bash required
  for process substitution) =

  ```
  diff <(sed -n '/^## URI/,/^## Why producer-only/p' docs/src/components/mock.md | awk '/^```/{n++} n>=1{print} n==2{exit}') <(printf '%s\n' '```text' 'mock:<name>[?retain=N&copy=true|false&failFast=true|false&expectedCount=N&anyOrder=true|false]' '```')
  ```

  → assert exit 0 with no stdout: the whole fence block (opener, URI
  line, closer) equals the 3-line expected block byte for byte; any extra
  line, blank line, marker mutation, or trailing whitespace fails.
- `mock-uri-replacement-byte-exact`: arrange = edited `mock.md` → act =

  ```
  replacement=$(grep '^   "Query parameters set per-endpoint behavior:' openspec/changes/docs-on-exception-mock-rows/tasks.md | sed 's/^   "//; s/"$//')
  sed -n '/^## URI/,/^## Why producer-only/p' docs/src/components/mock.md | grep -cxF -- "$replacement"
  ```

  → assert stdout exactly `1`, exit 0 — the ENTIRE mandated replacement
  text (first-creation rule and cross-link included) is present as one
  whole line inside `## URI`; deleting either fails.
- `mock-stale-claims-gone`: arrange = edited `mock.md` → act =

  ```
  grep -c "no query parameters" docs/src/components/mock.md
  grep -c "controlled through the Rust API" docs/src/components/mock.md
  ```

  → assert BOTH commands: stdout `0`, exit 1 (negative greps; both stale
  sentences must be absent, not just one).
- `mock-fallback-scoping`: arrange = edited `mock.md` → act =

  ```
  grep -c 'omitted `expectedCount` has no component fallback' docs/src/components/mock.md
  ```

  → assert stdout exactly `1`, exit 0.
- `task-local-diff-scope`: arrange = task committed per step 6 → act =
  `git diff --name-only HEAD^..HEAD`
  → assert stdout is exactly the two lines
  `docs/src/testing/camel-test.md` and `docs/src/components/mock.md`.
- `mdbook-test`: arrange = worktree at task HEAD → act =
  `cd docs && mdbook test` → assert exit code 0.

**Acceptance:**
- All tests above pass with the stated stdout/exit statuses.
- The new paragraph sits inside `## Endpoint expectations`, after the
  `sequence` paragraphs, before `## JSON Schema assertions`, byte-identical
  to step 2; the `BodyNotFound` fixed parts match `assert.rs:307-321`
  modulo the `<...>` placeholders.
- `mock.md` URI block matches `lib.rs:194` modulo the `<name>` placeholder;
  BOTH stale claims are gone; the fallback scoping sentence names the
  `expectedCount` exception and the first-creation rule.
- `cd docs && mdbook test` exits 0.
- `cargo xtask lint-doc-links` exits 0.
- `openspec validate docs-on-exception-mock-rows --type change` exits 0
  (delta-spec safety net over the change dir).

- [x] 2.1
