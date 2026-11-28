# Design: scan-state-correctness

## Approach

One state machine, two consumers. All changes live in `scripts/xtask/src/`.

### 1. `ScanState::BlockComment(usize)` (bd rc-1vwdr)

The unit variant becomes `BlockComment(usize)`, the nesting depth.

- Entering `/*` in `Normal` → `BlockComment(1)`.
- Inside `BlockComment(d)`: another `/*` → `BlockComment(d + 1)`; a `*/` →
  `BlockComment(d - 1)`, and only `d - 1 == 0` returns to `Normal`.
- Depth persists across lines like every other multi-line state.
- A token between an inner close and the outer terminator — inside
  `/* /* inner */ still comment */` — stays in comment context; the
  comment closes only at the outer `*/`.
- `/*/` therefore stays unterminated (matches Rust).
- `ScanState` keeps `#[derive(Debug, Clone, Copy, PartialEq)]`; a tuple
  variant supports all of them, and the `== ScanState::Normal` comparisons
  in `TestScopeTracker::in_normal_context` are unaffected.

### 2. Lifetime vs char literal (bd rc-t8scv)

The apostrophe rule becomes: the `'` opens a **lifetime** (scanner stays in
`Normal`) iff the next character starts a Rust identifier —
`c.is_alphabetic() || c == '_'` (stable `std`, no new dependency; a
near-superset of `XID_Start` — it accepts non-ASCII names like `'αβ` and
differs from `XID_Start` only on a few exotic code points) — **and** the
character after it is neither `'` (a one-char literal `'x'`) nor `\` (an
escape `'\n'`, `'\u{...}'`, `'\''`). Otherwise it is a `CharLit`. ASCII
lifetimes (`'a`, `'static`, `'_`) keep their existing classification;
`'🦀'` is a char literal because emoji is not alphabetic.

### 3. One implementation (dedupe)

Today two scanners carry the literal/comment machine: the shared
`scan_state::scan_line` and an inline index-based duplicate inside
`analyze_unsafe_line` (`lint-unsafe-safety`, `main.rs`). `lint_no_deprecated`
has **no** inline machine — it already calls `scan_line` via
`line_start_states` / `line_comment_start`; it only carries a stale
limitation comment naming bd rc-1vwdr, which this change removes.

Dedupe design:

- `scan_state` gains the public token-event scanner
  `scan_line_events(line, state, on_event)` with
  `enum ScanEvent<'a> { Brace(Brace, usize), Ident(&'a str, usize),
  LineComment(usize, &'a str) }`. Event columns are char indices (matching
  the `UnsafeSite.col` / `LineComment.col` consumers); slicing inside the
  scanner uses byte offsets and derives emitted columns via
  `line[..byte_col].chars().count()`, so non-ASCII lines stay on char
  boundaries. It owns the
  entire state machine — strings, char literals, raw strings, line
  comments, nested block comments, lifetime rule.
- `scan_line(line, state, on_brace)` stays with its current signature and
  becomes a wrapper that forwards to `scan_line_events` and keeps only
  `Brace` events. All existing callers (`TestScopeTracker`,
  `lint_no_deprecated`, existing tests) are untouched.
- `analyze_unsafe_line` drops its inline match and consumes
  `scan_line_events`: `Brace` → its own `depth`; `Ident("unsafe")` →
  existing `is_raw_ident` / `classify_unsafe` checks (lint semantics, not
  lexical context, stay local); `LineComment` → existing `LineComment`
  capture. Its `raw_string_opener` helper is deleted; raw-string opening
  is the shared machine's `'r'`-lookahead rule. Behavioral deltas of that
  switch affect only sources that are not valid Rust (an identifier ending
  in `r` directly followed by a `"`), where both spellings are already
  undefined territory.
- `Ident` events cover ASCII runs only, as today: a run starts at an ASCII
  letter or `_` and continues over ASCII alphanumerics and `_`. Processing
  stays per character. At every `r` in `Normal` the existing raw-string
  check runs first; if it opens a raw string, the current run ends before
  that `r` and the state becomes `RawStr`, so `br"` / `cr"` stay raw
  strings. `LineComment(col, text)` carries the char column of `//` and the
  text after `//`. The `scan_line` brace output stays identical to today
  apart from the nesting and lifetime fixes.
- The prescribed test `shared_and_inline_scanners_agree_on_the_same_source`
  pins the agreement on a fixture that mixes literals, comments (nested),
  lifetimes (ASCII and non-ASCII), raw strings and `unsafe` tokens: the
  brace events `scan_line` reports and the depth deltas
  `analyze_unsafe_line` records over the same lines must agree one-for-one.
  If a duplicate had to stay, this test is the pin; after the dedupe it
  pins that the only remaining consumer of the machine sees the same
  context as the wrapper.

### Contract safety

No lint's verdict contract changes: the fixes only stop mis-classifying
comment/literal context. The gate evidence is the four real-tree lint runs
(`lint-no-deprecated`, `lint-cancel-tokens`, `lint-unsafe-safety`,
`lint-test-sleep`) whose counts are recorded before and after — none may
move.

## Spec home

`openspec/specs/allow-deprecated-ratchet/spec.md` already owns the marker
rule ("Marker text inside a string literal or inside a block comment is not
a marker", line 44). The delta MODIFIES that requirement, restating it in
full with one added paragraph (nesting and lifetime rules) and five added
scenarios: nested block comment (multi-line),
token after an inner terminator (single line), marker directly after a
nested block comment, marker-shaped text after a non-ASCII lifetime stays a
string, and a suppression after a non-ASCII lifetime still takes a marker.
No canonical scenario mismatch was found (the existing
`/*x*/`-adjacency scenarios stay true under depth tracking); no `TBD`
Purpose exists to replace.

## Affected crates

- `xtask` (`scripts/xtask/src/{scan_state.rs, main.rs, lint_no_deprecated.rs}`): only crate touched. No new dependency.

## Architecture boundaries

Tooling only (`scripts/xtask`). No Runtime / DSL / Component / Service /
Language / Function code changes; mission 634's lanes
(`crates/components/camel-sql/**`, `crates/camel-core/src/**`) are not
touched.

## Phases

Single-phase change: one coherent slice (state machine + consumers +
tests + spec delta).
