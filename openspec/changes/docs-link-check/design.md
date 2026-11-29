# Design: docs-link-check

## Approach

Add one xtask module, `scripts/xtask/src/lint_doc_links.rs`, exposed as
`cargo xtask lint-doc-links`. It walks `docs/src/**/*.md` in sorted order with
the shared fail-closed walk helper, parses each page, and returns a report
(files scanned, relative links checked, violations). It is pure file parsing:
`std`, `regex`, `walkdir`, no new dependency, no network, millisecond runtime.

### Link forms

| Form | Meaning | Rule |
|---|---|---|
| `foo.md` | sibling page | resolve from the linking page's directory |
| `./foo.md` | explicit sibling | same as `foo.md`; `.` segments are dropped |
| `../foo/bar.md` | parent directory | `..` pops one page path segment |
| `01.md` | plain filename | same as `foo.md` |
| `foo.md#anchor` | page + heading | file must exist; anchor must be an mdBook id |
| `#anchor` | same page | anchor must be an mdBook id in the linking page |
| `../adr/0102-x.md` | ADR page | target maps to `docs/adr/0102-x.md` |
| `adr/0102-x.md` from a root page | ADR page | same target |
| `https://…`, `mailto:…`, `/site/path` | external / site-absolute | not checked |

### The `.` prefix rule

Targets resolve against the linking page's **book path** (its path relative to
`docs/src`), not against the filesystem root. `./x` and `x` are identical;
each `..` pops one segment. A normalized path that begins with `..` escapes
the book root and is a violation. This is why `../adr/x.md` from
`eip/splitter.md` is valid (`adr/x.md` after popping `eip`) but the same text
from the root-level `sql-transactions.md` is not (`../adr/x.md` cannot pop).

Two target roots exist:

1. `docs/src/<book_path>` — ordinary pages.
2. `docs/adr/<book_path without the leading adr/>` — ADR pages. The
   `mdbook-adrs` preprocessor (`docs/scripts/mdbook-adrs.py`) injects a chapter
   at book path `adr/<file>` for every `docs/adr/` file matching
   `^\d{4}-.*\.md$`, plus a synthetic hub at `adr/index.md`. Only those targets
   are accepted: another file in `docs/adr/` (for example
   `IMPORTANT-FINDINGS-SUMMARY.md`) exists on disk but is not a book chapter, so
   a link to it is a violation. The hub has no source file; it is accepted, and
   its only anchor is `architecture-decision-records`.

`SUMMARY.md` is parsed like any page, so its target base is the book root
(`dirname("SUMMARY.md") == ""`); an entry naming a missing page is a violation.

### Anchor matching

mdBook 0.5.2's ids were probed with a scratch book (headings and rendered ids
compared). The checker reproduces the observed algorithm:

1. Fenced code blocks are blanked first; inline code content stays, because it
   contributes to the id.
2. Inline links/images are replaced by their text; HTML tags are removed.
3. Smart punctuation: a run of two or more `-` and `...` become characters that
   are then dropped.
4. Lowercase; keep Unicode alphanumerics, `-`, `_`, and whitespace; replace
   whitespace with `-`.

Observed examples: `doTry vs route-level error_handler` ->
`dotry-vs-route-level-error_handler`; `` `cache_peek` / stale-on-miss policy ``
-> `cache_peek--stale-on-miss-policy`; `A & B (C)` -> `a--b-c`; `a--b` -> `ab`.
Duplicate headings in one page get `-1`, `-2`, … in document order
(`Consumer`, `Consumer` -> `consumer`, `consumer-1`).

Code masking: fenced blocks and inline code spans are blanked before link
extraction. A link written inside a code example is documentation content, not
a link. HTML comments are blanked too.

### Current-tree probe

On `main` at `f17603e5b`, before the fix: 154 Markdown pages, 1,213 inline
links — 847 relative links, 50 same-page anchors, 316 external or absolute.
Three findings:

- `docs/src/sql-transactions.md:17` -> `../adr/0101-transacted-block-surface.md`
- `docs/src/sql-transactions.md:165` -> `../adr/0099-idempotent-reservation-semantics.md`

Both are root-level pages whose `../` escapes the book; the rendered HTML links
resolve outside the book directory. Fixed here by dropping the `../`.

- `docs/src/architecture/index.md:125` -> `../adr/index.md` is accepted: the
  preprocessor generates that page.

After the fix the tree reports 0 violations. `current_tree_reports_its_real_count`
runs the checker on the real workspace and asserts 0 violations plus two
minima that prove the scan ran: at least 154 pages and at least 847 relative
links. The exact figures are the probe at `f17603e5b`, not pinned values; a new
page or link does not fail the test, a new violation does.

### Wiring

- `AGENTS.md ## QUALITY GATES`: add `lint-doc-links`
  (`cargo xtask lint-doc-links`); rewrite the `doc-guide-test` comment to say it
  runs `mdbook test` and does not check links.
- `.github/workflows/ci.yml`, `quality` job: add the `lint-doc-links` step after
  `lint-context-citations`.
- `PARITY_GATES` in `lint_gate_parity.rs`: map `lint-doc-links` to
  `ci.yml` / `quality` / `lint-doc-links`; update its fixtures and the success
  count from 2 to 3.

## Affected crates

- `xtask` (not published): new lint module, command variant, dispatch, parity
  table entry.
- `docs` (not a crate): two dead links fixed, contributing page updated.
- No runtime, DSL, component, service, language, or API crate.

## Architecture boundaries

Tooling and documentation only. No `camel-*` crate is touched; no public API,
runtime path, or component lane changes. `cargo test -p xtask` and the local
registry sweep are the verification surface.

## Alternatives considered

- `mdbook-linkcheck`: rejected. It adds a binary to the docs toolchain and CI
  install path, needs a network download, and still lives outside the local
  gate registry. The xtask check is dependency-free and testable in-repo.
- `lychee` on sources: rejected. It is a rendered-artifact checker today;
  teaching it source mode would make "is this link valid" depend on the docs
  toolchain being installed.
- The shell pipeline sketched in the `documentation-governance` spec scenario:
  rejected. It cannot check anchors, `SUMMARY.md`, or the escape rule, and it
  skips files with no `.md` suffix.

## Non-goals

- Reference-style links (`[x]: target`), HTML `<a href>` links, link titles,
  and angle-bracket destinations: the tree uses none, and the inline-link
  regex ignores them (for example `docs/src/components/ws-soap.md:557` starts
  `[CXF-014]: …`, which is prose, not a link definition). The tree test fails
  on a false positive.
- Links authored in `docs/adr/**` or outside `docs/`.
- External URL liveness (`lychee` owns that).
