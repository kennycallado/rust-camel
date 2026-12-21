# Design: archive-entry-claims

## Probe + audit (mission deliverable 1)

All reads done against the worktree at `1c8ceddc4`.

### Parent flow (how the parent reaches the entry closure)

- `split_zip_bytes(parent: Exchange, bytes, config)` (zip_splitter.rs:86) and
  `split_tar_bytes(parent: Exchange, ...)` (tar_splitter.rs:236) receive the
  parent exchange **by value** — it is the streaming split expression's input
  exchange. On the declarative route the route handoff is already
  claim-preserving: for materialized bodies
  `step_compilers/splitting.rs::extract_bytes_from_body` builds the parent via
  `exchange.branch_clone()` (splitting.rs:336,420), and for streaming bodies
  the streaming variants call `branch_clone()` directly
  (splitting.rs:292,362), so a claimed input arrives at the
  splitter carrying its own split sibling (claimfamily: pipeline holds the
  envelope claim AND the exchange carries its own sibling).
- The `async_stream::stream!` block captures `parent`; the entry closure
  `move |entry| zip_entry_to_exchange(&parent, entry)` (zip:314) borrows it,
  and the closure lives inside
  `archive_reader_stream` (`archive_splitter.rs:154`) for the whole stream
  lifetime. **The parent's claim is therefore live at every entry
  construction** — splitting a sibling per entry is semantically correct and
  matches drainclaim: gauge holds parent + N entries; each releases
  independently; parent releases at stream end.
- TAR and TAR.GZ converge on the same path: both `split_tar_bytes` and the
  TAR.GZ variant delegate to `tar_entry_stream(parent, bytes, config)`
  (tar_splitter.rs:252-254 and 333-335), which owns the single entry closure
  (517-524). One fix in `tar_entry_to_exchange` covers plain TAR and TAR.GZ;
  no separate TAR.GZ edit is needed.

### Canonical claim-split semantics (camel-api, unchanged)

- `InFlightClaim::split()` (in_flight.rs:85+): mints a sibling against the
  same gauge, +1, original stays live. `InFlightClaim` is deliberately not
  `Clone`.
- `Exchange::branch_clone()` (exchange.rs:334-336):
  `copy.in_flight_claim = self.in_flight_claim.as_ref().map(|claim| claim.split())`.
- `fragment_exchange(parent, body)` (camel-api/splitter.rs:537-550): builds
  `Message::new(body)` (which starts with EMPTY headers — message.rs:31-35),
  then overwrites `msg.headers` with the parent's clone, `Exchange::new`,
  copies `properties`, `pattern`, `otel_context`, then the identical
  claim-split expression (splitter.rs:548). All three builders use
  `Exchange::new`, so output, extensions, error, and correlation state start
  fresh on every fragment in both designs.

### Field-by-field comparison (probe question: is routing through `fragment_exchange` behavior-identical?)

