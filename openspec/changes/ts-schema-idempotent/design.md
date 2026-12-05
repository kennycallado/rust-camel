# Design: ts-schema-idempotent

## Approach

Three edits, one generator run. No production crate changes.

### Edit 1 — the 20 missing exports

`export_ts_types` in `scripts/xtask/src/main.rs` (~line 2273) exports the
TypeScript types under `schemas/ts/` via the `ts_export!` macro
(`<T as ts_rs::TS>::export`). 20 `camel_dsl::route_ast` types carry the
`ts_rs::TS` derive under the `schema` feature but have no export line, so
ts-rs 12.0.1 (`TS::export` writes no dependencies) emits imports for them in
`RouteDslStep.ts` without ever generating their modules — 7 dangling edges,
verified on the pre-change tree.

Add ONE alphabetical sub-block at the end of the Step wrappers section
(after `WireTapStep`, before the "Step data types" comment), mirroring the
rc-6pikg precedent comment style. 21 unexported derives exist; the 21st is
deliberately excluded — `ContentNegotiationStep` (`route_ast.rs:717`) is
lowering-internal behind a `ts(skip)` arm (`:591-594`):

```diff
     ts_export!(ts_config, camel_dsl::route_ast::WireTapStep);
+
+    // rc-5cq9h: ts-rs 12.0.1 `TS::export` writes no dependencies —
+    // without these 20 lines RouteDslStep.ts imports modules that are
+    // never generated while `xtask schema --check` stays green. The
+    // list is the full closure of the steps RouteDslStep.ts imports.
+    ts_export!(ts_config, camel_dsl::route_ast::ClaimCheckBody);
+    ts_export!(ts_config, camel_dsl::route_ast::ClaimCheckStep);
+    ts_export!(ts_config, camel_dsl::route_ast::IdempotentConsumerBody);
+    ts_export!(ts_config, camel_dsl::route_ast::IdempotentConsumerStep);
+    ts_export!(ts_config, camel_dsl::route_ast::RemoveHeaderData);
+    ts_export!(ts_config, camel_dsl::route_ast::RemoveHeaderStep);
+    ts_export!(ts_config, camel_dsl::route_ast::ResequenceBatchYaml);
+    ts_export!(ts_config, camel_dsl::route_ast::ResequenceCompletionYaml);
+    ts_export!(ts_config, camel_dsl::route_ast::ResequenceData);
+    ts_export!(ts_config, camel_dsl::route_ast::ResequenceStep);
+    ts_export!(ts_config, camel_dsl::route_ast::ResequenceStreamYaml);
+    ts_export!(ts_config, camel_dsl::route_ast::SamplingBody);
+    ts_export!(ts_config, camel_dsl::route_ast::SamplingConfig);
+    ts_export!(ts_config, camel_dsl::route_ast::SamplingStep);
+    ts_export!(ts_config, camel_dsl::route_ast::ScatterGatherData);
+    ts_export!(ts_config, camel_dsl::route_ast::ScatterGatherStep);
+    ts_export!(ts_config, camel_dsl::route_ast::SortBody);
+    ts_export!(ts_config, camel_dsl::route_ast::SortStep);
+    ts_export!(ts_config, camel_dsl::route_ast::StreamCapacityPolicyYaml);
+    ts_export!(ts_config, camel_dsl::route_ast::StreamGapPolicyYaml);
 
     // Step data types
```

No existing line moves. Placement is a new commented group inside the
wrappers section — consistent with the file's existing commented groups
(REST DSL, MCP, Metric grammar).

### Edit 2 — regeneration (never hand-written)

`cargo xtask schema` (mutating; ADR-0026 documents it, `--check` is the CI
drift gate). Expected diff: exactly 20 new files under `schemas/ts/`, one
per exported type. `RouteDslStep.ts` already carries all seven import lines,
so it must NOT change. The JSON schema side already contains all 20 types
(`schemas/dsl/route-schema.json` `$defs`), so `route-schema.json` and
camel-lint's embedded copy are unaffected. Every new file's own imports
point at already-generated types, so the tree closes: 0 dangling (the 171
pre-change relative imports plus the new files' own imports — 14 by static
count — all resolve).

### Edit 3 — the guard test

New file `scripts/xtask/tests/generated_ts_imports_resolve.rs` with one
`#[test] fn generated_ts_imports_all_resolve`. std-only (no new dev-deps):

- Resolve the workspace root via
  `Path::new(env!("CARGO_MANIFEST_DIR")).parent().parent()` — same
  two-level root resolution as `bridge_release_workflows.rs:16`, which
  spells it `.join("../..")` (existing xtask test convention).
- Recursively walk `schemas/ts/` (it contains the hand-maintained
  `serde_json/JsonValue.ts` subdirectory, cf. `main.rs` schema sync).
- In every `*.ts` file, scan each line for text between `from "` or
  `from '` and the matching closing quote; consider only targets starting
  with `./`; assert `<importing file's dir>/<target>.ts` exists.
- Accumulate all failures and assert once at the end so the message names
  every offender. Assert the walk visited at least one `.ts` file so a
  moved `schemas/ts/` cannot pass vacuously. Pre-change expectation: 7
  failures, all `RouteDslStep.ts -> ./...`; post-change: 0.

This is the generic form of the rc-6pikg fix: it catches ANY future dangling
TS import, not just a hand-listed pair.

## Affected crates

- `scripts/xtask` (tooling): 20 export lines + one std-only test file.
- `schemas/ts/` (generated artifacts): 20 new files. Generated output is not
  a runtime requirement → `skip_specs: true`.
- No production crate changes; `camel-dsl` already carries the derives
  (`route_ast.rs:1458`, `:1465`, and 18 more).

## Architecture boundaries

Generator/tooling layer only. The DSL runtime, canonical pipeline, and
components are untouched. The TypeScript types under `schemas/ts/` are
generated artifacts of the existing DSL schema, governed by ADR-0026
(regenerate via `cargo xtask schema`, drift gated by `--check`).

## Residual risk

CI runs this guard in the xtask lane via `cargo test --workspace
--no-fail-fast` in `full-tests-linux` (`ci.yml:280`); the `schema-check`
step (`ci.yml:517`) does not run it. A local camel-dsl-only change plus
regeneration does not trigger that lane locally. Accepted: the guard test
itself now runs in every local `cargo test -p xtask`.
