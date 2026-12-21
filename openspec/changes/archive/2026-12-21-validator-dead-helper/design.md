# Design: validator-dead-helper

## Approach

Delete the production-dead helper `XsdBridgeBackend::schema_id_for`
(`xsd_bridge.rs:343-347`) and rebuild the same legacy-hash computation *inside
the test module* so the existing assertion keeps proving the cache-key
migration. Concretely:

1. Remove `pub fn schema_id_for` from the `impl XsdBridgeBackend` block.
2. Remove the top-level `use sha2::{Digest, Sha256};` at `xsd_bridge.rs:14` —
   the helper is its only user in the file (verified by grep; `schema_set.rs`
   has its own import at its own line 29).
3. In the `tests` module of `xsd_bridge.rs`, add a test-private helper:

   ```rust
   fn legacy_root_only_hash(xsd_bytes: &[u8]) -> String {
       use sha2::{Digest, Sha256};
       let mut hasher = Sha256::new();
       hasher.update(xsd_bytes);
       format!("xsd-{}", hex::encode(hasher.finalize()))
   }
   ```

   and replace the call at `:2687` with `legacy_root_only_hash(&root_bytes)`.
   The assertion's meaning is byte-identical: it still checks that the
   full-set cache key is *not* the SHA-256-of-root-bytes key.

## Probe / audit (evidence)

- **Callers** — `grep -rn schema_id_for crates/ docs/ openspec/specs/`:
  definition `xsd_bridge.rs:343`; single caller `xsd_bridge.rs:2687`
  (test `changed_child_yields_new_cache_key`). Zero production callers, zero
  doc references. The only other occurrence repo-wide is
  `openspec/changes/archive/2026-10-16-361-cxfsoap/tasks.md:1699` (historical
  milestone task text — immutable archive, not edited).
- **Imports** — `Sha256`/`Digest` appear in `xsd_bridge.rs` only at the line-14
  import and inside the helper body; both go away together. `hex::encode`
  appears at `:346` with no `use hex` import (full path), so no import
  orphaning there. Crate-level deps `sha2` and `hex`
  (`Cargo.toml:23-24`) stay: `schema_set.rs` uses both
  (`use sha2::{Digest, Sha256};` :29, `hex::encode` :165).
- **Spec/canon** — `grep -rn "schema_id_for" openspec/specs/` and for the
  legacy root-only hash pattern: **no requirement names either** →
  `skip_specs: true` (set in `.openspec.yaml`, reason recorded here). No
  minimal delta needed; no spec requirement is impacted.

## Legacy-hash placement decision

**Chosen: test-private helper inside `mod tests`, function-local import.**
Why over the alternatives:

- *Test-private helper vs inline-in-assertion*: one call site either way, but
  the named helper documents the legacy format (`xsd-<hex sha256>`) once and
  keeps the 6-line assertion block readable. It lives in the test module, so
  it is invisible to production builds — identical encapsulation to inlining,
  better readability.
- *vs `#[cfg(test)]` method on `XsdBridgeBackend`*: rejected. The point of
  rc-fu5ie is that the retired root-only key should not be discoverable on
  the production type; a `#[cfg(test)]` impl method is still visible in IDE
  completion / copy-paste source when editing the production impl and invites
  promotion back to `pub`. The bd acceptance wording ("computes the legacy
  hash locally or via cfg(test) helper") is satisfied by the stronger option
  (locally).
- ADR-0091 (new-code style): locally-scoped trait import (`Digest`), function
  over macro, `format!` over string building — all satisfied by the helper.

## Affected crates

- `camel-component-validator`: remove dead `pub fn` + orphaned import; add
  test-module helper. Nothing else.

## Architecture boundaries

No boundary is crossed: the helper is a pure function on the component's
bridge-backend type, not on the `camel-api` port surface. The validator
component's public contract (config, service behavior, bridge RPC) is
unchanged; only migration residue inside the component crate is deleted.
No data/control plane interaction, no load-time rejection changes, no
new public surface (net negative: one `pub fn` removed).

## Phases

Single-phase (no `## Phase N` headings in tasks.md): one task slice —
probe/audit done at design time (above), implement + test evidence, gates.

## Alternatives considered

- `#[cfg(test)]` helper on the production impl — rejected (reasons above).
- Leave the helper and only deprecate it (`#[deprecated]`) — rejected: the
  order and bd both demand removal; deprecation keeps the retired key
  discoverable and adds a lint the only test-caller would have to `#[allow]`.
- Also delete the test assertion — rejected: the assertion is the regression
  guard for the 3.3 cache-key migration and is explicitly kept (mission
  deliverable 3).
