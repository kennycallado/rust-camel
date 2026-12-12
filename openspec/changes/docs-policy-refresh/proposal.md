# Proposal: docs-policy-refresh

## Why

Two documentation defects landed as follow-ups from other missions; neither can be fixed by the mission that caused it:

1. **rc-96ty7 — ADR-0106 status prose is stale.** `docs/adr/0106-tls-provider-policy.md` still describes the `rustls` 0.23.48 + `ureq` 3.6.0 pair as held back and mission 1 as pending. Both missions landed on 2026-12-10 (mission 1 = bd `rc-2bofp`, closed, landed as `1f7bf14c9`; mission 2 = bd `rc-nzz4t`, closed, landed as `4d7387be5`). The ADR's status header and migration-state lines now say false things about repository state; the hold sentence names versions (`0.23.47`, `3.5.2`) that are no longer run.
2. **rc-zmj25 — the `camel-processor` CONTEXT.md log-policy site table under-lists the crate's annotated sites.** The table (updated by mission 700 to 16 rows) still misses 12 `// log-policy:` markers that a mechanical census of `crates/camel-processor/src/` finds: 28 markers total vs 16 table rows. The section itself admits the under-listing and points at bd.

## What Changes

- **Item 1 (ADR-0106, status prose only):** correct the status header, the trigger-paragraph hold sentence, and the `## Migration` state lines so they record the landed missions instead of pending ones. No decision is reworded, re-opened, or added.
- **Item 2 (CONTEXT.md census):** run a mechanical census (`grep -rn "log-policy:" crates/camel-processor/src/`), correct the ADR-0012 site table to 28 rows in the existing 4-column format, and update the section intro counts and the under-listing caveat that the census closes.
- **Excluded:** everything else. No `crates/**/src/**`, tests, manifests, `Cargo.lock`, `.opencode/*`, `.github/*`, `flake.nix`, ADR-0099. The census stops at `camel-processor` per the mission order; other crates are follow-up bd work, not this change.

## Acceptance criteria

- Every ADR-0106 line changed names a fact the landed missions made false, and the park lists the evidence (bd closure records) for each.
- Every new CONTEXT.md table row corresponds 1:1 to a census marker hit; no row is invented; row format matches the existing table.
- The census command and its full output are recorded in the change design and the park.
- `openspec validate docs-policy-refresh --type change` passes with `skip_specs: true`.
- Gates recorded: `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`, `cd docs && mdbook test` (docs/** changes), `cargo fmt --check --all`, `openspec validate`.

## Risk budget

Docs-only: no behaviour, no API, no spec-canon movement (`skip_specs: true` — nothing under `openspec/specs/**` pins the ADR's status prose; checked: `grep -rn "0106\|tls-provider-policy" openspec/specs/` finds only the mail-component seam references, which describe the landed posture, not the ADR's status header). Risk is limited to misquoting repository state in the ADR or adding a table row without a census hit; both are review-refusal conditions in the mission order.

Affected crates: none (docs only). bd: `rc-96ty7`, `rc-zmj25`.
