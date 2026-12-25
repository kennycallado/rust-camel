# Proposal: wit-full-source-sync

## Why

`crates/camel-wit/wit/camel-all.wit` (published as `camel_wit::FULL_WIT`) declares the
`source` world's contract differently from `camel-source.wit` (`SOURCE_WIT`) under the same
package id `camel:plugin@1.1.0`: `source-host.http-request.body` is `list<u8>` in the merged
file but `stream-body-handle` in the canonical split file, whose `use` clause the merged file
also omits. The host (`camel-component-wasm`) binds the split-file contract (kept identical by
`test_host_wit_matches_canonical`), so the merged document has never matched any rust-camel
host: every non-yanked `camel-wit` release from 0.23.0 up to the release that ships this fix
ships a `FULL_WIT` whose `source` world cannot instantiate (bd rc-vq7b0, probe in design.md).
The crate README still
presents `camel-all.wit` as "canonical merged package", steering external guest authors toward
the broken text. `scripts/check-wit-sync.sh` treats the merged file as canonical, compares
tokens instead of structure, never looks at `camel-source.wit`, and no CI workflow invokes it.

## What Changes

- `camel-all.wit` is corrected to match the split files for every interface and world:
  structure (types, functions, `use` clauses, stability) AND doc comments. The stale pair
  (`http-request.body`, missing `stream-body-handle` use) and the doc-only drift
  (`host` interface, `plugin`/`bean` world docs, `accept-http` wording) are all synced.
- A non-skipping parity test in `camel-wit` (`wit-parser` and `wit-component` as
  dev-dependencies only — the crate stays a zero-runtime-dependency leaf) resolves
  `camel-all.wit` and the three split files as two packages, prints each with
  `wit_component::WitPrinter` (`emit_docs(true)`), and compares the package header plus
  top-level `interface`/`world` blocks keyed by kind+name in both directions (top-level order
  irrelevant; member order significant). On failure it panics once listing all differing
  blocks and their differing lines. It is demonstrated RED against the current files before
  the fix.
- Copy verification stays: the host-copy comparison test is unchanged; the eight example
  `.wit` copies are asserted byte-equal to the canonical split files.
- `camel-wit` README and CONTEXT.md stop calling the merged file canonical, describe the split
  files as the canonical sources, and carry a compatibility notice for `camel-wit` releases
  from 0.23.0 up to the release that ships the fix (stale `FULL_WIT` source contract; how to
  recover).
- `scripts/check-wit-sync.sh` is deleted (no CI or doc references).

Excluded: no `.wit` change outside `crates/camel-wit/wit/` (host copies and example copies are
already correct), no WIT package version bump (classification per ADR-0053 in design.md),
no WIT-001 generation work (evaluated and deferred in design.md), no host or guest code change.

## Acceptance criteria

- Probe evidence recorded: stale-contract guest fails at instantiation with
  "component imports instance `camel:plugin/source-host@1.1.0`, but a matching implementation
  was not found in the linker"; split-file guest passes end-to-end (bd rc-vq7b0 acceptance 1).
- Parity test fails on the pre-fix `camel-all.wit`, naming the `interface source-host` block
  and the differing `body: list<u8>` line (merged) vs `body: stream-body-handle` (split), and
  passes after the fix (acceptance 3, 4).
- Host-copy and example-copy checks pass unchanged (acceptance 5).
- README/CONTEXT.md state the canonical sources and the compatibility notice (acceptance 2).
- `openspec validate wit-full-source-sync --type change --json` passes.

## Risk budget

Low risk: a document correction plus a test. Acceptable: textual churn inside
`camel-all.wit` (docs re-synced). Out of bounds: touching host bindings, bumping
`camel:plugin` package version, generating `camel-all.wit` at build time (WIT-001),
recalling published crates.

Affected crates: `camel-wit` (WIT document, test, dev-dep, docs), `scripts/` (retire one script).

Bd: rc-vq7b0.
