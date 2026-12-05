# Proposal: positioning-tail

## Why

Module doc first lines and crate README lines still claim this runtime is
"Apache Camel Rust". The claim renders in rustdoc and on crates.io as an
affiliation statement. ADR-0046 states: "Apache Camel is a design-inspiration
corpus, NOT a conformance authority." The claim also contradicts the root
README no-affiliation line. bd rc-y7wug (p3), discovered-from rc-72m5g. The
archived cli-positioning design (D4) and bd rc-e7ev1 already list these five
lines; rc-y7wug and the mission order list three of them. Grep on main
`b91d8a533` confirms all five, plus nominative-use sites in the existing CLI
regression test:

- `crates/languages/camel-language-js/src/lib.rs:1`
- `crates/dataformats/camel-dataformat-protobuf/src/lib.rs:1`
- `crates/platforms/camel-platform-kubernetes/README.md:3`
- `crates/platforms/camel-platform-kubernetes/README.md:7`
- `crates/platforms/camel-platform-kubernetes/src/lib.rs:1`

## What Changes

- Reword the five claim lines to name this runtime: a pure substring swap,
  `Apache Camel Rust` to `rust-camel`. Sentence shapes stay; no other byte
  changes.
- Add one guard test, `crates/camel-cli/tests/no_module_doc_claims_apache_camel.rs`,
  with walk roots exactly `crates/` and `docs/src/`. It scans every regular
  file under the roots (skips only non-UTF-8 files), matches the literals
  `Apache Camel Rust` and `Apache Camel in Rust` line-locally, and fails
  with the offending `path:line` list. It prunes `target` and `.git`
  directories; `docs/archived/`, `docs/audits/`, and `openspec/` sit
  outside the roots by construction. Two exact-path allowlist entries:
  `crates/camel-cli/tests/help_positioning_test.rs` (negative assertions,
  nominative use) and the guard file itself (it embeds the literals as
  match patterns).
- Excluded surfaces (guard-blind by documented design; bd rc-0m11p tracks
  extending the roots): `examples/**`, `docs/adr/**` (injected by
  `scripts/mdbook-adrs.py`), `site/**`, `fuzz/**`, root `*.md` except
  `README.md` (the root README carries the trademark disclaimer by design),
  `docs/archived/**`, `docs/audits/**`, `docs/superpowers/**`,
  `openspec/**`, Cargo metadata, versions. No new dependency.

## Affected crates

- `camel-language-js`: doc comment line 1 reword.
- `camel-dataformat-protobuf`: doc comment line 1 reword.
- `camel-platform-kubernetes`: `src/lib.rs:1`, `README.md:3`, `README.md:7`
  rewords.
- `camel-cli`: one new integration test file, no src change.

## Acceptance criteria

- No file under `crates/` or `docs/src/` contains either claim literal,
  except the two allowlisted paths.
- Red-before: the guard fails in the working tree before the reword,
  listing exactly the five lines above and no `help_positioning_test.rs`
  entry. No committed state is red; the guard and the reword land in one
  commit (precedent: cli-positioning Task 1.1).
- Green-after: the guard passes after the reword.
- `openspec validate positioning-tail --type change` stays clean with
  `skip_specs: true` (documentation accuracy only; no requirement changes).

## Risk budget

- In bounds: the five substring swaps, one new test file, doc comments.
- Out of bounds: behavior changes, API changes, dependency changes,
  metadata or version edits, rewording that changes meaning beyond the
  claim.
