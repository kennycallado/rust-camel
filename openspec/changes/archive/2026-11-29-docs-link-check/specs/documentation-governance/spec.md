## MODIFIED Requirements

### Requirement: Guide builds and links resolve

The system SHALL build the complete mdBook without errors AND verify that every
relative Markdown link authored under `docs/src/**` resolves to an existing
file. mdBook 0.5.2 exits 0 and emits no broken-link warning for a missing
relative target, so `mdbook build` and `mdbook test` alone cannot enforce this;
`cargo xtask lint-doc-links` SHALL be the enforcement point, run from the
`lint-doc-links` entry in `AGENTS.md ## QUALITY GATES` and from the `quality`
job in `.github/workflows/ci.yml`.

The checker SHALL:

- resolve a target against the linking page's book path, treating `.` and `..`
  as page-path segments (`./page.md` and `page.md` are equivalent);
- accept a target that exists under `docs/src/`, the preprocessor-generated
  `adr/index.md`, and an ADR target `adr/<file>` where `<file>` matches
  `^\d{4}-.*\.md$` and exists under `docs/adr/` (other files in `docs/adr/`
  are not published by the preprocessor and are a violation);
- reject a target that normalizes above the book root;
- reject a `#fragment` that does not match an mdBook heading id in the target
  page, using mdBook's lowercase, punctuation-stripping, whitespace-to-hyphen
  algorithm with `-N` suffixes for duplicate headings;
- treat every `SUMMARY.md` entry as a link from the book root and reject an
  entry whose page does not exist;
- ignore external schemes (`https:`, `mailto:`, …), site-absolute paths
  (`/…`), and links inside fenced or inline code.

On a clean tree it SHALL exit 0. On any violation it SHALL exit 1 and print
`<page>:<line>  <reason>: <target>` for each violation, so the finding is
actionable without a second tool.

#### Scenario: Full guide build

- **GIVEN** all pages and anchors are in place
- **WHEN** `mdbook build docs` runs
- **THEN** it exits 0

#### Scenario: user browses routing EIPs

- **GIVEN** the EIP hub page at `eip/index.md`
- **WHEN** the user reads the Routing family section
- **THEN** all seven routing patterns appear as links to dedicated pages
- **AND** each page includes at least one `{{#include}}` from a compiled example

#### Scenario: Content-Based Router example compiles

- **GIVEN** the `examples/content-based-router/` directory
- **WHEN** `cargo build -p content-based-router` runs
- **THEN** the build succeeds with zero errors

#

#### Scenario: user reads Marshal and Unmarshal page

- **GIVEN** the `eip/marshal-unmarshal.md` page
- **WHEN** the user reads the include blocks
- **THEN** the page shows marshal from `examples/marshal-csv/` AND unmarshal from `examples/marshal-unmarshal/`
- **AND** the prose explains the serialization format parameter

#### Scenario: user reads Poll Enrich page

- **GIVEN** the `eip/poll-enrich.md` page
- **WHEN** the user reads the include block
- **THEN** the page shows poll enrichment from `examples/file-pollenrich/`
- **AND** the prose explains how the consumer polls a resource and the default `UseEnrichedBody` strategy replaces the exchange body with the polled result


## Requirement: EIP catalog covers tier-1 transformation patterns

The guide SHALL document three transformation EIP pages with include-backed example regions: Convert Body, Marshal/Unmarshal (consolidated), and Poll Enrich. The Marshal/Unmarshal page SHALL include from both `examples/marshal-csv/` and `examples/marshal-unmarshal/`. The Poll Enrich page SHALL include from `examples/file-pollenrich/`.

#### Scenario: Missing target file fails the gate

- **GIVEN** a page under `docs/src/` containing `[x](missing.md)` where
  `missing.md` does not exist
- **WHEN** `cargo xtask lint-doc-links` runs
- **THEN** it exits 1 and names the page, the line, and `missing.md`

#### Scenario: Missing anchor fails the gate

- **GIVEN** a page linking `[x](other.md#removed)` where `other.md` exists but
  has no heading whose mdBook id is `removed`
- **WHEN** `cargo xtask lint-doc-links` runs
- **THEN** it exits 1 and names the missing anchor and the target page

#### Scenario: SUMMARY entry pointing at a missing page fails the gate

- **GIVEN** `docs/src/SUMMARY.md` lists `[Page](missing.md)` and no
  `docs/src/missing.md` exists
- **WHEN** `cargo xtask lint-doc-links` runs
- **THEN** it exits 1 and names the `SUMMARY.md` line and `missing.md`

#### Scenario: Valid relative links and anchors pass

- **GIVEN** pages that use `page.md`, `./page.md`, `page.md#heading`,
  `../adr/0001-example.md`, `adr/index.md`, and `#same-page-heading`, where
  every target file exists and every anchor matches an mdBook heading id
- **WHEN** `cargo xtask lint-doc-links` runs
- **THEN** it exits 0 and reports zero violations

#### Scenario: Relative path escaping the book root fails the gate

- **GIVEN** a root-level page linking `[x](../adr/0001-example.md)`, whose
  normalized book path is `../adr/0001-example.md`
- **WHEN** `cargo xtask lint-doc-links` runs
- **THEN** it exits 1 and reports that the path escapes the book root

#### Scenario: Current tree is clean

- **GIVEN** the repository tree at this change
- **WHEN** `cargo xtask lint-doc-links` runs
- **THEN** it exits 0 with zero violations. The
  `current_tree_reports_its_real_count` test asserts exactly that, plus the
  minima that prove the scan ran: at least 154 pages and at least 847 relative
  links. The exact probe figures (154 / 847) describe the tree at
  `f17603e5b`; they are not pinned, so adding a page or a link does not fail
  the test. A new violation does.
