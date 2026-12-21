# Proposal: validator-dead-helper

## Why

`XsdBridgeBackend::schema_id_for(xsd_bytes) -> SchemaId`
(`crates/components/camel-validator/src/xsd_bridge.rs:343`) is a
production-public helper that computes the **retired legacy root-only cache
key** (`xsd-<sha256 of the root XSD bytes>`). Milestone 3.3 of
`361-cxfsoap` replaced the schema id with the full-set cache key
(`schema_set.rs` `discover_schema_set(...).cache_key()`), but the helper was
left behind. Its only caller today is the test
`changed_child_yields_new_cache_key` (`xsd_bridge.rs:2687`), which asserts the
new id is *not* the legacy root-only hash. Keeping a public, discoverable
helper for the retired key invites re-use of the root-only key — the exact
regression the 3.3 migration retired (a root-only key would miss
child-only edits, silently reusing a stale compiled schema set). bd: **rc-fu5ie**.

## What Changes

- Remove the production `XsdBridgeBackend::schema_id_for` helper from
  `xsd_bridge.rs`.
- Remove the now-orphaned top-level `use sha2::{Digest, Sha256};` import in
  `xsd_bridge.rs` (the helper was its only user in that file; `sha2` and `hex`
  remain workspace deps via `schema_set.rs`).
- Preserve the test's "not the legacy root-only hash" assertion by computing
  the legacy SHA-256 inside the test module with a test-private helper and a
  function-local `use sha2::{Digest, Sha256};`.
- No runtime behavior change: production code paths are untouched except for
  deleting a function no production code calls. Removing the `pub fn` is a
  source-breaking change for downstream users of the public `XsdBridgeBackend`
  type (`lib.rs` re-exports the module); accepted as retired-by-design
  migration-residue cleanup with zero non-test callers in-repo.

Explicitly excluded: any change to `schema_set.rs` cache-key semantics, the
native XML bridge, `openspec/specs/` canon (no requirement names
`schema_id_for` or the legacy root-only hash — audit in `design.md`), docs
(no doc cites it), and any other crate.

## Acceptance criteria

- `grep -rn schema_id_for crates/` returns **zero matches** after the change
  (the legacy-hash computation lives under its own name).
- `grep -n legacy_root_only_hash crates/components/camel-validator/src/xsd_bridge.rs`
  shows exactly one definition (inside `mod tests`) and one call site (the
  `changed_child_yields_new_cache_key` assertion).
- `changed_child_yields_new_cache_key` still asserts the full-set cache key
  differs from the legacy root-only hash of the unchanged root bytes.
- `cargo test -p camel-component-validator` green;
  `cargo clippy -p camel-component-validator --all-targets -- -D warnings`
  green (no unused-import warnings).
- `openspec validate validator-dead-helper --type change --json` passes.

## Risk budget

Minimal risk: deleting a public-but-dead function and moving a hash
computation from production code into a test helper. Out of bounds: changes to
cache-key formats, the schema-set discovery algorithm, bridge RPC contract, or
any crate other than `camel-component-validator`. Public-API note: removing a
`pub fn` is a (breaking) API change, but the helper is retired-by-design and
has zero non-test callers in-repo; it was retained only as migration residue.
