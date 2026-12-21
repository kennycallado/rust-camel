# Tasks: validator-dead-helper

## camel-component-validator

### Task 1.1: Remove dead `schema_id_for` helper; rebuild legacy hash as test-private helper

**Files:**
- `crates/components/camel-validator/src/xsd_bridge.rs` (modified)

**Steps:**
1. In `crates/components/camel-validator/src/xsd_bridge.rs`, inside `#[cfg(test)] mod tests` (line ~716), add a test-private helper directly in `mod tests` (top level of the module, before its nested `mod` declarations):
   ```rust
   /// Legacy root-only cache key (retired by milestone 3.3 of 361-cxfsoap).
   /// Kept test-private so the regression assertion can prove the full-set
   /// cache key is not this retired root-only hash.
   fn legacy_root_only_hash(xsd_bytes: &[u8]) -> String {
       use sha2::{Digest, Sha256};
       let mut hasher = Sha256::new();
       hasher.update(xsd_bytes);
       format!("xsd-{}", hex::encode(hasher.finalize()))
   }
   ```
   The `use sha2::{Digest, Sha256};` is function-local (ADR-0091 locally-scoped trait imports); the production top-level import is removed in step 3, so no glob leak through `use super::*;`.
2. Delete the production helper (lines ~343-347):
   ```rust
   pub fn schema_id_for(xsd_bytes: &[u8]) -> SchemaId {
       let mut hasher = Sha256::new();
       hasher.update(xsd_bytes);
       format!("xsd-{}", hex::encode(hasher.finalize()))
   }
   ```
   Do not leave a stub, `#[deprecated]` marker, or `#[cfg(test)]` replacement on the production type.
3. Delete the now-orphaned top-level `use sha2::{Digest, Sha256};` import (line 14 of the same file). `sha2` and `hex` stay in `Cargo.toml` — `schema_set.rs` uses both.
4. In test `changed_child_yields_new_cache_key`, replace the call `XsdBridgeBackend::schema_id_for(&root_bytes)` (~line 2687) with `legacy_root_only_hash(&root_bytes)`. Do not alter any other assertion, message, or setup in the test.
5. Verify order-of-edit completeness: after steps 2-4 the file must contain zero occurrences of `schema_id_for` (run `grep -rn schema_id_for crates/` — expect exit 1 / no matches).
6. Run from the worktree with `CARGO_TARGET_DIR=/home/shared/tmp/validator-dead-helper/target` and `TMPDIR=/home/shared/tmp`:
   `cargo fmt --check --all`, then
   `cargo clippy -p camel-component-validator --all-targets -- -D warnings`, then
   `cargo test -p camel-component-validator`.
   Fix any failure attributable to these edits and re-run until green.

**Tests:** (executable spec — name, arrange, act, assert)
- `changed_child_yields_new_cache_key` (existing test, assertion preserved): setup — temp dir with `root.xsd` + child `a/child.xsd` discovered via `crate::schema_set::discover_schema_set`; act — rewrite ONLY the child's bytes (`name="b" type="xs:int"`), rediscover the set; assert — `id1 != id2` ("a changed child must rotate the cache key"); `root_bytes == set2.root_bytes()` ("only the child changed; the legacy root bytes must be unchanged"); `id1 != legacy_root_only_hash(&root_bytes)` ("the id must be the full-set cache key, not the root-only helper"); registering both sets yields two distinct recorded requests keyed by the exact cache keys. Command: `cargo test -p camel-component-validator changed_child_yields_new_cache_key`. Expected before implementation: the existing test passes today (via the production helper); if steps 2-4 were applied without the test helper, it fails to compile (E0599: no function `schema_id_for`) — the swap is complete only when the test compiles and passes with the new helper.

**Acceptance:**
- `grep -rn schema_id_for crates/` returns zero matches.
- `grep -n legacy_root_only_hash crates/components/camel-validator/src/xsd_bridge.rs` shows exactly one definition (inside `mod tests`) and exactly one call site (in `changed_child_yields_new_cache_key`).
- `cargo test -p camel-component-validator` exits 0 (all tests, including `changed_child_yields_new_cache_key`).
- `cargo clippy -p camel-component-validator --all-targets -- -D warnings` exits 0 (no unused-import or dead-code warnings from the removal).
- `cargo fmt --check --all` exits 0.
- No other file modified: `git -C /home/shared/rust-camel-worktrees/validator-dead-helper diff --name-only` shows only `crates/components/camel-validator/src/xsd_bridge.rs` plus the `openspec/changes/validator-dead-helper/**` artifacts.
- `openspec validate validator-dead-helper --type change --json` exits 0 with `"valid": true` (skip_specs accepted; delta specs intentionally absent).

- [x] 1.1
