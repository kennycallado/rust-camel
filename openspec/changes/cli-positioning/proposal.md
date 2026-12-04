# Proposal: cli-positioning

bd: rc-72m5g (p2, bug). Raised by the owner 2026-12-04.

## Why

The project's positioning (ADR-0046, epic rc-ca8z) is **a distinct cloud-native
runtime with EIP vocabulary compatibility only — not a drop-in replacement,
not affiliated with Apache Camel**. Apache Camel is a design-inspiration
corpus, not a conformance authority, and "Apache Camel" is an ASF trademark:
an unqualified "interface for Apache Camel" reads as affiliation or
endorsement, which does not exist. It is also factually wrong — the CLI
drives **this** runtime, not Apache Camel.

Against that positioning, five shipped strings claim the CLI (or the
Kubernetes platform integration) *is* "Apache Camel in Rust" / "Apache Camel
Rust":

| file | line | current |
|---|---|---|
| `crates/camel-cli/Cargo.toml` | 7 | `description = "Command-line interface for Apache Camel in Rust"` |
| `crates/camel-cli/src/main.rs` | 38 | `about = "Command-line interface for Apache Camel in Rust"` (shows in `camel --help` and in every hand-copied help excerpt) |
| `crates/camel-cli/README.md` | 3 | same tagline |
| `crates/camel-cli/README.md` | 39 | same tagline, duplicated **inside** the `camel new` options block (hand-inserted drift, recorded in `docs/audits/modules/camel-cli-quality-2026-08-05.md:97` — local, unversioned audit evidence, gitignored) |
| `crates/platforms/camel-platform-kubernetes/Cargo.toml` | 7 | `description = "Kubernetes platform integration for Apache Camel Rust"` |

Note: `crates.io` already publishes the wrong `camel-cli` description at
0.72.0; the correction reaches crates.io only at the next patch release,
which the owner controls. This change cannot and must not bump versions.

## What Changes

Six edits, no more:

1. `crates/camel-cli/Cargo.toml:7` → `description = "Command-line interface for the rust-camel runtime"`.
2. `crates/camel-cli/src/main.rs:38` → `about = "Command-line interface for the rust-camel runtime"`.
3. `crates/camel-cli/README.md:3` → the same sentence.
4. `crates/camel-cli/README.md` `camel new` block → remove the duplicated
   tagline by **regenerating the excerpt from the real `camel new --help`**
   output (no hand-editing), so the block matches the binary at merge
   (re-synced once; no test pins it — see design D2).
5. `crates/platforms/camel-platform-kubernetes/Cargo.toml:7` →
   `description = "Kubernetes platform integration for rust-camel"`.
6. Root `README.md` → one line of trademark hygiene near the intro (not a
   legal essay): rust-camel is an independent project; Apache Camel is a
   trademark of the Apache Software Foundation; this project is not
   affiliated with or endorsed by the ASF.

Plus **one regression test** `crates/camel-cli/tests/help_positioning_test.rs`
(test `help_and_metadata_do_not_claim_apache_camel`): run the real binary
(`env!("CARGO_BIN_EXE_camel") --help`) and assert the output contains
`rust-camel` and does not contain `Apache Camel in Rust`; assert the package
description (`env!("CARGO_PKG_DESCRIPTION")`) satisfies the same rule.

Explicitly excluded: other crates whose docs/lib.rs still say "Apache Camel
Rust" (e.g. `camel-dataformat-protobuf`, `camel-language-js`,
`camel-platform-kubernetes` README/lib.rs) — tracked as bd `rc-e7ev1`
(bug, p2, discovered-from rc-72m5g; also covers the stale Usage block at
`crates/camel-cli/README.md:13-27`), out of this mission's six-edit scope.
No crate/binary renames, no version bumps, no new dependencies, no
`docs/audits/**` or archived-doc edits, no `openspec/specs/**` changes.

## Spec impact

None — metadata/doc accuracy only. `skip_specs: true` is set in
`.openspec.yaml`. No requirement, scenario, or capability surface changes.

## Acceptance criteria

- `camel --help` output contains `rust-camel` and does not contain
  `Apache Camel in Rust` (executed by the regression test).
- `CARGO_PKG_DESCRIPTION` for `camel-cli` contains `rust-camel` and does not
  contain `Apache Camel` (asserted at test time).
- `camel-platform-kubernetes` package description contains `rust-camel` and
  does not contain `Apache Camel`.
- The `camel new` excerpt in `crates/camel-cli/README.md` is byte-identical
  to the real `camel new --help` output and contains no standalone tagline
  line.
- Root README carries the one-line ASF trademark/non-affiliation note near
  the intro, without overclaiming ("official") in either direction.
- The regression test is red on unmodified `main` (old string present) and
  green after the six edits.

## Risk budget

Minimal. All edits are strings in descriptions/help/READMEs plus one test
file. Risks: (a) a consumer greps the crate description — accepted, the
string was wrong; (b) doc-test or help-golden tests pinning the old `about`
string — must be discovered by grep before implementation and updated only
where they literally assert the old claim; (c) the README excerpt
regeneration must use the same feature profile as the declared test lane
(`--no-default-features --features flavor-regular,exec`) so the excerpt
cannot drift from what CI exercises.

Affected crates: `camel-cli` (strings + test), `camel-platform-kubernetes`
(description string only). No runtime behavior changes.
