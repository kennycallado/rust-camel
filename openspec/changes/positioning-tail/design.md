# Design: positioning-tail

## Approach

String-only rewrite plus one source-tree guard test.

1. Reword: a pure substring swap, `Apache Camel Rust` to `rust-camel`, on
   the five lines. Module doc comments (`//!`) and the README block quote
   keep their markup; every other byte is unchanged. rustdoc output and any
   future crates.io description no longer read as affiliation.
2. Guard test `no_module_doc_claims_apache_camel` in
   `crates/camel-cli/tests/`, in the harness style of
   `help_positioning_test.rs` (header doc comment referencing bd rc-y7wug
   and ADR-0046, one `#[test]` function, std-only):
   - Resolve the repo root from `env!("CARGO_MANIFEST_DIR")` (two parent
     directories above `crates/camel-cli`).
   - Walk roots: exactly `crates/` and `docs/src/`. A missing or unreadable
     root fails the test (fail-closed, precedent:
     `camel-core` hexagonal_architecture_boundaries_test).
   - Scan every regular file under the roots. Skip only files that are not
     valid UTF-8. No extension filter (about 2186 files, 33 MiB today —
     cheap). Prune directories named `target` and `.git`.
     `docs/archived/`, `docs/audits/`, and `openspec/` sit outside the
     roots by construction; there is no bare-name prune for them (a crate
     subdirectory with such a name must stay scanned).
   - Match the case-sensitive literals `Apache Camel Rust` and
     `Apache Camel in Rust` line-locally (substring per line).
   - Allowlist matches exact repo-relative paths, compared component-wise,
     never by suffix or directory. Exactly two entries:
     `crates/camel-cli/tests/help_positioning_test.rs` (negative
     assertions — nominative use) and
     `crates/camel-cli/tests/no_module_doc_claims_apache_camel.rs`
     (self-exemption: the file embeds the literals as match patterns).
   - On any remaining hit, fail with the full sorted `path:line` list.
   - Known limits (documented, acceptable): wrapped lines and case variants
     of the claim are not caught. Blind surfaces: `examples/**`,
     `docs/adr/**`, `site/**`, `fuzz/**`, root `*.md` except `README.md`
     (bd rc-0m11p tracks root extension).
3. Landing order (no committed state may be red): the guard is written and
   demonstrated RED against the pre-fix tree in the working tree, then the
   reword turns it GREEN, then guard and reword land in one commit
   (precedent: cli-positioning Task 1.1).

## Affected crates

- `camel-language-js`: doc comment line 1 reword.
- `camel-dataformat-protobuf`: doc comment line 1 reword.
- `camel-platform-kubernetes`: `src/lib.rs:1`, `README.md:3`, `README.md:7`
  rewords.
- `camel-cli`: one new integration test file, no src change.

## Architecture boundaries

No runtime, DSL, component, service, language, or function boundary moves.
Language-plugin and dataformat crates change only their module doc first
line. The guard is a camel-cli integration test with no production code
path; it reads the source tree at test time and adds no dependency.

## Spec impact

Documentation accuracy only; no requirement, scenario, or capability
changes. `skip_specs: true` (precedent: `2026-12-04-cli-positioning`).
