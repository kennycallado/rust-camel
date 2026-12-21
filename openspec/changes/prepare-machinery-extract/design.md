# Design: prepare-machinery-extract

bd: rc-s3t4w. Single crate: `camel-cli`. Pure move of runtime.rs lines **364–884**
(doc comment of `URI_SITE_SET` through the closing brace of
`prepare_embedded_assets_with_candidates`) into `compile/prepare.rs`.

## Approach

### Probe / audit (verified against worktree @ dd8ef6c25)

`crates/camel-cli/src/compile/runtime.rs` is 3238 lines. The contiguous block
364–884 contains exactly the prepare machinery and nothing else (363 is blank,
362 closes `run_embedded_document`; 885 is blank, 886 opens the
`self_detect_artifact` doc comment):

| Item | Span (doc-inclusive, verified) | Current visibility |
|---|---|---|
| `URI_SITE_SET` const | 364–378 | private |
| `PrepareError` enum (doc 380–382, `#[derive(Debug)]` 383) | 380–419 | `pub(crate)` |
| `impl fmt::Display for PrepareError` | 421–451 | — |
| `impl std::error::Error for PrepareError` | 453–463 | — |
| `asset_diagnostic_path` fn | 465–476 | `pub(crate)` |
| `populate_asset_registry` fn | 478–518 | private |
| `enforce_substitution_path_safety` fn | 520–560 | private |
| `apply_span_rewrites` fn | 562–598 | private |
| `rewrite_store_entries` fn | 600–646 | private |
| `embedded_ref` fn, `#[cfg(feature = "grpc")]` (docs 648–652, cfg 653) | 648–659 | private |
| `embedded_ref` fn, `#[cfg(not(feature = "grpc"))]` | 660–663 | private |
| `push_replacement` fn | 665–685 | private |
| `prepare_embedded_assets` fn | 687–727 | private |
| `prepare_embedded_assets_with_candidates` fn | 729–884 | `pub(crate)` |

The items tile 364–884 exactly (single blank line between items); block total is
**521 lines**.

The moved block references only: `std::collections::BTreeMap`, `std::fmt`,
`std::path::{Path, PathBuf}`, `percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode}`,
`super::CompileError`, `super::manifest`, `super::materialize::Materialization`,
`super::store::{StoreEntry, SubstitutionContext, SubstitutionEntry, SubstitutionSpan,
VirtualDocumentStore}` — all module-relative, none runtime-boot-specific. Nothing in the
block references self-detect, signature verification, trust, lifecycle, or
`EmbeddedRequest` code.

### Wiring

1. **Swap point stays in runtime.rs**: `run_embedded_document_code` line ~1469,
   `match prepare_embedded_assets(&mut store, &manifest_json)` — the DECIDED single
   swap point (r2embed Task 3.2). It binds the error by inference (`{e}` Display), so
   runtime.rs needs only `prepare_embedded_assets` imported (non-`cfg(test)`).
2. **External path callers of `asset_diagnostic_path`** (3 sites, path-only repoint):
   `compile/store.rs:66`, `compile/trailer.rs:514`, `compile/trailer.rs:515` —
   `super::runtime::asset_diagnostic_path(...)` → `super::prepare::...`.
3. **Test wiring decision**: `mod tests` (runtime.rs lines 1610–3238) references
   `super::prepare_embedded_assets`, `super::prepare_embedded_assets_with_candidates`,
   `super::PrepareError` (pattern matching), `super::rewrite_store_entries`,
   `super::enforce_substitution_path_safety`, `super::apply_span_rewrites`,
   `super::embedded_ref`, plus `URI_SITE_SET`/`utf8_percent_encode` via
   `use super::{...}` (runtime.rs lines 2059–2062). **Tests stay in runtime.rs, byte-for-byte
   unchanged.** Child modules resolve `super::name` through the parent's `use`
   bindings, so runtime.rs re-imports:

   ```rust
   use super::prepare::prepare_embedded_assets;
   #[cfg(test)]
   use super::store::{SubstitutionContext, SubstitutionEntry, SubstitutionSpan,
       VirtualDocumentStore};
   #[cfg(test)]
   use percent_encoding::utf8_percent_encode;
   #[cfg(test)]
   use super::prepare::{
       apply_span_rewrites, embedded_ref, enforce_substitution_path_safety,
       prepare_embedded_assets_with_candidates, rewrite_store_entries, PrepareError, URI_SITE_SET,
   };
   ```

   Post-move, NO non-test `use super::store::{...}` remains in runtime.rs: every
   non-test `VirtualDocumentStore` site is fully qualified
   (`super::store::VirtualDocumentStore` at lines 328, 343, 1530, 1559 — pre-move
   numbering); the bare-name users are only the moved block and `mod tests`. The
   runtime.rs line-5 module-doc link `[`VirtualDocumentStore`]` loses its binding
   (rustc does not count doc links as imports — verified empirically) and becomes a
   plain code reference `` `VirtualDocumentStore` ``. The existing
   `use percent_encoding::...` line is dropped entirely (both names move: utf8 via
   the cfg(test) import, NON_ALPHANUMERIC to prepare.rs). Both
   `embedded_ref` cfg variants get the same `pub(super)`.

