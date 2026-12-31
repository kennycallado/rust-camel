# Proposal: delivery-completion-adr

## Why

The archived change `delivery-completion-contract` (mission 844, 2026-12-27) recorded the cross-component delivery and publication completion contract in `openspec/specs/delivery-completion-semantics/spec.md`. The e_opus ruling of 2026-12-27 approved the ADR topic. Follow-up ticket `rc-4v76j` owns the ADR.

The repository has no single decision record that states why the contract keeps protocol differences explicit. Today the choice exists only in the archived design. A durable ADR binds new components to the stage vocabulary and to an honest capability matrix.

## What Changes

Included:

- Add `docs/adr/0110-delivery-completion-semantics.md` with `Status: Proposed`, the five-stage vocabulary, the per-protocol completion, uncertainty, observable-signal, timeout, and capability rules, and cross-references to ADR-0024, ADR-0027, ADR-0066, and ADR-0090.
- Link `openspec/specs/delivery-completion-semantics/spec.md` as the normative source. The ADR is a concise decision record and does not restate the spec.
- Add `proposal.md`, `design.md`, and `tasks.md` under `openspec/changes/delivery-completion-adr/` with `skip_specs: true` and a stated reason.

Excluded:

- No runtime code, manifest, workflow, or `flake.nix` edits.
- No canonical spec or archived spec edits. The spec is normative and the ADR cites it.
- No ADR index edit. The repository has no static index. `scripts/mdbook-adrs.py` generates one at build time.
- No edits to `CONTEXT-MAP.md`, `AGENTS.md`, or `.opencode/**`.
- No bd create or close, no merge, push, tag, or archive.

Affected crates: none. Documentation only. Tracking: bd `rc-4v76j` (discovered from `rc-h06p3`).

## Acceptance criteria

- `docs/adr/0110-delivery-completion-semantics.md` records the stage model, per-protocol completion rules, uncertainty, observable signals, timeouts, and the capability matrix summary. It cites ADR-0024, ADR-0027, ADR-0066, ADR-0090, and the canonical spec.
- The ADR carries `Date`, `Status`, `Source`, `Amends: none`, `Cross-refs`, `Context`, `Decision`, and `Consequences` headers. A `Governance mapping` line is included only if the mission wording names a wrong ADR.
- `openspec validate delivery-completion-adr --type change --strict --json` passes with `skip_specs: true`. If the tool rejects `skip_specs`, the mission parks `blocked: scope-stop` instead of adding a delta.
- `cargo xtask lint-doc-links`, `cargo xtask lint-ignore`, `(cd docs && mdbook test)`, and `bash scripts/gates-local.sh` exit 0. `cargo xtask lint-context-citations` runs only if `CONTEXT-MAP.md` changes, which this change does not plan.

## Risk budget

This change edits documentation only. It changes no runtime behavior, public API, or default. The main risk is an inaccurate protocol claim or a stale cross-reference. Every cited ADR number, option default, and bound must match the canonical spec and the live ADR directory. Behavior changes belong to the component follow-up slices.
