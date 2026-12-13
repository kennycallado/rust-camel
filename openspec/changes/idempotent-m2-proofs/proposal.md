# Proposal: idempotent-m2-proofs

## Why

ADR-0105 mission 2 landed and bd `rc-youft` (closed 2026-12-12) records: "Landed as
`de9bb62d1` ... Red on main then green with byte-identical probes: rc-4tfro, rc-svsdw,
rc-1lgfm, the eager:true window and the cancellation wedge." Provenance caveat verified at
dispatch: `de9bb62d1` is the bd-recorded branch commit; it is unreachable from `main`'s
history — main's history was rebuilt on 2026-12-12 and `e1acfbb31` is its parentless root
commit, so pre-rebuild commits including `de9bb62d1` are unreachable (`git rev-list --count
main` → 15). The M2 content sits on `main` in `e1acfbb31`. Three tickets still name the
same sentence in their bodies:
"Mission 2 must prove this red on main and green after." Nobody has reconciled the tickets
against the landing. They stay open until an independent party names the exact test that
carries each proof and records the run evidence.

This mission produces that proof. It is a report, not a product change.

## What Changes

- Run the proof gates on current `main` (post-M2 code): the camel-processor idempotent
  lib suite and the full crate suite; record exit codes and the exact probe test names.
- Map each ticket to its proof test and its decisive assertions:
  - `rc-4tfro` — delivery future dropped during the child keeps the reservation; the next
    delivery must take over, not skip.
  - `rc-svsdw` — claim write with a lost response returns `Err` while the write may land;
    the retry must fail loudly, never skip.
  - `rc-1lgfm` — restart after a failed release keeps the claim; the restarted delivery
    must fail loudly, never skip.
- State the Redis-backend fidelity position for `rc-svsdw` (mock injection vs live lanes).
- Name any ticket whose silent-loss path has no test that would fail on pre-M2 code.
- Hand the master a paste-ready `close_sentences` block in the park report.

Excluded: no product code, no spec deltas (`skip_specs: true`; the normative text landed
with M2), no bd close, no merge, no push, no archive.

## Acceptance criteria

- `cargo test -p camel-processor --lib idempotent` exits 0 on the worktree (checkout of
  `main` at `125c82467`; the M2 probes are already in tree), and the three probe names
  appear in the passing set.
- `cargo test -p camel-processor` exits 0.
- `openspec validate idempotent-m2-proofs --type change` exits 0.
- The mapping table names, per ticket: the proof test, the drop/loss injection mechanism,
  and the assertion that fails on pre-M2 code.
- The park JSON passes a structural check: `status` field, the five section keys
  (`mapping_table`, `run_evidence`, `redis_deferral`, `gaps`, `close_sentences`), the
  exact ids `rc-4tfro`, `rc-svsdw`, `rc-1lgfm`, and one close sentence or `not-covered`
  verdict per ticket; a failed gate parks the `blocked` shape instead.
- The red side is quoted from the M2 archive (`tasks.md` EXPECTED RED lines) and the
  landing commit message, with provenance labels: the `de9bb62d1` message quote is marked
  "bd-recorded hash, unreachable from main's history", and the reachable-history evidence
  (`git log -S fail_claim_lost_response main` → `e1acfbb31`) sits beside it. Old commits
  are not rebuilt.
- The bd-hash/history discrepancy is recorded as a named gap in the park report.
- Any uncovered path is named plainly with its file path.

## Risk budget

- The only deliverable is evidence and prose; a wrong mapping is the main risk and is
  caught by the reviewer pass on the final mapping.
- If a proof gate fails, the mission stops and parks a `blocked` report (failing command
  verbatim, exit code, failing path or missing probe); it does not fix product code, and
  the park makes no claim about evidence it did not produce.
- Disk: the cargo target lives on `/home/shared/tmp`; the mission checks for 55 G free
  before building and deletes its target at park.