4. **Module tree**: `compile/mod.rs` adds `mod prepare;` next to `mod trust;` (private
   module) plus one module-doc bullet. runtime.rs module docs (asset-resolution
   paragraph, lines 24–31) gain a plain code-reference pointer line to the prepare machinery (compile/prepare.rs; no intra-doc link — runtime is a pub mod and prepare is private); prepare.rs carries
   the repointed module docs.

### Visibility plan (only widening as the boundary requires)

Every item runtime.rs (or its `mod tests` via `super::`) must name is at least
`pub(super)`; a `use` in runtime.rs of a private prepare.rs item would not compile.

- Keep existing `pub(crate)`: `PrepareError`, `asset_diagnostic_path`,
  `prepare_embedded_assets_with_candidates` (visibility unchanged).
- `prepare_embedded_assets`: private → `pub(super)` (called from sibling runtime.rs).
- `pub(super)` (private today, re-imported by runtime.rs): `URI_SITE_SET`,
  `enforce_substitution_path_safety`, `apply_span_rewrites`, `rewrite_store_entries`,
  `embedded_ref` — applied to **both** cfg variants (`grpc` and `not(grpc)`).
- Stays private in prepare.rs (used only inside prepare.rs): `populate_asset_registry`,
  `push_replacement`.

No renames, no signature changes beyond the visibility above, no behavior change.

## Affected crates

- `camel-cli`: new `compile/prepare.rs`; runtime.rs block 364–884 removed and re-imports
  added; `compile/mod.rs` module declaration + doc bullet; path-only repoints in
  `store.rs` / `trailer.rs`; doc-comment repoints in `policy.rs` prose (link lines 41, 134,
  142, 150, 158); ownership correction in `crates/camel-cli/CONTEXT.md:164-170`.

## Architecture boundaries

Data/control plane split untouched: the substitution engine stays a pre-boot
compile-artifact concern inside camel-cli; no trait, port, or cross-crate surface
changes. The swap point (store rewritten IN-LEASE before kind dispatch) stays where
r2embed Task 3.2 decided it. No ADR decisions are affected; ADR-0075 (r2embed) behavior
is preserved verbatim by the byte-identical move.

### Byte-identical move evidence (executable check)

Baseline: `git show dd8ef6c25:crates/camel-cli/src/compile/runtime.rs | sed -n '364,884p'`
(sha256 `55442b3de4082c6707af3eb86f6d7e7f1fff6b87c7aba3042dea46f3ddc23632`).

The check is executable and MUST be run before review (result recorded in the park
report). It compares EXACT BYTES after formatting both sides with the same rustfmt,
applying ONLY the seven allowlisted `pub(super)` widenings
(`URI_SITE_SET`, `enforce_substitution_path_safety`, `apply_span_rewrites`,
`rewrite_store_entries`, `embedded_ref` ×2 cfg variants, `prepare_embedded_assets`).
`populate_asset_registry`, `push_replacement` stay private; `PrepareError`,
`asset_diagnostic_path`, `prepare_embedded_assets_with_candidates` keep `pub(crate)`.

