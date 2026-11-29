# Proposal: docs-link-check

## Why

Mission 652 probed the docs gate: appending a deliberately broken relative link
to `docs/src/**` and running `mdbook build docs` exits 0. `docs/book.toml`
configures no link checker, and mdBook 0.5.2 does not warn about a missing
relative target either. The `doc-guide-test` gate (`cd docs && mdbook test`)
therefore cannot see a dead link; any page can rot silently. bd `rc-onryk`
records the finding.

The only current link check is `lychee --offline` in `docs.yml`, after the
book is built and the Pages artifact is assembled. That is a post-build check
of rendered HTML, not an authoring check, and it needs the docs toolchain. The
local gate registry has no link integrity gate at all.

Probing the tree under docs/src today (154 pages, 1,213 inline links) finds two
real dead links, both from the root-level `sql-transactions.md` page into the
ADR directory. They are fixed in this change.

## What Changes

- New `cargo xtask lint-doc-links` command. Pure file parsing: no network, no
  new dependency, deterministic output, exits 1 on any violation.
- It checks every relative inline Markdown link authored under `docs/src/**`,
  every same-page `#fragment`, and every `SUMMARY.md` entry:
  - target file must exist under `docs/src/`, or under `docs/adr/` for ADR
    links published by the `mdbook-adrs` preprocessor (`adr/index.md` is a
    preprocessor-generated page and is accepted without a source file);
  - `#fragment` must match an mdBook heading id in the target page;
  - a target that normalizes above the book root is a violation;
  - links inside fenced or inline code, external schemes, and site-absolute
    paths are not checked.
- `AGENTS.md ## QUALITY GATES` gains `lint-doc-links`; the `doc-guide-test`
  entry says what it actually checks. `.github/workflows/ci.yml` gains the
  matching `quality` job step.
- `lint-gate-parity` maps the new gate to that step (checked set 2 -> 3), so
  registry/workflow drift fails.
- Fix `docs/src/sql-transactions.md` lines 17 and 165: `../adr/...` from a
  root-level page resolves above the book root; drop the `../`.
- `docs/src/contributing.md` states the new check in the documentation
  workflow.

Explicitly excluded:

- No `mdbook-linkcheck` or any external binary. A new CI tool would need an
  install step and a network dependency; the xtask check is local and pinned.
- No scan of `docs/adr/**` link authors; the requirement scopes link integrity
  to `docs/src/**`.
- No external-URL checking; `lychee` keeps that role.
- No change to `docs.yml`.

## Acceptance criteria

- `cargo test -p xtask` covers the six prescribed cases: missing target file
  (including a `docs/adr/` file the preprocessor does not publish), missing
  anchor, valid links and anchors, SUMMARY entry to nowhere, path escaping the
  book root, and the current tree (0 violations, with minima of 154 pages and
  847 relative links proving the scan ran).
- `cargo xtask lint-doc-links` exits 0 on the fixed tree and reports 0
  violations; the current-tree unit test fails if new breakage appears.
- The checker exits 1 and names `file:line` and the target for each violation.
- `cargo xtask lint-gate-parity` reports 3 gates in parity.
- `bash scripts/gates-lanes-test.sh` and `bash scripts/gates-local.sh` exit 0.
- `mdbook build docs` and `mdbook test docs` exit 0.
- `openspec validate docs-link-check --type change --json` passes.

## Risk budget

The checker is a text parser, not a CommonMark implementation. Risk: a valid
link form it cannot parse (reference-style links, HTML anchors, titles) is
either skipped or misread. Mitigation: the current tree contains only inline
links of the handled forms; unsupported forms are documented as non-goals in
`design.md`, and the tree test fails loudly on any false positive. Risk of
scope creep into general Markdown linting is out of bounds.
