# Proposal: docs-census-residue

## Why

Two documentation defects, both follow-ups from mission 711's holistic review, neither fixable by the mission that found them:

1. **rc-n5d4l — `camel-cli` and `camel-dsl` CONTEXT.md log-policy site tables under-list their crates' annotated sites.** Mission 711's census of `camel-processor` (`rc-zmj25`) established the method; the same mechanical census run on the two crates named in this order finds 22 marker hits in `camel-cli/src/` (19 annotated `error!` call sites + 3 doc-comment mentions) against 11 table rows, and 5 marker hits in `camel-dsl/src/` against 3 rows. The `camel-cli` rows also carry drifted line numbers and one site (`BootHandle` teardown in `run.rs`) that no longer exists in the crate.
2. **rc-v7idy — ADR-0093 TLS provider prose is stale.** `docs/adr/0093-mail-component-posture-and-header-classes.md` still describes the pre-seam stack: "IMAP TLS uses rustls with the ring provider" (l.49), "`camel-cli` installs ring as the default at startup" and "falls back to ring" (ll.55-56), "The IMAP side builds its own ring-only configuration" (l.58), and the limitations list item "Under a non-ring process default provider, SMTP TLS follows that provider until bd rc-2bofp lands" (l.289). `rc-2bofp` closed 2026-12-10 (landed as `1f7bf14c9`): eleven ring TLS surfaces flipped to the ADR-0106 seam; ADR-0106 Decision 6 prescribes the exact replacement sentences, and the canonical spec (`openspec/specs/mail-component/spec.md`) already records the landed posture.

## What Changes

- **Item 1 (CONTEXT census, `camel-cli`):** run the census the CONTEXT files themselves define (`grep -rn "log-policy:" crates/camel-cli/src/`), correct the ADR-0012 site table to the 19 call sites in the existing 4-column row format (`Symbol | File:Line | Code / class | Description`), update the intro counts, drop the one row whose site no longer exists in the crate, and remove the five cross-listed `camel-bundles` rows (not `camel-cli` census hits; their anchors are stale — follow-up bd).
- **Item 1 (CONTEXT census, `camel-dsl`):** same method — 5 hits, 5 rows in the existing `File | Line | Category | Annotation` format, intro counts corrected.
- **Item 2 (ADR-0093, status prose only):** correct the provider sentences Decision 6 prescribes, the two consequences of the `lettre` no-injection limitation that the seam landing made false, and the limitations list item whose "until rc-2bofp lands" tail landed. The `lettre` 0.11 no-injection-point limitation itself stays (arguably still true — `lettre` is 0.11.26 in-tree and the limitation is not recorded as fixed); the Status line stays (still true; l.47 already carries the ADR-0106 supersede pointer).
- **Follow-up bd:** one issue for the census residue beyond the two crates in scope (`camel-bundles` carries markers whose anchors are cited stale in the old `camel-cli` table, plus the wider ~25-crate no-table gap already recorded in `rc-n5d4l`).
- **Excluded:** everything else. No `crates/**/src/**`, tests, manifests, `Cargo.lock`, `.opencode/*`, `.github/*`, `flake.nix`, ADR-0106 (mission 711 finished it). Census stops at the two crates per the mission order.

## Acceptance criteria

- Each in-scope annotated log call has exactly one row in its crate's existing table format. Each row cites that call's marker line. Doc-comment mentions and out-of-crate sites have no rows.
- Every ADR-0093 line changed names a fact the landed work made false; each such line is listed in the change design and the park with its evidence (bd closure record, commit `1f7bf14c9`, ADR-0106 Decision 6, spec canon).
- Sentences judged still-true are left unchanged and the reason is recorded in the park.
- The verified census has no ambiguous sites. If the implementation census finds an ambiguous site, mark it `unclassified` and file a follow-up bd rather than guessing.
- `openspec validate docs-census-residue --type change` passes with `skip_specs: true`.
- Gates recorded with exit codes: `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`, `cd docs && mdbook test` (docs/** changed), `cargo fmt --check --all`. No workspace build, no `gates-local.sh` — the change cannot move code (mission order).

## Risk budget

Docs-only: no behaviour, no API, no spec-canon movement. `skip_specs: true` — checked: `grep -rn "log-policy" openspec/specs/` finds nothing (no spec pins the CONTEXT site tables); `openspec/specs/mail-component/spec.md` already pins the landed seam posture (ll.131-136, scenarios at l.180+), which is the target state the ADR-0093 prose is being brought into — this change edits the mirror, not the canon. Risk is limited to misquoting repository state in the ADR or a table row without a census hit; both are review-refusal conditions in the mission order.

Affected crates: none (docs only). bd: `rc-n5d4l`, `rc-v7idy`.
