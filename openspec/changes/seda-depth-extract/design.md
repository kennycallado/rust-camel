# Design: seda-depth-extract

## Approach

Pure move of the queue-depth machinery from `camel-component-seda/src/lib.rs` into a
new sibling submodule `src/depth.rs`. No behavior change, no renames, no signature
changes beyond visibility.

### Probe inventory (lib.rs @ base `6425e4662`)

| item | lib.rs lines @ base | sha256 (block) |
|---|---|---|
| `QUEUE_DEPTH_SAMPLE_INTERVAL` + doc comment | 54-58 | `1b38f2aaf56467d7ed5d5a684e3bc3140ddbfc5cf5f07b9e58e991668bb0dc2b` |
| `DepthGuard` docs + struct + inherent impl + `impl Drop` + `spawn_queue_depth_sampler` docs + fn (contiguous block) | 499-577 | `c27cb4cf52294d74388e8dcae1430d89f2a0a856d5543747b56f48d9d3f713c8` |

Surrounding context (not moved): line 53 blank, line 59 blank; line 498 blank,
line 578 blank, line 579 starts the `// SedaComponent` banner.

### Reference map (every reference, prod + tests)

Production call sites (bare names or bindings, must keep exact bytes):
- `DepthGuard::claim` — lib.rs 1111, 1169
- `DepthGuard::count_in` — lib.rs 1425, 1512, 1545
- `guard.commit()` (binding produced by `DepthGuard::count_in`) — lib.rs 1445, 1468, 1526, 1559
- `spawn_queue_depth_sampler` — lib.rs 1125, 1180
- `QUEUE_DEPTH_SAMPLE_INTERVAL` — lib.rs 567 (read inside the moved `spawn_queue_depth_sampler` body; moves with block C)
- Intra-doc links in lib.rs prose: `[DepthGuard]` at 457 (resolves after the move against the crate-root use-import); gauge-prose mentions at 55, 441, 1023, 1176 (no path semantics)

Test references (`mod queue_depth_tests`, 4082-4334):
- `DepthGuard::count_in` — 4238
- `DepthGuard::count_in(..).commit()` — 4249
- `DepthGuard::claim` — 4259
- All three reached today through the module's `use super::*;` glob, which after
  the move picks up the crate-root `use depth::{spawn_queue_depth_sampler, DepthGuard};`
  import (a crate-root use-import is itself a crate-root item, so the glob
  re-exposes it to all crate-root descendants).

No references to any moved item exist outside `camel-component-seda` (items are
crate-private today; the extraction keeps them crate-internal via `pub(super)`).

### Wiring decision

- `lib.rs` adds, next to the existing top imports: `mod depth;` and
  `use depth::{spawn_queue_depth_sampler, DepthGuard};`. The crate-root use-import
  is itself a crate-root item, so the inline test modules' existing
  `use super::*;` globs keep resolving — all production call sites keep
  their exact bytes. Zero renames, zero call-site edits, zero edits inside
  `queue_depth_tests`.
- `depth.rs` header, before the moved blocks, adds one doc-scope-only import:
  `#[cfg(doc)] use super::SedaEndpointState;`. The `DepthGuard` doc comment's
  intra-doc link `[SedaEndpointState::depth]` (lib.rs 499 @ base) resolves
  against the defining module's scope, which loses sight of `SedaEndpointState`
  after the move; this import restores resolution with zero runtime effect.
  Verified by `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc
  -p camel-component-seda --no-deps --document-private-items` in the
  verification plan.
- Visibility widened only as needed, all `pub(super)` (crate-root parent only):
  `struct DepthGuard`, its `count_in`/`claim`/`commit` methods, and
  `spawn_queue_depth_sampler`. `QUEUE_DEPTH_SAMPLE_INTERVAL` stays private
  (only `depth.rs` reads it). `impl Drop for DepthGuard` needs no marker.
  Byte-diff of the moved blocks is therefore exactly these five `pub(super)`
  insertions; both block sha256 values above are the base evidence and the
  park report will carry the post-move recomputation.
