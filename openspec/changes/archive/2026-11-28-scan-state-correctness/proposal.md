# Proposal: scan-state-correctness

## Why

The shared xtask line scanner (`scripts/xtask/src/scan_state.rs`) mis-reads
Rust lexical context in two ways, so a lint's verdict can depend on how the
source is *spelled* — exactly the defect class the ratchet gates must be
immune to.

1. **Nested block comments (bd rc-1vwdr).** `ScanState::BlockComment` is a
   unit variant, so the scanner closes a block comment at the first `*/` and
   ignores Rust's nesting. A token after an inner `*/` (a brace, a line
   comment) is treated as code context. Two scanners carry the variant:
   `scan_state::scan_line` (used by `lint-cancel-tokens` and the marker rule
   of `lint-no-deprecated`) and an inline duplicate in
   `lint-unsafe-safety` (`analyze_unsafe_line` in `main.rs`).
2. **Non-ASCII lifetimes (bd rc-t8scv).** Char-literal vs lifetime
   detection uses `next.is_ascii_alphanumeric()`. A legal non-ASCII lifetime
   name (e.g. `fn f<'αβ>()`) makes the scanner take the apostrophe as the
   opening quote of a char literal; the scanner desynchronises for the rest
   of the line and a following string literal's content counts as code.

## What Changes

- `ScanState::BlockComment` carries nesting depth; a block comment closes
  only when depth returns to zero: a token between an inner close and the
  outer terminator (e.g. inside `/* /* inner */ still comment */`) stays in
  comment context, and the comment closes only at the outer `*/`.
- Lifetime vs char literal is decided by whether the next character starts
  a Rust identifier (a Unicode alphabetic character, plus `_` for the
  anonymous lifetime), not `is_ascii_alphanumeric`. Real char literals (`'\n'`,
  `'x'`, `'\u{1F600}'`, `'\''`) stay char literals.
- One state machine: `scan_state` exposes a token-event scanner
  (`scan_line_events`); `scan_line` becomes a thin wrapper; the inline
  scanner inside `analyze_unsafe_line` consumes the shared events instead
  of duplicating the literal/comment state machine. `lint_no_deprecated`
  already calls the shared functions; its stale limitation comment is
  removed.
- No behaviour change to any lint's *contract* — lexical context only.

## Acceptance criteria

- All six prescribed tests pass (nested comment, inner-terminator context,
  non-ASCII lifetime, char-literal forms, ASCII lifetimes, shared-vs-inline
  agreement).
- `cargo xtask lint-no-deprecated`, `lint-cancel-tokens`,
  `lint-unsafe-safety`, `lint-test-sleep` report unchanged counts on the
  real tree before and after the change.
- Canonical spec `allow-deprecated-ratchet` gains scenarios for nested
  block comments and non-ASCII lifetimes.

## Risk budget

- In scope: `scripts/xtask/src/**` only (scan_state.rs, main.rs,
  lint_no_deprecated.rs comments), plus openspec delta for
  `allow-deprecated-ratchet`.
- Out of bounds: any lint contract change, new dependencies,
  `crates/components/camel-sql/**`, `crates/camel-core/src/**` (mission 634
  owns them), `.opencode/agents/*`, `.opencode/plugins/fleet.js`,
  `opencode.json`.
- Known pre-existing quirk kept as-is: an identifier ending in `r`
  directly followed by a string literal mis-classifies in the shared
  scanner (not valid Rust; both scanners behave identically after the
  dedupe).

## Affected crates

- `xtask` (scripts/xtask): the only crate touched. bd: rc-1vwdr, rc-t8scv.
