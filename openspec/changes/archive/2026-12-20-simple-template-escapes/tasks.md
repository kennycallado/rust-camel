# Tasks: simple-template-escapes

Single-phase change (design.md has no `## Phases` section). All worker tests
live in `crates/languages/camel-language-simple/tests/template_mode.rs`
(helpers `exchange_with_header(key, val)` / `empty_exchange()` exist there;
`SimpleLanguage::create_expression` / `create_predicate` are the existing API).
Rust literals below are written exactly as they must appear in the test
source. The source *value* each literal denotes is stated so no escaping
ambiguity remains.

## camel-language-simple

### Task 1.1: Escape scan in parse_template + core escape tests

**Files:**
- `crates/languages/camel-language-simple/src/parser.rs` (modified)
- `crates/languages/camel-language-simple/tests/template_mode.rs` (modified)

**Steps:**
1. Stage ALL FOURTEEN tests into `tests/template_mode.rs` FIRST (async
   `#[tokio::test]`, existing style; the ten named in this task's Tests
   block plus the four invariant canaries named in Task 1.2's Tests block).
   Compile the test binary
   (`cargo test -p camel-language-simple --test template_mode --no-run`),
   then run it against the UNMODIFIED parser and RECORD red/green per test —
   fail-first evidence:
   - RED today (changed behavior, the contract):
     `escaped_dollar_brace_renders_literal`,
     `escaped_dollar_brace_never_unclosed_or_slot`,
     `triple_backslash_composes_two_escapes` (unclosed error today),
     `four_backslash_two_pairs_then_live_slot` (four backslashes today),
     `dollar_brace_escape_replaces_live_slot` (renders `\B` today),
     `doubled_backslash_keeps_slot_live`,
     `double_backslash_collapses_to_one` (two backslashes today),
     `escaped_literal_between_live_slots` (fails at CREATION today with
     `unrecognized token` — bare `b` is not a valid lookup).
   - GREEN today (invariants that must stay green):
     `lone_backslash_stays_verbatim`, `unclosed_offset_in_trimmed_undecoded_source`,
     `number_word_is_raw_text`, `double_dollar_is_not_an_escape`,
     `predicate_mode_byte_identical`, `quoted_escape_is_raw_text`.
2. In `parse_template` (`src/parser.rs:276-300` literal-scan loop), insert
   backslash handling BEFORE the existing `rest.starts_with("${")` check:
   - if `rest` starts with the 3-byte sequence `\${` (backslash, dollar,
     brace): push `${` into `literal`, `i += 3`, `continue`;
   - else if `rest` starts with `\\` (two backslashes): push `\` into
     `literal`, `i += 2`, `continue`;
   - else if the current char is `\`: push `\` into `literal`,
     `i += ch.len_utf8()`, `continue` (the NEXT character is processed
     normally on the next iteration — a following `${` then opens a slot).
   Order matters: backslash handling precedes the `${` check; the `\${`
   and `\\` checks are mutually exclusive at byte 1 (`\$` vs `\\`), and both
   precede the lone-backslash case. No other branch of `parse_template`
   changes; `tokenize`, predicate parsing, and slot content are NOT touched.
   Update the `parse_template` doc comment (`src/parser.rs:240-249`) with one
   sentence naming the two escapes so the comment no longer overclaims
   verbatim behavior.
3. Change the no-slot branch (`parser.rs:302-304`): replace
   `Expr::StringLit(src.to_string())` with
   `Expr::StringLit(literal)` — the accumulated, escape-collapsed literal
   (for non-escape sources the two are byte-identical, so this only changes
   escaped sources). Keep the `completed_slot` branch unchanged.
4. Re-run all ten tests in this task's Tests block; all pass (the two
   invariants stay green). Run the FULL lane:
   `cargo test -p camel-language-simple`.

**Tests:** (source value → expected; Rust literal given)
- `escaped_dollar_brace_renders_literal`: empty exchange; source value
  `\${header.h}` (Rust literal `"\\${header.h}"`) → evaluate →
  `Value::String("${header.h}")`; no lookup performed.
- `escaped_dollar_brace_never_unclosed_or_slot`: empty exchange; three
  sources and exact results — `\${` (Rust `"\\${"`), `\${}` (Rust `"\\${}"`),
  `pre \${ post` (Rust `"pre \\${ post"`) → results `${`, `${}`,
  `pre ${ post` (Rust `"${"`, `"${}"`, `"pre ${ post"`); creation MUST NOT
  error (no empty-slot error, no unclosed-interpolation error).
- `triple_backslash_composes_two_escapes`: empty exchange; source value
  `\\\${x` (three backslashes, then `${x`; Rust literal `"\\\\\\${x"`) →
  evaluate → `Value::String("\\${x")` — the value is 4 characters:
  backslash, dollar, brace, `x`; no slot opened, no unclosed error.
- `four_backslash_two_pairs_then_live_slot`: exchange with header `h=B`;
  source value `\\\\${header.h}` (four backslashes, then `${header.h}`;
  Rust literal `"\\\\\\\\${header.h}"`) → evaluate →
  `Value::String("\\\\B")` — the value is 3 characters: TWO literal
  backslashes (two consumed `\\` pairs, non-overlapping matches at the
  cursor) followed by the LIVE slot value `B`.
- `lone_backslash_stays_verbatim`: empty exchange; five sources with results
  equal to themselves — `\x` (Rust `"\\x"`), `\$` (Rust `"\\$"`), `\{`
  (Rust `"\\{"`), `a\ b` (Rust `"a\\ b"` — interior space survives outer
  trim), `x\` (Rust `"x\\"` — trailing backslash stays) → each evaluates to
  the identical string value.
- `unclosed_offset_in_trimmed_undecoded_source`: source value `é\\${`
  (é is 2 bytes, then two backslashes, then `${`; 6 bytes; Rust literal
  `"é\\\\${"`) → `create_expression(...)` returns Err; the message contains
  `unclosed interpolation` AND `byte offset 4` — the offset of the unescaped
  `${` in the trimmed, UNDECODED source (the preceding `\\` emits one `\`
  and does not protect the opener).
- `double_backslash_collapses_to_one` (named compat break 1): empty
  exchange; source value `C:\\tmp\\out` — two authored `\\` pairs (Rust
  literal `"C:\\\\tmp\\\\out"`) → evaluate →
  `Value::String("C:\\tmp\\out")` (value `C:\tmp\out`); asserts the
  compatibility break: authored `\\` collapses to one `\`.
- `dollar_brace_escape_replaces_live_slot` (named compat break 2): exchange
  with header `h=B`; source value `\${header.h}` (Rust `"\\${header.h}"`) →
  evaluate → `Value::String("${header.h}")`; asserts the compatibility
  break: `\${name}` was a verbatim backslash plus a LIVE slot before
  (rendered `\B`) and is now literal text.
- `doubled_backslash_keeps_slot_live`: exchange with header `h=B`; source
  value `\\${header.h}` (Rust `"\\\\${header.h}"`) → evaluate →
  `Value::String("\\B")` (value `\B` — one literal backslash from the
  consumed `\\` pair followed by the LIVE slot value).
- `escaped_literal_between_live_slots`: exchange with header `a=1`,
  `c=2`; source value `${header.a} \${b} ${header.c}` (Rust literal
  `"${header.a} \\${b} ${header.c}"`) → evaluate →
  `Value::String("1 ${b} 2")` — the escaped token renders literally between
  the two live slots.

**Acceptance:**
- `cargo test -p camel-language-simple` exits 0 (new tests pass, all
  pre-existing tests unchanged and green).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-language-simple --all-targets -- -D warnings`
  exits 0; no new `unwrap()`/`expect()` outside tests
  (`cargo xtask lint-unwrap` exits 0).
- Predicate-mode and slot-content code paths are byte-identical
  (`git diff` touches only the `parse_template` literal-scan branch, its doc
  comment, and the no-slot StringLit line).

- [x] 1.1

### Task 1.2: Invariance canaries + full-corpus verification

**Files:**
- `crates/languages/camel-language-simple/tests/template_mode.rs` (modified)

**Steps:**
1. Verify the four invariant canaries below (staged and baselined GREEN in
   Task 1.1 step 1 against the unmodified parser — that pre-edit run is the
   only valid before-evidence) are STILL GREEN after Task 1.1's
   implementation. If any is now red, Task 1.1 changed an invariant — fix
   the parser, not the test.
2. Run the full staged corpus:
   `cargo test -p camel-language-simple --test template_mode` — all fourteen
   staged tests pass (the eight changed-behavior tests flipped red → green;
   the six invariants stayed green). If any CHANGED-BEHAVIOR test fails,
   fix the PARSER (the tests are the contract from the blessed spec); re-run
   the full lane.
3. Run the whole crate lane: `cargo test -p camel-language-simple`.

**Tests:** (all four are invariant canaries, green before AND after)
- `number_word_is_raw_text`: empty exchange; source `42` (Rust `"42"`) →
  evaluate → `Value::String("42")` — NOT `Value::Number`; owns the `42`
  case of the preserved scenario (its `true`/`null` siblings are already
  owned by `test_raw_true_word_is_literal` at `src/lib.rs:740` and
  `test_raw_null_word_is_literal` at `src/lib.rs:382`).
- `double_dollar_is_not_an_escape`: exchange with header `h=B`; source value
  `$${header.h}` (Rust `"$${header.h}"` — plain dollars, no backslashes) →
  evaluate → `Value::String("$B")` (literal `$` followed by the live slot;
  `$$` is not an escape in template mode).
- `predicate_mode_byte_identical`: predicate source value
  `header.x == "a\\b"` — the double-quoted predicate string contains an
  authored `\\` that decodes (EXISTING predicate behavior) to `\` (Rust
  literal for the predicate source: `"header.x == \"a\\\\b\""`); exchange
  with header `x` equal to value `a\b` (Rust `"a\\b"`) →
  `create_predicate(...)` succeeds and
  `pred.matches(&exchange).await` returns `Ok(true)` — the Predicate API
  asserts a boolean match result, not a `Value` (camel-language-api
  `Language::matches`). Predicate-mode invariance: its quoted-string escapes
  are untouched; the two new template escapes do not apply there.
- `quoted_escape_is_raw_text`: empty exchange; source value `"a\n"` —
  five characters, quote, a, backslash, n, quote (Rust literal `"\"a\\n\""`)
  → evaluate → `Value::String("\"a\\n\"")` — the identical five-character
  text, no newline interpretation (raw-literal rule with a lone backslash).

**Acceptance:**
- `cargo test -p camel-language-simple` exits 0 — the 14 new tests plus the
  pre-existing regression corpus (`template_operator_text_is_literal`,
  `template_whole_slot_native_number`, `template_whole_body_slot_keeps_json_native`,
  `template_mixed_missing_is_empty`, `template_malformed_interpolation_fails_at_creation`,
  `template_nested_or_unbalanced_braces_fail_at_creation`,
  `predicate_mode_unchanged`) and all of `tests/scalar_expressions.rs`.
  Preserved-scenario owners named: offsets 4/12/0 →
  `template_malformed_interpolation_fails_at_creation`; outer trim →
  `parse_template_outer_trim` (parser.rs `#[cfg(test)]`); whole-quoted-raw →
  `parse_template_whole_quoted_literal_is_raw`; empty template →
  `parse_template_empty_is_error`; `true`/`null` raw words →
  `test_raw_true_word_is_literal` / `test_raw_null_word_is_literal`.
- `cargo fmt --check --all` exits 0;
  `cargo clippy -p camel-language-simple --all-targets -- -D warnings`
  exits 0.
- No parser changes in this task (tests only; a failing changed-behavior
  test here means Task 1.1's parser is wrong and gets fixed there).

- [x] 1.2

## docs

### Task 2.1: Escape table and qualification in simple.md

**Files:**
- `docs/src/languages/simple.md` (modified)

**Steps:**
1. Line 57 paragraph ("template mode ... Text outside a slot stays
   verbatim"): qualify verbatim with "except the two escapes described
   below".
2. Line 63 paragraph (raw text / no-slot sources): qualify that the raw
   value is the source after template-mode escape processing.
3. Line 69 paragraph (unclosed `${` rule): qualify that an escaped `\${`
   never opens a slot and never triggers the unclosed error; unclosed means
   an unescaped `${` recognized by the scan; the offset is reported in the
   trimmed, undecoded source.
4. After line 69 add a minimal escape table stating BOTH compatibility
   breaks: `\\` → single `\` (authored `\\` meant two backslashes before);
   `\${` → literal `${` (an escaped token like `\${header.h}` was a
   backslash plus a live slot before, rendering `\B` for `h=B`). One line
   for the lone-backslash rule (`\x` stays `\x`, trailing `\` stays) and one
   line that predicate mode and slot content do NOT gain these two template
   escapes (their existing quoted-string lexing is unchanged) and `$$`
   remains the DSL-level escape.
5. Route-file spelling note (one short paragraph): the env pass runs before
   Simple, so a plain `\${env:X}` in a route file is still substituted by
   that pass; in a single-quoted YAML scalar `\$${env:X}` reaches Simple as
   `\${env:X}` and renders the literal text `${env:X}` (verified against
   `crates/camel-dsl/src/env_interpolation.rs:71-79`).
6. Update the stale explicit-script workaround sentence at simple.md line
   75: with this change, a NON-env literal token in a route file can be
   written with the template-mode `\${` escape (e.g. `\${header.x}` renders
   literal `${header.x}`); env and argument tokens still need the `$$`
   escaping because the env pass runs before Simple — the explicit
   `language:`/`source:` workaround remains for tokens the env pass would
   substitute, until rc-luew6 lands the DSL encoder.
7. Run `cargo xtask lint-doc-links` and `cargo xtask lint-missing-docs-ratchet`
   — both exit 0.

**Tests:**
- Not a Rust task; verification is the two xtask lint commands above plus
  the doc-gate check that `docs/src/languages/simple.md` still builds:
  `cd docs && mdbook test` is CI-owned; locally the link lint covers the
  cross-reference surface.

**Acceptance:**
- `cargo xtask lint-doc-links` exits 0;
  `cargo xtask lint-missing-docs-ratchet` exits 0.
- The escape table names both breaks and the `$$`/predicate/slot-content
  non-escape rules; prose at lines 57, 63, 69 no longer overclaims
  verbatim/unclosed behavior.
- No change outside `docs/src/languages/simple.md`.

- [x] 2.1

## verification

### Task 3.1: Audit re-scan at final HEAD + strict spec validation

**Files:**
- `openspec/changes/simple-template-escapes/design.md` (modified: records
  the final HEAD scan numbers in the audit section)

**Steps:**
1. Re-run the Q1 audit scan at final HEAD from the worktree root (record the
   scanned commit sha and, for each row, the command, matched-line count and
   file count):
   - `.rs` 2-source-backslash:
     `grep -rcF '\\' --include="*.rs" crates/ | grep -v ":0$" | grep -v "/target/"`
   - `.rs` 4-source-backslash: same with pattern `\\\\`;
   - non-Rust 2-backslash:
     `grep -rcF '\\' --include="*.yml" --include="*.yaml" --include="*.md" --include="*.json" crates/ examples/ config/ docs/src/ openspec/specs/ | grep -v ":0$" | grep -v "/target/"`;
   - non-Rust 4-backslash: same as the 2-backslash row with pattern `\\\\`
     (JSON included);
   - escape forms everywhere (3-char `\${` and 4-char `\\${`):
     `grep -rnF '\${' --include="*.rs" --include="*.yml" --include="*.yaml" --include="*.md" --include="*.json" crates/ examples/ config/ docs/src/ openspec/specs/ | grep -v "/target/"`
     and same with pattern `\\${`. Baseline at pre-implementation HEAD
     (verified by the plan reviewer at `eb7a310f8` and merge-base
     `a47685c8`): rs 2-bs 222 hits / 69 files, rs 4-bs 18 hits / 7 files,
     non-Rust 2-bs **11 lines / 6 files** (the 8 md/yml lines plus 3 JSON
     lines in 1 file: `crates/camel-lint/schema/route-schema.json:2058,2121,2126`),
     non-Rust 4-bs 0 lines, escape forms 0 in
     rs/yml/yaml/md/json at plan commit `f524565de` (both dollar-brace
     forms). Baseline lines are recorded, not assumed: any hit at final
     HEAD that is not a baseline line, not inside the allowlist, and not
     explainable is a finding — stop and report.
2. Filter every hit to Simple-template template-mode call sites (string
   values that reach `create_expression` in template mode). Expected at the
   pre-implementation HEAD: rs 2-bs 222 hits / 69 files, rs 4-bs 18 hits /
   7 files, non-Rust 2-bs 11 lines / 6 files, non-Rust 4-bs 0, escape forms
   0; zero affected fixtures — every hit is predicate quoted-string escapes,
   URL-redaction tests, TOML glob quoting, Redis key globs, XSLT / JS / Rhai
   string encoders, schema-regex JSON lines, or route-template `{{` grammar
   (incl. the `placeholder.rs:464` raw-string fixture the 2-backslash scan
   catches). After implementation the ALLOWED growth is:
   `crates/languages/camel-language-simple` itself (the escape scan and its
   new tests), and the documentation examples added by Task 2.1 in
   `docs/src/languages/simple.md` (escape-table guide lines are
   documentation, not fixtures). Any NEW occurrence outside that allowlist
   is a finding — stop and report. The verdict to record: zero affected
   PRE-EXISTING Simple-template fixtures at the scanned commit, and no
   unexplained new hits.
3. Append the final numbers and the zero-affected-fixtures verdict to the
   design.md Compatibility-break audit section (a dated "final HEAD re-scan"
   line naming the scanned commit).
4. Run `openspec validate simple-template-escapes --type change --strict
   --json` — `valid: true`.
5. Run the full gate sweep so the workspace registry rows are covered:
   `bash scripts/gates-local.sh` from the worktree root must exit 0. This
   includes the workspace clippy rows (`cargo clippy --workspace
   --all-features --exclude camel-cli --exclude camel-component-kafka
   --exclude security-keycloak --exclude security-wasm-policy --all-targets
   -- -D warnings` plus the camel-component-kafka and camel-cli rows) and
   `cargo fmt --check --all`. Run it as a transient unit whose exit status
   is observable IN THIS TURN:
   `systemd-run --user --wait --same-dir --unit=gates-simple-template-escapes --collect nix develop -c bash scripts/gates-local.sh`
   (`--wait` blocks until the unit finishes and surfaces its result;
   `--same-dir` keeps the worktree as the working directory; `nix develop
   -c` puts the sweep inside the Nix dev shell because the user manager
   does not inherit the interactive environment). Record the actual exit
   code. Never detach and end the turn. Check
   `df -h /home/shared` before starting — abort/park if free < 15 G.

**Tests:**
- Scan commands above; exit codes and counts recorded in design.md.

**Acceptance:**
- Escape forms (`\${`, `\\${`): 0 hits outside camel-language-simple's own
  implementation/tests and the Task 2.1 documentation allowlist; zero
  affected pre-existing Simple-template fixtures confirmed at the scanned
  commit; no unexplained new hits.
- `openspec validate simple-template-escapes --type change --strict --json`
  reports `valid: true`.
- `bash scripts/gates-local.sh` exits 0 (workspace registry rows included).
- design.md records the final HEAD numbers and the scanned commit.

- [x] 3.1