- New file header imports: `std::sync::Arc`, `std::sync::atomic::{AtomicUsize, Ordering}`,
  `std::time::Duration`, `tokio_util::sync::CancellationToken` (one module per `use`
  statement per ADR-0091; `camel_api`/`tokio` stay fully qualified as in the moved text).
  `cargo fmt` settles ordering; `cargo fmt --check` is the gate.

### `mod queue_depth_tests` — stays in lib.rs

The module is not a `DepthGuard` unit surface only: its fanout test
(`fanout_gauge_stays_positive_while_blocked_subscriber_has_backlog`) drives the full
component stack (`SedaComponent::new`, `create_endpoint`, tower `ServiceExt`) with a
recording `RuntimeObservability`. Moving it into `depth.rs` would require pulling
crate-root items (`SedaComponent`, `rt()`, CamelError helpers, tower imports) into a
grandchild namespace, breaking its byte-verbatim `use super::*;`. It stays; it keeps
reaching `DepthGuard` through the crate-root use-import already picked up by its
`use super::*;` glob — no edit inside the test module is needed at all. (The
`use super::depth::DepthGuard;` fallback is unnecessary because the crate-root
`use depth::{…DepthGuard}` import re-exposes the name to all crate-root descendants.)

### Canon + docs audit

- `openspec/specs/seda-component/spec.md`: 4 requirements, all behavior-level
  (restartability, startup activation handshake, no-active-consumers gate
  classification, terminal-config-error classification); grep for `DepthGuard`,
  `spawn_queue_depth_sampler`, `QUEUE_DEPTH_SAMPLE_INTERVAL`, `lib.rs`, depth/gauge/sampler
  hits nothing — the two "walk depth" hits are the gate classifier's hop bound, unrelated.
  Canon is abstract → `skip_specs: true`, no delta specs authored.
- No `CONTEXT.md`/`CONTEXT-MAP.md`/`README.md`/crate `*.md` cites any moved item
  (grep empty). No doc edits.
- `AGENTS.md` lanes comment ("inline src/lib.rs #[cfg(test)] modules (no tests/
  dir, no features)") remains accurate post-move — `depth.rs` is not a test module
  and the four inline `cfg(test)` mods stay. Not stale; not edited (order forbids).

## Affected crates

- `camel-component-seda`: `src/lib.rs` loses 54-58 and 499-577, gains `mod depth;`
  + one use-import; new `src/depth.rs`; no manifest change, no feature change.

## Architecture boundaries

Component-layer-only refactor inside one component crate. No camel-api/model/core
surface touched; hexagonal boundary test unaffected (no new cross-crate dependency
directions — `depth.rs` depends only on std + tokio-util + `camel_api` trait objects,
the same set the moved code used inline).

## Alternatives considered

- Move `queue_depth_tests` into `depth.rs` too — rejected above (component-stack
  integration test, namespace churn, breaks byte-verbatim globs).
- Path-qualify call sites (`depth::DepthGuard::claim(…)`) instead of a crate-root
  use-import — rejected: edits seven call sites' bytes for no gain.
- `pub(crate)` instead of `pub(super)` — rejected: wider than needed; parent
  (crate root) is the only consumer.

## Verification plan

1. Baseline `cargo test -p camel-component-seda` @ base — test count recorded (97 passed, 0 failed).
2. After move: same command → same test count, all green.
3. Move evidence: `sed -n '54,58p'` / `'499,577p'` @ base sha256 vs recomputed
   blocks inside `depth.rs` (modulo the five `pub(super)` insertions), plus
   `git diff --stat`.
4. Rustdoc link proof: `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc
   -p camel-component-seda --no-deps --document-private-items` exits 0 (proves
   the `[SedaEndpointState::depth]` and `[DepthGuard]` links resolve post-move).
5. Gate table per mission order §Gates, including `bash scripts/gates-local.sh`
   in a transient `systemd-run --user` unit polled in-turn.
