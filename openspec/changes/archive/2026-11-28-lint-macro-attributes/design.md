# Design: lint-macro-attributes

## Approach

The lint's two rules (declaration, suppression) already classify a
`syn::Meta` through three pure predicates: `meta_declares_deprecated`,
`meta_suppresses_deprecated`, and `meta_matches` (nested `cfg_attr`, raw
identifiers, unparsable payloads). The hole is entry: `syn` never descends
into a `TokenStream`, so attributes spelled inside a `macro_rules!` body or a
macro invocation never surface as `syn::Attribute` nodes (bd `rc-12g39`).

**Token scan approach.** Override `visit_macro` in `DeprecatedVisitor` — the
single choke point for every `Macro` node `syn` produces: a `macro_rules!`
definition arrives as `ItemMacro` (path `macro_rules`, tokens = the arms), and
invocations at item, statement, expression, pattern, or type position route
through the same `visit_macro`. The override clones the node's token stream
into a `Vec<TokenTree>` and walks it recursively, entering every
`Group::stream()`. Inside the walk, an attribute spelling is the token
pattern: a `Punct('#')` of any spacing — the fallback parser spells the `#`
of an inner attribute `#![..]` as `Spacing::Joint`, so requiring `Alone`
would re-open the exact escape hatch this change closes — then an optional
`Punct('!')`, then a `Group` with `Delimiter::Bracket` whose stream parses as
one `syn::Meta`. Parsing via `syn::Meta::parse` (not text) means index junk
like `[0]` or `[a, b]` never matches, and classification reuses the existing
predicates verbatim — `cfg_attr` payloads at any depth, raw identifiers, and
the unparsable-payload violation included. A group whose stream is not one
`Meta` is skipped, not an error.

**Line reporting.** The attribute's source line is `#`-punct
`span().start().line`; `scripts/xtask` already enables proc-macro2
`span-locations` (used today by `check_attribute` via `attr.span().start()`),
and fallback spans are line-exact against the original source string. The
snippet is the trimmed source line as today, with a suffix naming the
location: `[attribute inside a macro body]`. Declarations keep their bare
snippet plus the suffix; unmarked suppressions keep `REMEDY` plus the suffix;
an unparsable `cfg_attr` inside a macro body keeps its suffix plus the
macro-body note. A `Meta` that never parses (matcher junk) yields no finding.

**Marker semantics inside macro bodies.** The same marker rule applies
unchanged: a `// allow-deprecated: <reason>` line comment with a non-empty
reason on the attribute's first source line or the comment-only line directly
above it. No alternative is needed, because marker adjudication
(`own_marker` / `above_marker`) never touches the AST — it is a line scan of
raw source with the block-comment/string scanner, and those two lines exist
inside a macro body exactly as they exist in front of an item. Proof it is no
silent escape hatch: an unmarked macro-body suppression is still a violation
(the "A suppression inside a `macro_rules!` body is flagged" scenario), a
marked one passes and increments the exact-count ratchet (the "A marked suppression
inside a macro body passes and counts" scenario), and a marker line still
claims exactly one suppression through `used_markers`. Marking a macro-body suppression therefore cannot hide it from
the count.

**False-positive guard.**

- *String literals*: `TokenTree::Literal` is never entered; a string that
  spells `#[allow(deprecated)]` stays invisible token-level, not text-level
  (the "An attribute text inside a string literal in a macro body stays
  invisible" scenario).
- *Token-matching macros (`assert_eq!`)*: invocation tokens carry no
  `#` + bracket-`Meta` pattern; nothing is flagged.
- *The lint's own fixtures*: the file's fixture strings stay literal; the
  whole-tree run (`lint_own_fixtures_do_not_self_flag_after_macro_scan`)
  proves the widened scan finds nothing in the real repo beyond ratchet 1.
- *Doc comments*: proc-macro2's fallback renders a doc comment as
  `#` `[doc = "..."]`; path `doc` matches no predicate, and the rendered
  string is a `Literal` inside the group, never entered.
- *`allow(clippy::deprecated)`*: the nested path `clippy::deprecated` has two
  segments, so `path_is` (via `get_ident`) is false — the existing predicate
  already rejects it; the "A clippy-namespaced allow inside a macro body is
  not a suppression" scenario pins it inside a macro body.
- *Matcher patterns (`#[$m:meta]`)*: `$m : meta` does not parse as `Meta`;
  skipped. A macro that re-emits a meta parameter (`#[$m]`) carries no
  concrete spelling in source and stays out of scan scope — a documented
  limitation, not a hole this change widens: the invocation site still shows
  the concrete spelling only when the author spells it as tokens there.
- *Staying opaque (limitation, not a false positive)*: the tail of a
  `Verbatim` item and the arguments of attributes other than `cfg_attr` are
  token streams the AST walk does not enter; the macro token scan does not
  extend there.

**Real-tree effect.** The widened scan must find nothing new in this repo:
the marked count stays 1 (ratchet file unchanged). If it surfaces a site, the
site is deleted in this change, never suppressed.

## Affected crates

- `scripts/xtask`: `lint_no_deprecated.rs` visitor + tests; module doc and the
  mission-625 out-of-scope test replaced. No other file. No new dependency.

## Architecture boundaries

Dev-tooling only (`scripts/`). No Runtime, DSL, Components, Services,
Languages, or Functions surface changes; data/control plane untouched.
ADR-0090 (delete, not hide) is the policy being closed off; the tool change
enforces it uniformly across item and macro-token positions.

## Alternatives considered

- *Text regex over macro bodies*: rejected — it would flag string literals and
  prose, exactly the false positives the requirement forbids; the lint already
  moved off text matching for this reason.
- *Override `visit_item_macro` instead of `visit_macro`*: rejected — it misses
  statement/expression invocations and double-scans when the default descent
  also reaches `visit_macro`; the single `visit_macro` override covers all
  node shapes with no double count because `syn` never re-enters tokens.
- *Expand macros with a full proc-macro host*: rejected — new dependency and
  runtime, far outside the risk budget; token-level spelling is the
  requirement's stated scope.
- *Require markers to sit outside the macro body*: rejected — the line-based
  rule already works inside bodies; an outer-only rule would flag correct
  existing styles and add nothing.
