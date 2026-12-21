# Proposal: seda-depth-extract

## Why

`crates/components/camel-component-seda/src/lib.rs` is 4,649 lines and carries the
queue-depth gauge machinery inline: the sampling cadence constant, the `DepthGuard`
RAII pair, the detached per-endpoint sampler spawn, and their test module. The
queue-depth family is a self-contained observability concern (dashboard-observability
T3.3) sitting inside a file that is mostly endpoint/producer/consumer/gate logic.
Extracting only the constant, `DepthGuard`, and sampler into `src/depth.rs` shrinks
`lib.rs` by ~85 source lines and gives the depth machinery a named home, mirroring
how sibling components split focused submodules. This is the scoped half of bd
`rc-l1hh`; the aggregator
half was split out to `rc-33bm9` and is out of scope.

## What Changes

- New `crates/components/camel-component-seda/src/depth.rs` holding, moved verbatim
  from `lib.rs`:
  - `QUEUE_DEPTH_SAMPLE_INTERVAL` (fixed at 250 ms) and its doc comment (`lib.rs` 54-58 @ base `6425e4662`, sha256 `1b38f2aa…bb0dc2b`);
  - `DepthGuard` docs, struct, inherent impl, `Drop` impl, and
    `spawn_queue_depth_sampler` with their doc comments (`lib.rs` 499-577 @ base,
    sha256 `c27cb4cf…f713c8`).
- `lib.rs` declares `mod depth;` and imports `depth::{spawn_queue_depth_sampler, DepthGuard}`
  at the crate root so every existing bare-name call site keeps its exact bytes
  (claim sites 1111/1169, count_in sites 1425/1512/1545, commit sites 1445/1468/1526/1559,
  sampler spawns 1125/1180 @ base).
- `mod queue_depth_tests` stays in `lib.rs` byte-identical: its existing
  `use super::*;` glob picks up the crate-root use-import, so no edit inside the
  test module is needed (rationale in `design.md`).
- Visibility widened only as needed: `pub(super)` on `struct DepthGuard`, its
  `count_in`/`claim`/`commit` methods, and `spawn_queue_depth_sampler`. No renames,
  no signature or behavior changes.

Explicitly excluded: behavior changes, renames, edits to other crates, `AGENTS.md`,
ADR/docs, spec canon (canon `openspec/specs/seda-component/spec.md` is abstract and
cites none of these items — `skip_specs: true`).

## Acceptance criteria

- `depth.rs` contains the moved blocks; the moved lines are byte-identical to base
  except the five `pub(super)` markers (sha256 evidence recorded in `design.md`).
- `cargo test -p camel-component-seda` passes with the same test count as the
  pre-move baseline.
- Full gate table (mission order §Gates) passes; `QUEUE_DEPTH_SAMPLE_INTERVAL`
  remains 250 ms.

## Risk budget

Pure mechanical move inside one crate. Acceptable risk: import-ordering churn in the
new file header (settled by `cargo fmt`). Out of bounds: any behavior, metric, or
public-API change; touching the sibling aggregator machinery (`rc-33bm9`).

Affected crates: `camel-component-seda` only. bd: `rc-l1hh`.
