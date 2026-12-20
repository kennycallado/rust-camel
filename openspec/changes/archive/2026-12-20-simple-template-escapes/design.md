# Design: simple-template-escapes

## Probe record (source + fixture audit, run before this design)

### Grammar today (probe of `crates/languages/camel-language-simple/src/`)

- `parse_template` (`src/parser.rs:250-313`): outer-trims, checks the
  whole-slot rule, then scans char-by-char. `${...}` opens a slot closed by the
  FIRST `}` (`src[start..].find('}')`); an unterminated `${` returns
  `unclosed_interpolation(src, i)` — always a compile-time parse error
  (rc-84p3k). There is NO escape convention: a single `\` is pushed verbatim
  (line 297-299).
- Whole-slot rule (`whole_slot_source`, `parser.rs:317-321`): only when the
  trimmed source starts with `${` AND its first `}` closes at the last byte.
  A source starting with `\` never takes this path — escapes cannot disturb it.
- No-slot branch (`parser.rs:302-304`): today returns
  `Expr::StringLit(src.to_string())` (the raw trimmed source). With escapes
  this MUST become the accumulated, escape-collapsed `literal` string; today
  the two are byte-identical, so the switch is behavior-preserving for
  non-escape sources.
- Predicate mode is a separate path: `tokenize` (`parser.rs:524-569`) has its
  own `${` handling and unclosed check; quoted-string escapes live at
  `parser.rs:920` / `1462-1479` (they decode `\\`→`\` inside quoted predicate
  strings only). Predicate mode and slot content both run through `tokenize` —
  both are UNCHANGED by this change. The escape layer exists ONLY in the
  template-mode literal scan of `parse_template`.
- Existing tests: `tests/template_mode.rs` (295 lines) and parser.rs `#[cfg(test)]`
  (template tests at 1848-1970) cover slots, unclosed errors, whole-slot,
  whitespace. No test authors a `\\` in a template (probe).
- `lib.rs:375` test `"a\bb\fc\/d"` uses SINGLE backslashes in a whole-literal
  source — stays verbatim under the new rule (no change).

### Compatibility-break audit (authored `\\` or `\${` in a Simple template)

Two behavior changes must be audited:

- **Break 1** (`\\` collapse): an authored `\\` in a template rendered two
  backslashes before, now one.
- **Break 2** (`\${` escape): a source like `\${header.h}` rendered `\B` with
  header `h=B` before (backslash verbatim, slot live); now it renders the
  literal text `${header.h}`.

Grep method (fixed-string searches; corrected after r3 — two source
backslashes inside a RAW Rust string are two literal backslashes, so the
Rust search must also run for the 2-backslash source form and not only the
4-backslash normal-string encoding):
- non-Rust: live (non-archive) `*.yml`, `*.yaml`, `*.md` in `crates/`,
  `examples/`, `config/`, `docs/src/`, `openspec/specs/` for two consecutive
  backslashes, the 3-char sequence `\${`, and the 4-char `\\${` — **8 hits**
  in 5 files for two backslashes, 0 for both escape forms;
- Rust: `*.rs` in `crates/` for source-level `\\` (2 backslashes, catches
  normal AND raw strings), `\\\\` (4 backslashes), `\${`, and `\\${` —
  **222 hits** in 69 files for two backslashes, **18 hits** in 7 files for
  four, **0** for both escape forms. (The closure-time scan recorded 301/70
  and 20/7 — a wider file window that included non-worktree paths; the
  reproducible crates/-scoped baseline is 222/69 and 18/7, confirmed
  independently by the plan reviewer at HEAD `eb7a310f8` and at merge-base
  `a47685c8`. Task 3.1 re-runs and records the final-HEAD numbers.)
Filtered to Simple-template template-mode call sites: the hits are
predicate quoted-string escapes in `camel-language-simple`'s own lexer/tests
(`\n`, `\t`, `\"` — predicate mode, not template mode), URL-redaction tests,
TOML route-list quoting, Redis key globs, XSLT/JS/Rhai string encoders,
route-template `{{` grammars (`camel-dsl/src/template/placeholder.rs:112,464`
— the raw-string `\\{{name}}` fixture at :464 is caught by the 2-backslash
scan and is route-template grammar, not a Simple template), and JSON/path
escapes. Every hit this expanded search returned, with its exposure verdict
(representative classes):

| Hit | What it is | Template-mode exposure | Adaptation needed? |
|---|---|---|---|
| `crates/components/camel-file/README.md:116` | regex `include=.*\.csv` in a file URI param (Rust sample) | none — endpoint URI, not a Simple template | No |
| `docs/src/yaml-dsl/top-level-blocks.md:146` | route-template `{{...}}` escaping (`\{{`, `\\{{` in JSON) | none — `{{` grammar, not `${` | No |
| `openspec/specs/security/spec.md:604,608` | URL prose `foo:\\user:pass@evil/`, UNC `\\server\x@y` | none — prose scenarios | No |
| `openspec/specs/http-url-resolution/spec.md:320,322,332` | same URL class | none | No |
| `openspec/specs/integration-tier/spec.md:778` | YAML regex `pathMatches: "^/orders/\\d+$"` | none — regex, not a Simple slot surface | No |
| `crates/camel-dsl/src/template/placeholder.rs:112,464` | route-template `\\{{name}}` | none — `{{` grammar | No |
| `crates/camel-dsl/tests/route_template_parity.rs:913` | assertion on route_id NOT containing `\` | none | No |
| `crates/camel-config/src/context_ext.rs:1395` (test) | TOML route-list glob: `pattern.replace('\\', "\\\\")` doubles backslashes for TOML string quoting | none — TOML quoting of a path glob, not a Simple template string | No |
| `crates/languages/camel-language-js/src/engines/worker.rs:211` | `escape_js_string_literal` encoder: `'\\' => "\\\\"` in JS string literals | none — JS engine encoding, decoded by JS, not Simple | No |
| `crates/languages/camel-language-rhai/src/json/serialize.rs` | same encoder pattern for Rhai | none | No |
| `crates/camel-api/src/redact.rs:1402,1427,1435` | URL-redaction tests (UNC `\\server`) | none | No |
| `crates/components/camel-xj/src/identity.rs:30` | XSLT `replace($s, '\\', '\\\\')` XPath | none | No |
| `crates/components/camel-http/src/lib_tests.rs:322,392-393` | URL-redaction tests | none | No |
| `crates/camel-integration-test/src/redis_unlink_test.rs:27` | Redis key glob list | none | No |
| other `crates/camel-dsl` hits | JSON `\u` decode, path separators, `\n` escapes | none | No |

Authored `\${` or `\\${` anywhere in the repo (yml/yaml/md/rs):
**zero hits**. Authored `\\` inside a Simple-template template-mode string:
**zero hits** within the coverage of these searches. Conclusion: NEITHER
break affects any repo fixture or example that these searches cover (the
zero-affected-fixtures claim is bounded to the searches' coverage: live
yml/yaml/md in the five roots and `*.rs` in `crates/`); both are stated in
the spec/docs so users learn the new grammar, and no fixture adaptation is
required.

### Final HEAD re-scan (2026-12-20, Task 3.1)

Scanned commit: `eedf01790940791d0a2d03a7fe4d69ebdc8a76f9`
(`chore(openspec): task 2.1 done`). Commands as fixed-string `grep -rcF` over
the worktree roots (`config/` is absent in this worktree and contributes
nothing in either run). Baseline at `eb7a310f8` / `a47685c8` in parentheses:

| Scan | Baseline | Final HEAD | Delta |
|---|---|---|---|
| Rust 2-backslash (`crates/**/*.rs`) | 222 lines / 69 files | 248 lines / 70 files | +26 lines / +1 file |
| Rust 4-backslash (`crates/**/*.rs`) | 18 lines / 7 files | 26 lines / 9 files | +8 lines / +2 files |
| non-Rust 2-backslash (`*.yml`, `*.yaml`, `*.md`, `*.json` in `crates/`, `examples/`, `docs/src/`, `openspec/specs/`) | 11 lines / 6 files (8 md/yml + 3 JSON) | 12 lines / 7 files (9 md/yml + 3 JSON) | +1 line / +1 file |
| non-Rust 4-backslash (same set) | 0 lines / 0 files | 0 lines / 0 files | 0 |
| `\${` (3-char) everywhere | 0 | 17 lines / 3 files | +17 / +3 |
| `\\${` (4-char) everywhere | 0 | 12 lines / 2 files | +12 / +2 |

Expected-vs-actual: every delta is confined to the allowlist. Rust growth is
`crates/languages/camel-language-simple/src/parser.rs` (scan + doc comment,
2-backslash +6, 4-backslash +1) and its new `tests/template_mode.rs`
(2-backslash +20, 4-backslash +7). Non-Rust growth is the Task 2.1
escape-table/docs lines in `docs/src/languages/simple.md` (`\${` 4 lines);
the 3 JSON lines in `crates/camel-lint/schema/route-schema.json` are
unchanged baseline. All 17 3-char and 12 4-char escape-form hits are in
`parser.rs`, `tests/template_mode.rs`, and `docs/src/languages/simple.md`.
No new hit exists outside the allowlist. Verdict: zero affected PRE-EXISTING
Simple-template fixtures at `eedf01790940791d0a2d03a7fe4d69ebdc8a76f9`, and
no unexplained new hits.

### Spec canon disposition

Canon DOES cover the grammar: `openspec/specs/language-value-boundary/spec.md`,
requirement "Simple template expressions preserve literal text" (line 1387)
owns the template grammar including the unclosed/empty/nested rules, and
requirement "Simple expressions treat whole literals as raw text" (line 1482)
owns the raw-literal rule and the `$$` non-escape. `skip_specs` is NOT used.
The delta MODIFIES both requirements (preserving every existing scenario
header) and ADDS escape scenarios.

### Docs disposition

`docs/src/languages/simple.md` gets the escape table, and the existing claims
it qualifies are updated at the same spots (bless finding: the table must not
contradict the surrounding prose):

- ¶ line 57 ("Text outside a slot stays verbatim") — qualify: verbatim except
  the two escapes defined below.
- ¶ line 63 (raw-text paragraph) — qualify: raw text after escape processing.
- ¶ line 69 (unclosed rule) — qualify: an ESCAPED `\${` never opens a slot
  and never triggers the unclosed error; unclosed means an unescaped `${`
  recognized by the scan.
- New minimal escape table: `\\` → `\`, `\${` → literal `${`, lone `\` stays,
  compatibility break stated.
- Route-file spelling note (Simple source vs route file): the env pass runs
  BEFORE Simple, so a plain `\${env:X}` in a route file still gets its
  `${env:X}` substituted by the env pass — the backslash does not hide the
  token from that pass. In a single-quoted YAML scalar, `\$${env:X}` reaches
  Simple as `\${env:X}` (the env pass turns `$$` into `$`) and then renders
  the literal text `${env:X}`. No DSL or env-pass change is made here.

`docs/src/configuration/env-interpolation.md` received ONE interim sentence
in its "Literal `${...}` workaround" section: authored non-env tokens use the
template-mode `\${` escape, while substituted literals remain deferred to
rc-luew6. Its `$$` statements are untouched, and part B rewrites the section
when the DSL encoder lands.

## Approach

In `parse_template`'s literal scan loop (`parser.rs:276-300`), before the
`${` check, handle backslash:

1. If the remaining source starts with the 3-byte sequence `\${` (backslash,
   dollar, brace): push `${` into `literal`, advance `i` by 3, continue. The
   product is literal text — it never re-enters slot scanning.
2. Else if it starts with `\\` (two backslashes): push `\`, advance `i` by 2,
   continue. (Compat break: authored `\\` collapses.)
3. Else if it starts with a single `\`: push `\`, advance 1 (the next
   character is processed normally). Note: in `\\${header.h}` the live slot
   follows a CONSUMED `\\` pair (case 2 emits one `\`, the scan resumes at
   `${`), not the lone-backslash fallback. The lone-backslash branch can
   never see an opening `${`: case 1 consumes the `\${` sequence first.
4. Trailing `\`: falls out of case 3, stays verbatim.

Backslash is checked first per the mission order; the two patterns share no
prefix ambiguity (`\\$` ≠ `\${` at byte 1). Everything downstream is
untouched: the no-slot branch returns the collapsed `literal`; a completed
slot path pushes `InterpolatedPart::Literal` segments as today; unescaped
unclosed `${` still errors with unchanged byte offsets (offsets are indexes
into the trimmed source; escape consumption does not shift them because
`i` still tracks raw positions).

Predicate mode: zero code change. `$$`: zero code change (template mode
already treats `$` verbatim; the `$$` rule is documented at the DSL env-pass
level).

Evaluator: no change. The escape product is `StringLit` / `InterpolatedPart::
Literal` text — existing rendering applies.

## Affected crates

- `camel-language-simple`: `parse_template` escape layer + tests
  (`tests/template_mode.rs` additions or a new escape test file).
- docs + spec delta (not crates).

## Architecture boundaries

Languages layer only (CONTEXT-MAP.md). Simple's own grammar; NOT MiniJinja
(ADR-0047), NOT route-template JSON-tree substitution (ADR-0008), NOT the DSL
env pass (ADR-0032). Data/control plane untouched. Part B (rc-luew6) will
encode inserted env/arg text into these escapes on the DSL side — no DSL code
here.

## Alternatives considered

- **`\${` only, no `\\` escape**: rejected by ruling 773 — part B must encode
  an env value that itself contains `\` or `${` unambiguously; without a
  backslash escape the encoding is not injective (`NAME=C:\tmp` vs a literal
  backslash before `${`).
- **Escapes inside slot content**: rejected — slot content grammar stays
  verbatim; escapes are an outer-template concept only (probe: slot content
  shares `tokenize` with predicate mode).
- **Escape decode in the evaluator**: rejected — decode at parse time keeps
  `StringLit`/`Literal` segments already-collapsed; the evaluator stays
  byte-identical and part B can mirror the encoder/decoder split cleanly.
