# Design: wit-full-source-sync

## Probe evidence (bd rc-vq7b0, worktree main 7c30cb37d, 2026-12-25)

Throwaway guests built OUTSIDE the repo (`wasm32-wasip2`, wit-bindgen 0.58, minimal
`configure`/`run` impls), loaded through `WasmSourceConsumer` in `camel-component-wasm`
(a test since deleted, never committed):

1. **Stale contract** — guest compiled from `camel-all.wit` (`http-request.body: list<u8>`,
   package `@1.1.0`):
   - `Component::from_file` (load): OK.
   - `Source::instantiate_async`: FAILS — verbatim:
     `instantiate: component imports instance 'camel:plugin/source-host@1.1.0', but a matching
     implementation was not found in the linker`
   - `configure`/`run`: never reached (failure precedes any guest code).
2. **Pre-0.23 shape** — guest from `camel:plugin@1.0.0`, `list<u8>`, no `domain-error`:
   same stage, verbatim:
   `instantiate: component imports instance 'camel:plugin/source-host@1.0.0', but a matching
   implementation was not found in the linker`
3. **Control** — guest from the canonical split files (`camel-plugin.wit` + `camel-source.wit`):
   start OK, HTTP POST → exchange delivered end-to-end, stop clean. Guests from the split
   files are unaffected.

Structural diff (machine-checked, not by eye): the throwaway `printer-probe` at
`/home/shared/rust-camel-worktrees-probes/wit-full/printer-probe` (output in `output.txt`)
resolves `camel-all.wit` and the union of `{camel-plugin,camel-bean,camel-source}.wit` with
`wit-parser` 0.263.0, prints each package with `wit_component::WitPrinter` (`emit_docs(true)`),
splits the text into the package header plus top-level `interface`/`world` blocks keyed by
kind+name, and compares blocks in both directions (exact string equality after trimming outer
blank lines). Against the current files five blocks differ: `interface host`,
`interface source-host`, `interface types`, `world bean`, `world plugin`.

- `interface types` differs ONLY by the `// TODO(WIT-001)` header comment: `wit-parser` lexes
  both `//` and `/* */` comments as `Token::Comment` (`ast/lex.rs:259-281`) and `parse_docs`
  (`ast.rs:1411-1437`) attaches every comment run preceding a declaration to that declaration's
  `Docs`; `WitPrinter` prints it as `///`. The probe output shows `+/// TODO(WIT-001): ...` in
  the `interface source-host`, `interface types`, and `world bean` diffs. Removing those
  tool-comment lines before parsing leaves four differing blocks.
- `interface source-host` (the only ABI difference): split `use types.` includes
  `stream-body-handle`; `http-request.body` is `stream-body-handle` in split and `list<u8>` in
  merged; the `accept-http` doc differs.
- Doc-only drift: `interface host` drops "(Phase 2)", the `camel-call` return-body sentence and
  the `host-store` scoping sentence; `world plugin` export docs dropped; `world bean` header
  shortened.

The probe also exercised the comparator on single-field mutations (baseline vs one mutated
copy) and detected all of them: record doc, `@since` on a record/interface/world/world import/
world `use` alias, function doc, world interface-import doc, world `use` alias retarget, and
removed world export. Order checks: reordered top-level interfaces/worlds = CLEAN; reordered
functions, record fields, type declarations, variant/enum cases, or world import/export lists =
DIFF.

## ADR-0053 classification: document correction, NO version bump

The contract is what the host implements — and has implemented in every release since the
source world streamed bodies (0.23.0): `camel-component-wasm/wit/camel-source.wit`,
currently byte-identical to the canonical split file; `test_host_wit_matches_canonical` enforces equality after stripping comments.
The merged file never matched it (probe 1 reproduces the failure mechanically; the same
linker matching ran on every release from 0.23.0 up to the release that ships this fix).
There is therefore no working guest
population compiled against the stale text that a change could break: correction is a
DOCUMENT fix, not a contract change. ADR-0053 rule 4 (breaking ⇒ major bump) does not apply;
rule 5's documentation-only patch bump applies "only when a WIT package release needs a
distinct identity" — it does not: the corrected `FULL_WIT` yields components identical in
interface shape to split-file components (same `source-host@1.1.0` with
`stream-body-handle`). Package version stays `camel:plugin@1.1.0` in all four files; Rust
crates version normally. Releases from 0.23.0 up to (but not including) the release that ships
this fix are not recalled; the README compatibility notice plus release notes record the
correction.

**Migration note** (lands in `camel-wit` README): components built against `FULL_WIT`'s
`source` world in any release from 0.23.0 up to the release that ships this fix fail
instantiation with the linker-matching error above; the effective contract has always been
`camel-source.wit` (`stream-body-handle`); rebuild
`source` guests from the split files (or the corrected merged file once published);
`plugin`/`bean`/`authorization-policy` guests are unaffected.

## Permanent CI mechanism: printed-WIT parity test (NOT generation)

