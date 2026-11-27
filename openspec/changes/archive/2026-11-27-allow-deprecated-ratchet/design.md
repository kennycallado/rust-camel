# Design: allow-deprecated-ratchet

## Approach

Extend `scripts/xtask/src/lint_no_deprecated.rs` with the mechanism that
`lint_test_sleep.rs` uses: an inline marker plus a ratchet file in
`scripts/xtask/`. ADR-0090 is the governing decision.

### Probe conclusions (2026-11-27)

- **Walk scope.** `lint_no_deprecated` walks `crates/` and `bridges/`, where
  all four suppressions are. bd `rc-2y2fz` tracks a wider walk.
- **Marker parsing.** `lint_test_sleep.rs` accepts `// allow-test-sleep:` on
  a spanned line, with non-whitespace text after the colon.
  `lint_no_env_mutation_unguarded.rs` accepts a marker on the line above a
  site.
- **Ratchet file.** `read_ratchet_max` parses the first non-empty line that
  does not start with `#` as an integer.

### Decisions

1. **Matching.** `path_is` compares one identifier. A raw identifier
   (`r#deprecated`) is the same identifier. `meta_matches` runs a leaf
   predicate on an attribute and on the payload of each nested `cfg_attr`, at
   any depth. The condition of a `cfg_attr` ends at the first top-level
   comma. `syn` parses the payload after it, so a `<` inside an item is not
   a separator. When a payload does not parse, `meta_matches` returns `None`
   and the lint reports the attribute: it cannot check it. The visitor also
   reads the leading outer attributes of a node that `syn` keeps as tokens
   (`Item::Verbatim`, `ForeignItem::Verbatim`, `ImplItem::Verbatim`,
   `TraitItem::Verbatim`, `Expr::Verbatim`). The leaves are
   `meta_declares_deprecated` (path `deprecated`) and
   `meta_suppresses_deprecated` (`allow` or `expect` that lists the bare path
   `deprecated`). `clippy::deprecated` is not a match. The declaration check
   and the suppression check run independently. An attribute that a macro
   body spells is out of scope, because the scan is an AST walk (bd
   `rc-12g39`). The `expect` form is a scope addition from the spec blessing
   (finding 3).
2. **Marker.** A valid marker is a line comment in code context that starts
   with `// allow-deprecated:` and has non-whitespace text after the colon.
   `scan_state::scan_line` gives the scanner state at the start of
   each line. A leading byte-order mark is removed first. A shebang line is
   not scanned, so the line after it starts in `Normal`. `line_comment_start` tests each `//` one position at a time,
   so a `//` that overlaps the end of a block comment hides nothing. The
   shared scanner does not track nested block comments (bd `rc-1vwdr`). A
   marker there still counts against the ratchet, so the gate cannot pass
   on it. A suppression takes the first free marker of two positions:
   - a marker on the first source line of the attribute;
   - a marker on the comment-only line directly above that line.

   A doc comment is not a marker. One marker line belongs to one
   suppression (`used_markers`). A suppression with no free marker is a
   violation.
3. **Counting.** The marked count is the number of marked suppressions.
   Violations do not add to it. The lint does not compare locations, so a
   moved marked site passes.
4. **Result order.** `lint_no_deprecated(workspace_root)` keeps its signature
   `Result<Vec<Violation>, String>` and returns in this order:
   1. `Err` for a walk error or a parse error.
   2. `Ok(violations)` when the walk found a violation.
   3. `Err` when the ratchet file is missing, holds no integer line, or holds
      more than one data line. The message names the file.
   4. `Err` when the marked count differs from the ratchet value, with one of
      these messages (`{path}` is the ratchet file, `{n}` the marked count,
      `{m}` the ratchet value):
      - Above: `{path}: suppressions: {n}; ratchet value: {m}. Remove the new suppression (ADR-0090: delete, not hide), or raise the value in that file only under an approved bd issue.`
      - Below: `{path}: suppressions: {n}; ratchet value: {m}. Stale ratchet: shrink the file to {n}.`
   5. `Ok([])` when the marked count equals the ratchet value.

   The ratchet read comes after the walk, so `walk_error_is_error_not_ok`
   needs no change. Each path that is not `Ok` exits 1.
5. **Code shape.** `scan_src` returns all violations and the marked count.
   `lint_no_deprecated_src` returns the violations only.
6. **Ratchet file.** `scripts/xtask/ratchet-allow-deprecated.max` has a
   comment header and one data line, the value `4`.
7. **Command output.** A suppression violation carries its remedy in the
   snippet: `<source line> [needs // allow-deprecated: <reason> on the attribute's first source line or on the comment-only line directly above it, with a non-empty reason; one marker line per suppression, the own-line marker first]`.
   `main.rs` prints no global remedy line. The header becomes
   `lint-no-deprecated VIOLATIONS ({} found):`. The module doc and the clap
   doc comment of `LintNoDeprecated` use the same words.

### Marker text at the four sites

Task 2.1 in `tasks.md` has the marker text. Three reasons say "seeded
suppression" (bd `rc-rgajy`).

## Affected crates

- `xtask`: logic, tests, ratchet file, and doc comment.
- `camel-processor`: one comment line in `src/lib.rs`.
- `camel-test`: two comment lines in `src/harness.rs`.
- `camel-component-mcp`: one comment line in
  `tests/server_resource_dispatch_test.rs`.

## Architecture boundaries

The change is private build tooling. The Runtime, DSL, Components, Services,
Languages, and Functions code do not change.

## Alternatives considered

- **Path allowlist.** Fails when a site moves. The mission order names the
  marker mechanism.
- **Ceiling ratchet.** `lint-test-sleep` passes below its ceiling. That slack
  permits a new suppression without a diff on the ratchet file.
