# Proposal: lint-macro-attributes

## Why

`cargo xtask lint-no-deprecated` enforces ADR-0090 (delete, not hide) with two
complementary rules: a declaration rule for `#[deprecated]` and a suppression
rule for `#[allow(deprecated)]` / `#[expect(deprecated)]` (marker + exact-count
ratchet). Both rules run a `syn` AST walk, and `syn` keeps the body of a
`macro_rules!` definition and the tokens of a macro invocation opaque. An
attribute spelled there is invisible to both rules — declaration and
suppression (bd `rc-12g39`). After missions 625/629/631 the ratchet is 1 and
that one site is justified, so a macro body is now the only place a suppression
can still hide. The guarantee has a real hole.

## What Changes

- The visitor overrides `visit_macro`: every `Macro` node (a `macro_rules!`
  definition body, an item-position invocation, a statement or expression
  invocation) gets its token stream walked recursively — every `Group` is
  entered, string literals are never entered.
- Token-level attribute matching: a `#` punct of any spacing (the `#` of an
  inner attribute `#![..]` is `Spacing::Joint` in proc-macro2's fallback
  parser), an optional `!`, and a bracket `Group` whose stream parses as
  `syn::Meta` is classified
  with the same predicates as an AST attribute (declaration, suppression,
  nested `cfg_attr`, raw identifiers, unparsable payloads).
- The marker rule applies unchanged inside macro bodies: the marker line is
  located in raw source lines, which works for a macro body the same way it
  works for an item — no alternative mechanism is needed.
- Findings for macro-body attributes name file and line and state the
  attribute is inside a macro body.
- The mission-625 out-of-scope test and the out-of-scope spec scenario are
  replaced by the scan semantics above; all other scenarios are preserved
  verbatim.
- Affected: `scripts/xtask` only (`lint_no_deprecated.rs`). No new dependency.
  Excluded: `crates/camel-dsl/src/mcp.rs` and `crates/components/camel-component-mcp/**`
  (mission 632 owns them), `.opencode/agents/*`, `.opencode/plugins/fleet.js`,
  `opencode.json`.

## Acceptance criteria

- The `macro_rules! helper` reproduction from bd `rc-12g39` is flagged
  (failing test first).
- Suppressions and declarations inside macro bodies and macro invocations are
  flagged with file, line, and a macro-body note; marked macro-body
  suppressions pass and count against the ratchet.
- No false positive on token-matching macros (`assert_eq!`), string literals,
  the lint's own fixtures, doc comments, or `allow(clippy::deprecated)`.
- The real tree stays at marked count 1 (ratchet unchanged).

## Risk budget

- Acceptable: a widened scan may surface pre-existing macro-body spellings in
  this repo — that is a finding to fix in this change, not to suppress.
- Out of bounds: macro-parameter pass-through (`#[$m:meta]` re-emitted by an
  expansion) is not a concrete spelling; it stays a documented limitation, not
  a scan target. No new dependency, no CLI surface change.

Refs: bd `rc-12g39` (p2), follow-on to missions 625/629/631.