Chosen: a non-skipping `#[cfg(test)]` test in `crates/camel-wit/src/lib.rs` (same placement
pattern as `test_host_wit_matches_canonical`, run by CI's `cargo test --workspace`).
`wit-parser = "0.263.0"` and `wit-component = { version = "0.263.0", default-features = false }`
(both already in the workspace lock at 0.263.0) are added as dev-dependencies ONLY — the crate
keeps zero runtime dependencies.

The test resolves `[("camel-all.wit", FULL_WIT)]` as one package and
`[("camel-plugin.wit", PLUGIN_WIT), ("camel-bean.wit", BEAN_WIT), ("camel-source.wit", SOURCE_WIT)]`
as one three-file package, prints each package with `wit_component::WitPrinter`
(`OutputToString`, `emit_docs(true)`), and splits the text into:

- the package header, and
- top-level `interface <name>` / `world <name>` blocks, including the doc comments and
  `@since(...)` stability lines preceding each declaration, keyed by kind+name (a top-level
  interface and a world with the same name are distinct keys).

Blocks are compared in both directions: a key present on only one side is a difference; a key
present on both sides must be string-equal (outer blank lines trimmed). Top-level declaration
order is irrelevant; member order inside a block stays significant because the whole block
string must match. On failure the test panics ONCE listing every differing block and the
differing lines in each (`DIFF interface source-host:` then `- <merged line>` / `+ <split
line>`; a line-set diff is enough for reporting while exact block equality carries order
sensitivity; a block present on only one side lists all its lines).

Header comment normalization: the `// TODO(WIT-001)` header comments sit between `package` and
the first declaration, so `wit-parser` attaches them to that declaration as docs (verified
above). The test strips those tool-comment lines from each input string before
`SourceMap::push_str` (drop the run of plain `// ` lines beginning at a `// TODO(WIT-001)`
line; `///` doc comments and all other lines are kept). This edits no `.wit` file:
`test_host_wit_matches_canonical` stays unchanged and the eight example copies stay byte-equal
to canonical, so Task 1.3's byte-equality test remains valid.

API names verified against the 0.263.0 registry sources:

- `wit_parser::SourceMap::default()`; `SourceMap::push_str(&mut self, path: &str, contents:
  impl Into<String>)` returns `()` (`ast.rs:1894`); `SourceMap::parse(self) ->
  Result<UnresolvedPackageGroup, (Self, ParseError)>` (`ast.rs:1931`);
  `Resolve::default()`; `Resolve::push_group(&mut self, UnresolvedPackageGroup) ->
  ResolveResult<PackageId>` (`resolve/mod.rs:383`).
- `wit_component::WitPrinter::new(OutputToString)` (`printing.rs:30`),
  `emit_docs(&mut self, enabled: bool) -> &mut Self` (`printing.rs:57`),
  `print(&mut self, &Resolve, PackageId, &[PackageId]) -> anyhow::Result<()>` (`printing.rs:42`),
  and `printer.output.to_string()` via `Display for OutputToString` (`printing.rs:1555`).
- `@since(version = 1.2.0)` requires the package version to dominate the tag (`since <=
  package_version`, `resolve/mod.rs:2042`).

Why not generation (WIT-001): generation needs either a committed generator (new
`wit-component` dependency in `xtask`) or a `wasm-tools` binary in CI + nix — more
infrastructure for the same guarantee, and it rebuilds a document whose remaining content
(curated cross-world docs like the `wasm-error` freeze note) is already duplicated
verbatim in the split files. Compare is the smallest mechanism, was demonstrated working
(the prototype above), and pinpoints every difference. WIT-001 stays open as a possible
later migration; the parity test remains valid (trivially green) if generation lands.

`scripts/check-wit-sync.sh`: deleted. It is token-based, never invoked by any workflow,
blind to `camel-source.wit`, and fully subsumed by the parity test (zero references today).

## Affected crates

- `camel-wit`: fix `camel-all.wit`; add parity test + `wit-parser`/`wit-component` dev-deps;
  rewrite README/CONTEXT.md contract-table wording; lib doc header stays accurate.
- `camel-component-wasm`: unchanged (host contract already correct; verified by probe 3).

## Architecture boundaries

Contracts boundary only (`WIT Contracts` per CONTEXT-MAP.md). No Runtime/DSL/Components/
Services/Languages/Functions behavior changes. ADR-0031 (`source` world) and ADR-0053
(versioning) are respected; ADR-0053 rule 8 (canonical files + host bindings + examples
change together) is satisfied vacuously: host bindings and example copies already match.

## Implementation ordering (for tasks, not phases)

Write the parity test FIRST, demonstrate RED against the stale `camel-all.wit` (acceptance
criterion 4), then fix the document, then docs/README and script retirement.

## Alternatives considered

- Hand-written structural fingerprint walking `wit_parser::Resolve` fields: rejected — expert
  review caught it missing fields twice, and it re-derived `use` targets, stability and docs
  that `WitPrinter` renders directly from the same resolved model.
- Bump package to `@1.1.1` (patch): rejected — no ABI changes; churn across host copies and
  examples for zero compatibility effect (probe: no guest ever linked the stale contract).
- Regenerate `camel-all.wit` at build time: rejected for this change (see CI mechanism).
- Keep `check-wit-sync.sh` as a local convenience: rejected — a second, weaker checker that
  can silently disagree with the parity test is worse than none.
