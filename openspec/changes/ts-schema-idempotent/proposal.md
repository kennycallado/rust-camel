# Proposal: ts-schema-idempotent

## Why

`schemas/ts/RouteDslStep.ts` imports seven step types that are never
generated, so every TypeScript consumer of the generated DSL types gets
unresolvable modules (verified on the pre-change tree):

- `:10 ./ClaimCheckStep`, `:18 ./IdempotentConsumerStep`,
  `:27 ./RemoveHeaderStep`, `:28 ./ResequenceStep`, `:30 ./SamplingStep`,
  `:31 ./ScatterGatherStep`, `:36 ./SortStep` — 7 dangling edges of 171
  relative imports.

Root cause: 20 `pub` types in `crates/camel-dsl/src/route_ast.rs` already
derive `ts_rs::TS` under the `schema` feature (e.g. `IdempotentConsumerStep`
at `:1458`, `IdempotentConsumerBody` at `:1465`, same as their neighbours
such as `CacheStep`), but they have no `ts_export!` line in the
`export_ts_types` block of `scripts/xtask/src/main.rs`. ts-rs 12.0.1
`TS::export` writes no dependencies, so consumer-facing import lines are
emitted while the modules they point at are never generated — and
`cargo xtask schema --check` passes because it compares content of files that
do exist, blind to the missing ones. This bug class was already fixed once
for `RouteDslMcpToolAnnotations` (rc-6pikg, see the comment in the export
block); this change applies the generic fix and adds a guard so it cannot
recur for any type.

Bd: rc-5cq9h (p2, bug).

## What Changes

- Add 20 `ts_export!` lines to the camel_dsl region of `export_ts_types` in
  `scripts/xtask/src/main.rs` — the full closure of the seven imported step
  types: ClaimCheckBody, ClaimCheckStep, IdempotentConsumerBody,
  IdempotentConsumerStep, RemoveHeaderData, RemoveHeaderStep,
  ResequenceBatchYaml, ResequenceCompletionYaml, ResequenceData,
  ResequenceStep, ResequenceStreamYaml, SamplingBody, SamplingConfig,
  SamplingStep, ScatterGatherData, ScatterGatherStep, SortBody, SortStep,
  StreamCapacityPolicyYaml, StreamGapPolicyYaml. (A 21st unexported derive,
  `ContentNegotiationStep` at `route_ast.rs:717`, is lowering-internal
  behind a `ts(skip)` arm and is deliberately NOT exported.)
- Regenerate the TypeScript types under `schemas/ts/` with `cargo xtask
  schema` (ADR-0026). Expected diff: 20 new files (one per exported type);
  `RouteDslStep.ts` itself does not change.
- Add one dependency-free guard test `generated_ts_imports_all_resolve` in
  xtask's test surface: recursively walk `schemas/ts/`, parse every `*.ts`
  for `from "./X"` / `from './X'` type imports (targets starting with `./`),
  and assert each resolves to `<importing file's dir>/<target>.ts`.
  Red on main (7 edges), green after regeneration (0).
- Explicitly excluded: no production crate changes (camel-dsl derives already
  exist), no hand-edited generated files, no renames, no camel-cli work, no
  new dependency.

## Acceptance criteria

- `generated_ts_imports_all_resolve` fails on the pre-change tree naming all
  seven edges, and passes after regeneration.
- `cargo xtask schema --check` exits 0 on the final tree.
- Existing `cargo test -p xtask` and `cargo test -p camel-dsl` stay green.
- `git status` after regeneration shows only the 20 new generated files.

## Risk budget

Low. The hand-written code is 20 mechanical export lines (same macro, same
block as 100+ existing lines) and one std-only test. Regeneration is the
project's documented command (ADR-0026). No spec delta: `skip_specs: true` —
the TypeScript types under `schemas/ts/` are generated artifacts, not a
runtime requirement.
