# Proposal: host-branch-mode

## Why

Parallel EIPs (`split`, `multicast`, `recipient_list`) always spawn Tokio tasks
(`JoinSet`). Two consequences: they panic or misbehave where no Tokio runtime
exists (a Worker isolate, a plain executor), and every spawn loses task-locals
(`CANCEL_TOKEN`, `DISPATCH_CANCEL`, `BLOCK_SESSION`, the direct-inline guard),
so cooperative state silently disappears at each branch boundary. An explicit,
host-selected branch execution mode makes both behaviours defined and testable
in both environments without introducing a second engine or a runtime
abstraction (portability epic `rc-41p3f`; sibling of the landed clock seam,
`rc-41p3f.1`, mission 729). bd: `rc-41p3f.2`.

## What Changes

- `camel-api` gains `BranchConcurrency { Tasks (default), Cooperative }`, a
  host-selected setting carried to parallel EIPs as a task-local — never
  inferred from the ambient runtime (vocabulary from spike `beb2fbba9`; the
  spike's `ExecutionProfile::with_branch_concurrency` is NOT the design:
  selection is an independent host setting on the controller builder, and any
  profile<->mode rule is the deferred placeholder INT).
- `camel-processor` gains `BranchSet`: `JoinSet` under Tasks,
  `FuturesUnordered` under Cooperative; `new()` returns a typed error when
  Tasks is selected with no runtime; cooperative is never silently sequential.
  Split, multicast and recipient_list run their branches through it (rewritten
  from spike `56d653983`/`eecc97b52` on top of the B1/B2 panic semantics
  already landed on main).
- `camel-core` installs the host mode at every pipeline entry and continuation
  (registration, explicit compilation, hot reload, dry-run, aggregate-split
  pre and post pipelines, resequencer continuation, further task boundaries
  per audit) with an explicit scope — including the default mode, so a
  default-mode pipeline never inherits an incompatible mode from an enclosing
  execution context (owner precedence: isolation over the wrapper overhead,
  which is benchmarked and recorded, not engineered away).
- Spec delta on `host-capability-contracts` (ADD-only), following the
  clock-seam wording precedent from mission 729.

## Acceptance criteria

- Contract tests in BOTH modes for split, multicast, recipient_list: ordering,
  overlap, `parallel_limit`, early termination (Stop gate), panic containment,
  cancellation/drop, task-local inheritance difference (documented and
  asserted), nested parallel EIPs.
- Tasks without a runtime: typed error naming the mode, no panic.
- Cooperative never silently sequential (interleaving-requiring test).
- Propagation tests, each failing when its wrapper is removed: registration,
  compilation, hot-reload swap, dry-run pipeline, aggregate-split PRE and POST
  pipelines, resequencer continuation, nested split-in-multicast (the first
  two have no dedicated test today — written here).
- ADR-0101 surface unchanged: loader rejections identical under a cooperative
  host; parallel EIPs legal in a transacted block reaching no joined SQL step
  in both modes; cooperative visibility of `BLOCK_SESSION` cannot enable an
  invalid join (baked `JoinScope`); default-mode isolation proven.
- No project-authored `unsafe Send/Sync`; `#[non_exhaustive]` on the mode;
  native default behaviour unchanged; `pipeline_throughput` bench numbers
  recorded before/after with the chosen isolation mechanism.

## Risk budget

- Acceptable: per-pipeline wrapper overhead in default mode (measured,
  reported, accepted — owner precedence).
- Out of bounds: `ExecutionProfile`/capability validation (D), any Worker
  adapter, changing native default behaviour, a second engine, a runtime
  abstraction, ADR edits (ADR-0058/0101/0043 read-only).