| Field | `fragment_exchange` | `zip_entry_to_exchange` | `tar_entry_to_exchange` |
|---|---|---|---|
| body | new from arg | new from entry data | new from entry data |
| headers | parent clone (via overwrite of `Message::new`'s empty map) | parent clone (struct literal) | parent clone (struct literal) |
| properties | parent clone | parent clone − `PROPERTY_HTTP_CONTENT_TYPE_INHERITED` | same as zip |
| pattern | parent | parent | parent |
| otel_context | parent clone | parent clone | parent clone |
| claim split | YES | **missing** | **missing** |
| extras | — | strip `Content-Length`/`Content-Type`; 7 × `CAMEL_ZIP_ENTRY_*` stamps unconditionally + `CAMEL_ZIP_ENTRY_CRC32` when `Some` (zip_splitter.rs:364-392) | strip 2 headers; 5 × `CAMEL_TAR_ENTRY_*` stamps |

Routing through `fragment_exchange` and re-applying the archive deltas would
be behavior-identical for headers/properties/pattern/otel (its
`Message::new` empty-header seeding is overwritten wholesale; `Exchange::new`
fresh-state fields are identical). But it buys nothing: the extra deltas
(strips, property removal, stamps) would still be applied after, and the diff
churn plus the cross-crate call are pure risk. **Chosen seam: keep the
existing builders and add the claim split line(s)** — the exact
`fragment_exchange`/`branch_clone` expression, placed with the other parent
inheritance copies:

```rust
// claimfamily: each entry exchange is a fanout branch of the claimed
// parent — split a sibling claim onto it so the drain gauge stays
// covered while entries are in flight. Source claim stays intact.
ex.in_flight_claim = parent.in_flight_claim.as_ref().map(|claim| claim.split());
```

This is behavior-identical except the claim; unclaimed parents yield `None`
(no panic); zero `camel-api` changes (mission constraint honored).

### Canon spec read

`openspec/specs/observability/spec.md` "Requirement: Branch-exchange
construction splits the in-flight claim" (~:225) currently carves out:
"Fresh-construction fanout sites that assemble a new `Exchange` from parsed
entry data and carry no relation to a claimed parent (e.g. tar/archive
per-entry exchanges) are outside the helper's scope." The same requirement
already declares the split-fragment seam IN scope for "any equivalent
segment/streaming fragment builder ... because each fragment is a fanout
branch exchange of the parent". The archive entry builders copy the claimed
parent's properties/pattern/otel and are fanout branches — they ARE related to
a claimed parent, so the parenthetical carve-out misdescribes them. **Minimal
delta: MODIFIED requirement** narrowing the carve-out to sites that genuinely
carry no parent relation and naming the archive per-entry builders IN scope as
fragment-seam-equivalent builders. The six canonical scenarios of THIS
requirement (branch copy carries a split claim, sibling releases
independently, plain clone carries no claim, detached fanout copy keeps the
drain gauge nonzero, multicast branch copy outlives the parent claim, split
segment copy outlives the parent claim) are retained byte-identical in the
delta; the master-delegate-bridge scenario belongs to the preceding
"Context in-flight claim counts accepted-not-completed exchanges" requirement
and is untouched. Four scenarios are added (zip entry claim, tar entry claim,
archive entry claim releases independently and outlives the parent exchange,
unclaimed parent produces claim-free entries).

### Test matrix (executable)

Four named inline tests, two per splitter, in the existing `mod tests` of
`zip_splitter.rs` and `tar_splitter.rs`. Gauge harness =
`InFlightClaim::attach(&Arc<InFlightGauge>)` + `gauge.total()` (same harness
as `fanout_drainclaim_tests.rs`; public camel-api API). Fixtures: zip —
existing `make_zip_with_files(vec![("a.txt", b"aa"), ("b.txt", b"bbb")])`;
tar — existing `tar_archive(&[("a.txt", b'0', b"aa"), ("b.txt", b'0',
b"bbb")])` (regular-file entries). All stream polls bounded with
`tokio::time::timeout(2s)` (lint-unbounded-wait). Both claimed tests assert
the gauge sequence **1 → 3 → 2 → 1 → 0** with the drop order that proves the
delta's outlives requirement: attach (1) → both entries arrive (3) → **drop
the stream while still holding both entries** (2 — the parent exchange and
its claim release; the entries outlive it) → drop entry 1 (1) → drop entry 2
(0). Both unclaimed tests assert **0** throughout.

1. `zip_split_claimed_parent_splits_sibling_per_entry`:
   `gauge = Arc::new(InFlightGauge::new())`; parent exchange with the zip
   body; `parent.in_flight_claim = Some(InFlightClaim::attach(&gauge))`;
   assert total == 1;
   `let mut stream = Box::pin(zip_splitter(ZipSplitConfig::default())(parent))`;
   bounded-poll twice → two `Ok(entry)`; assert each
   `entry.in_flight_claim.is_some()`; assert total == 3 (parent stream still
   alive + two entries); drop `stream` while holding both entries →
   total == 2 (parent claim released; entries outlive the parent exchange);
   drop entry 1 → total == 1; drop entry 2 → total == 0.
2. `tar_split_claimed_parent_splits_sibling_per_entry`: identical shape with
   `tar_splitter(TarSplitConfig::default())` and the tar fixture.
3. `zip_split_unclaimed_parent_yields_claim_free_entries`: same fixture and
   polling, no claim attached; assert both entries
   `in_flight_claim.is_none()` and `gauge.total() == 0` after each step.
4. `tar_split_unclaimed_parent_yields_claim_free_entries`: same for tar.

No separate builder-only unit test (the streaming matrix exercises
`*_entry_to_exchange` through the production path). Verification command:
`cargo test -p camel-processor`. Existing-suite regression evidence: baseline
zip-filtered 65 passed / tar-filtered 56 passed at `1c8ceddc4`, re-run after
the fix (counts recorded in the task report and park).

## Decisions

1. **Seam**: add the one-line split in each builder (not `fragment_exchange`
   reuse) — minimal diff, no cross-crate touch, proven expression.
2. **Spec**: MODIFIED observability requirement (carve-out narrowed; archive
   builders IN scope); scenarios added; no new requirement, no other spec
   touched.
3. **Tests**: the four-test matrix above (claimed/unclaimed × zip/tar) in the
   inline test modules; gauge sequence `1→3→2→1→0` for claimed, `0` for
   unclaimed. Existing suites must stay green with recorded counts
   (baseline: zip 65 / tar 56 at `1c8ceddc4`).

## Risk / rollback

Two additive lines + tests; rollback = revert the two lines. No schema, config,
or public API surface change.
