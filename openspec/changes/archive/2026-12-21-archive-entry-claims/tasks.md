# Tasks: archive-entry-claims

## camel-processor (zip splitter)

### Task 1.1: zip entry exchanges split the parent's in-flight claim

**Files:**
- `crates/camel-processor/src/zip_splitter.rs` (modified)

**Steps:**
1. In `zip_entry_to_exchange` (after `ex.otel_context = parent.otel_context.clone();`, before the entry-name stamping), add:
   ```rust
   // claimfamily: each entry exchange is a fanout branch of the claimed
   // parent — split a sibling claim onto it so the drain gauge stays
   // covered while entries are in flight. Source claim stays intact.
   ex.in_flight_claim = parent.in_flight_claim.as_ref().map(|claim| claim.split());
   ```
   (byte-identical expression to `Exchange::branch_clone` at
   `camel-api/src/exchange.rs:336` and `fragment_exchange` at
   `camel-api/src/splitter.rs:548`)
2. Add `use camel_api::in_flight::{InFlightClaim, InFlightGauge};` to the
   test module imports if not already present (keep existing imports intact;
   follow ADR-0091 one-module-per-`use`).
3. Add the two tests from the Tests block below inside the existing
   `mod tests` (they use the existing `make_zip_with_files` fixture helper).

**Tests:** (executable spec — name, arrange, act, assert)
- `zip_split_claimed_parent_splits_sibling_per_entry`: setup — `gauge =
  Arc::new(InFlightGauge::new())`, parent exchange with body
  `Body::Bytes(make_zip_with_files(vec![("a.txt", b"aa"), ("b.txt",
  b"bbb")]).into())`, `parent.in_flight_claim =
  Some(InFlightClaim::attach(&gauge))` (assert `gauge.total() == 1`), `let
  mut stream = Box::pin(zip_splitter(ZipSplitConfig::default())(parent))` →
  action — bounded-poll (`tokio::time::timeout(Duration::from_secs(2),
  stream.next())`) twice, unwrapping two `Ok(entry)` exchanges → assert —
  both entries have `entry.in_flight_claim.is_some()`; `gauge.total() == 3`;
  then drop `stream` WHILE STILL HOLDING both entries → `gauge.total() == 2`
  (the parent exchange and its claim release; the entries outlive it); drop
  the first entry → `gauge.total() == 1`; drop the second entry →
  `gauge.total() == 0`.
  NOTE the drop order is normative: the stream is dropped BEFORE the entries
  so the `== 2` reading proves each entry claim outlives the parent
  exchange, matching delta scenario "archive entry claim releases
  independently and outlives the parent exchange" (gauge path 1→3→2→1→0).
- `zip_split_unclaimed_parent_yields_claim_free_entries`: setup — same
  fixture and `zip_splitter(ZipSplitConfig::default())`, NO claim attached,
  fresh `InFlightGauge` → action — bounded-poll twice → assert — both
  entries `in_flight_claim.is_none()` and `gauge.total() == 0` after every
  step.

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/archive-entry-claims/target
  TMPDIR=/home/shared/tmp cargo test -p camel-processor --lib zip` exits 0
  with 0 failures (baseline 65 passed grows by exactly 2 → 67).
- `cargo fmt --check -p camel-processor` exits 0 (worktree target dir as
  above).
- `CARGO_TARGET_DIR=/home/shared/tmp/archive-entry-claims/target cargo
  clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- No camel-api file modified (`git diff --name-only` shows only
  `crates/camel-processor/**`).

- [x] 1.1

## camel-processor (tar splitter)

### Task 2.1: tar entry exchanges split the parent's in-flight claim

**Files:**
- `crates/camel-processor/src/tar_splitter.rs` (modified)

**Steps:**
1. In `tar_entry_to_exchange` (after `ex.otel_context = parent.otel_context.clone();`, before the entry-name stamping), add:
   ```rust
   // claimfamily: each entry exchange is a fanout branch of the claimed
   // parent — split a sibling claim onto it so the drain gauge stays
   // covered while entries are in flight. Source claim stays intact.
   ex.in_flight_claim = parent.in_flight_claim.as_ref().map(|claim| claim.split());
   ```
2. Add `use camel_api::in_flight::{InFlightClaim, InFlightGauge};` to the
   test module imports if not already present.
3. Add the two tests from the Tests block below inside the existing
   `mod tests` (they use the existing `tar_archive` fixture helper with
   `b'0'` regular-file typeflags, matching its existing call sites e.g.
   tar_splitter.rs:698-704).

**Tests:** (executable spec — name, arrange, act, assert)
- `tar_split_claimed_parent_splits_sibling_per_entry`: setup — `gauge =
  Arc::new(InFlightGauge::new())`, parent exchange with body
  `Body::Bytes(tar_archive(&[("a.txt", b'0', b"aa".as_slice()), ("b.txt",
  b'0', b"bbb".as_slice())]).into())`, `parent.in_flight_claim =
  Some(InFlightClaim::attach(&gauge))` (assert `gauge.total() == 1`), `let
  mut stream = Box::pin(tar_splitter(TarSplitConfig::default())(parent))` →
  action — bounded-poll (`tokio::time::timeout(Duration::from_secs(2),
  stream.next())`) twice, unwrapping two `Ok(entry)` exchanges → assert —
  both entries `in_flight_claim.is_some()`; `gauge.total() == 3`; drop
  `stream` WHILE STILL HOLDING both entries → `gauge.total() == 2` (the
  parent exchange and its claim release; the entries outlive it); drop the
  first entry → `gauge.total() == 1`; drop the second entry →
  `gauge.total() == 0`. Drop order is normative: the stream is dropped
  BEFORE the entries, so the `== 2` reading proves each entry claim outlives
  the parent exchange (delta scenario "archive entry claim releases
  independently and outlives the parent exchange"; gauge path 1→3→2→1→0).
- `tar_split_unclaimed_parent_yields_claim_free_entries`: setup — same
  fixture and `tar_splitter(TarSplitConfig::default())`, NO claim attached,
  fresh `InFlightGauge` → action — bounded-poll twice → assert — both
  entries `in_flight_claim.is_none()` and `gauge.total() == 0` after every
  step.

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/archive-entry-claims/target
  TMPDIR=/home/shared/tmp cargo test -p camel-processor --lib tar` exits 0
  with 0 failures (baseline 56 passed grows by exactly 2 → 58).
- `CARGO_TARGET_DIR=/home/shared/tmp/archive-entry-claims/target
  TMPDIR=/home/shared/tmp cargo test -p camel-processor` exits 0 (full crate
  lane; existing suites stay green — record the count line in the task
  report).
- `cargo fmt --check -p camel-processor` exits 0.
- `CARGO_TARGET_DIR=/home/shared/tmp/archive-entry-claims/target cargo
  clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- Task 2.1's changes touch only
  `crates/camel-processor/src/tar_splitter.rs` (the cumulative diff
  additionally carries Task 1.1's `zip_splitter.rs`).

- [x] 2.1