```bash
cd /home/shared/rust-camel-worktrees/prepare-machinery-extract
git show dd8ef6c25:crates/camel-cli/src/compile/runtime.rs | sed -n '364,884p' \
  > /tmp/mv-base.rs
sed -i \
  -e 's/^const URI_SITE_SET:/pub(super) const URI_SITE_SET:/' \
  -e 's/^fn enforce_substitution_path_safety(/pub(super) fn enforce_substitution_path_safety(/' \
  -e 's/^fn apply_span_rewrites(/pub(super) fn apply_span_rewrites(/' \
  -e 's/^fn rewrite_store_entries(/pub(super) fn rewrite_store_entries(/' \
  -e 's/^fn embedded_ref(/pub(super) fn embedded_ref(/' \
  -e 's/^fn prepare_embedded_assets(/pub(super) fn prepare_embedded_assets(/' \
  /tmp/mv-base.rs
sed -n '/^\/\/\/ URI-site percent-encoding set/,$p' \
  crates/camel-cli/src/compile/prepare.rs > /tmp/mv-actual.rs
rustfmt --edition 2024 /tmp/mv-base.rs /tmp/mv-actual.rs
cmp /tmp/mv-base.rs /tmp/mv-actual.rs && echo MOVE-OK
```

(Edition 2024 — the workspace edition; the block contains let-chains. Pre-verified:
the expected side formats clean and carries exactly 7 `pub(super)` heads.)

The `sed` patterns are head-anchored and name the seven items explicitly (the
`^fn prepare_embedded_assets(` pattern cannot match the `pub(crate)`-prefixed
`prepare_embedded_assets_with_candidates`). rustfmt never rewrites string-literal
content, so `cmp` after identical formatting rejects any non-visibility edit. Any
mismatch = the move was not pure; stop and report. Also record the park diffstat
(index vs base: `git add -A && git diff --stat dd8ef6c25`, captured by Task 1.2
step 4 after both tasks) in the park report.

### Spec canon

`skip_specs: true` (set in the change's `.openspec.yaml` with the reason): pure
refactor, no normative behavior change, nothing under `openspec/specs/**` edited.
Checked `openspec/specs/` for citations of the moved items: the only `compile/runtime.rs`
mention is `cli-feature-profiles/spec.md:341` and it cites the `self_detect_artifact`
`--version` path — which stays in runtime.rs — so the citation remains accurate and no
pointer note is required.

### Docs

- `crates/camel-cli/CONTEXT.md:164-170` ownership correction (the zone map currently
  attributes registry population and substitution to `compile::runtime`): reword so
  `compile::runtime` retains the artifact boot seam and the materialization-guard
  lifetime, while the new `compile/prepare` owns registry population and substitution.
  The verification-extraction deferral (rc-5u0jx item (c)) is preserved verbatim.
- `compile/mod.rs` module-doc bullet and prepare.rs module docs use plain code
  references for the private `prepare` module (e.g. `compile/prepare.rs`), not
  intra-doc links — private-module links from public docs are noise.
- `compile/policy.rs` prose mentions `prepare_embedded_assets` (link lines 41, 134,
  142, 150, 158) with [`super::runtime`] intra-doc links: repoint as PLAIN CODE references
  (backticks, no link brackets — strict rustdoc rejects public-module links to the
  private `prepare` module), e.g. `` `compile/prepare.rs` `prepare_embedded_assets` ``.
- No README/CONTEXT-MAP/docs/** changes needed (no doc outside crates/camel-cli cites
  the prepare engine's module path).

### Feature-matrix coverage

The default build and the camel-cli lane row both enable `grpc`, exercising only the
`#[cfg(feature = "grpc")]` `embedded_ref`. The non-grpc fallback needs its own proof:
`cargo test -p camel-cli --lib --no-default-features --features flavor-slim compile::`
runs alongside the default-features unit run in every acceptance sweep (and before each
task review).

## Alternatives considered

- **Move prepare-only tests into prepare.rs via `#[path]`** — rejected: the tests mix
  prepare items with runtime/store fixtures; splitting them would edit test sources,
  against the order's "prefer keeping test code unchanged".
- **`pub use` re-export shim in runtime.rs** instead of call-site repoints — rejected:
  keeps a phantom `runtime::asset_diagnostic_path` alias, hurting the auditability this
  change exists for.
- **`pub(crate) mod prepare;`** — rejected: nothing outside `compile` needs prepare;
  private module + `pub(super)` items follow the existing `mod trust;` precedent.
- **Split prepare.rs further (errors vs rewrite)** — rejected: ~520 lines in one file is
  the unit this change was scoped to; further splitting is out of bounds.
