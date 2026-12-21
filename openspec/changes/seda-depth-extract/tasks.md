# Tasks: seda-depth-extract

## camel-component-seda

### Task 1.1: Extract queue-depth machinery to `src/depth.rs`

Pure mechanical move: `QUEUE_DEPTH_SAMPLE_INTERVAL` (lib.rs 54-58 @ base) and the
contiguous `DepthGuard` + `spawn_queue_depth_sampler` block (lib.rs 499-577 @ base)
into a new `src/depth.rs`. No behavior change, no renames, no call-site edits,
`mod queue_depth_tests` (4082-4334) stays in `lib.rs` byte-identical.

**Files:**
- `crates/components/camel-component-seda/src/depth.rs` (new)
- `crates/components/camel-component-seda/src/lib.rs` (modified)

**Steps:**
1. Create `src/depth.rs` with this exact content skeleton, in order:
   a. Module doc comment: `//! Queue-depth gauge machinery for the SEDA component.` plus one line stating it is a verbatim extraction from `lib.rs` (bd `rc-l1hh`) with no behavior change.
   b. Header imports (outside any moved block):
      `use std::sync::Arc;`
      `use std::sync::atomic::{AtomicUsize, Ordering};`
      `use std::time::Duration;`
      `use tokio_util::sync::CancellationToken;`
      `#[cfg(doc)] use super::SedaEndpointState;` (keeps the moved `[SedaEndpointState::depth]` intra-doc link resolving; zero runtime effect)
   c. lib.rs lines 54-58 verbatim (the doc comment + `const QUEUE_DEPTH_SAMPLE_INTERVAL: Duration = Duration::from_millis(250);`) — keep the const private.
   d. lib.rs lines 499-577 verbatim (DepthGuard docs + struct + inherent impl + `impl Drop` + sampler docs + `fn spawn_queue_depth_sampler`), with exactly five visibility markers added: `pub(super)` on `struct DepthGuard`, on methods `count_in`, `claim`, `commit`, and on `fn spawn_queue_depth_sampler`. No other byte changes. `impl Drop for DepthGuard` takes no marker.
2. In `src/lib.rs`:
   a. Delete lines 54-58 and lines 499-577 (the moved blocks; the neighboring blank lines collapse to one under `cargo fmt`, so expect a one-line blank-line churn in `lib.rs` outside the moved blocks).
   b. Add, immediately after the `use tracing::{info, warn};` import (line 52 @ base): `mod depth;` and `use depth::{spawn_queue_depth_sampler, DepthGuard};` — nothing else. All eleven production call sites (claim 1111/1169, count_in 1425/1512/1545, commit 1445/1468/1526/1559, spawns 1125/1180) and the test module stay byte-identical.
3. Run `cargo fmt -p camel-component-seda` to settle import grouping/ordering, then run `git add -N -- crates/components/camel-component-seda/src/depth.rs` (intent-to-add so the new file appears in diffs) and verify the normalized block hashes under Acceptance.
4. Run the test suite and gates listed under Acceptance; fix nothing behavioral if any fails — a failure means the move deviated from the byte-verbatim contract; re-check the diff instead of patching behavior.

**Tests:** (existing suite is the contract; no new tests — this is a pure move)
- `queue_depth_tests::depth_guard_count_in_rolls_back_on_drop`: existing test, unchanged → `cargo test -p camel-component-seda depth_guard` → 3 DepthGuard unit tests pass.
- `queue_depth_tests::fanout_gauge_stays_positive_while_blocked_subscriber_has_backlog` and `queue_depth_tests::fanout_stop_with_backlog_returns_depth_counts`: existing tests, unchanged → `cargo test -p camel-component-seda queue_depth_tests` → **5 passed** (3 DepthGuard unit tests + 2 fanout tests; proves the prod claim/commit/sampler wiring).
- Whole suite: `cargo test -p camel-component-seda` → exactly **97 passed, 0 failed** (baseline recorded @ base 6425e4662), doc-tests 0.
- Rustdoc link proof: `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc -p camel-component-seda --no-deps --document-private-items` → exit 0 (`[SedaEndpointState::depth]` and `[DepthGuard]` links resolve post-move).

**Acceptance:**
- `cargo test -p camel-component-seda` → 97 passed, 0 failed (identical to pre-move baseline).
- `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc -p camel-component-seda --no-deps --document-private-items` → exit 0.
- `cargo clippy -p camel-component-seda --all-targets -- -D warnings` → exit 0.
- `cargo fmt --check --all` → exit 0.
- Move evidence recorded: sha256 of `sed -n '54,58p'` and `sed -n '499,577p'` from `git show 6425e4662:crates/components/camel-component-seda/src/lib.rs` match the corresponding `depth.rs` blocks modulo exactly the five `pub(super)` insertions; `git diff --stat HEAD` shows only `lib.rs` + new `depth.rs`.
- `QUEUE_DEPTH_SAMPLE_INTERVAL` still `Duration::from_millis(250)`; moved items are `pub(super)` (crate-internal), no new public API; `mod queue_depth_tests` in `lib.rs` untouched (`git diff` shows zero changed lines inside it).

- [x] 1.1
