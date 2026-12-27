# Proposal: user-telemetry-contract

## Why

Epic `rc-e6324` records one ruling from 2026-11-15: users never create spans
and never open label sets. The runtime owns the span tree. Users add
namespaced attributes to the engine-owned route root span and record values
into instruments declared in configuration whose label values are fixed at
load.

Two slices already landed on `main`. The `metric` route step and the
`[[observability.metrics.instruments]]` declaration are implemented. The
`user-telemetry-metrics` spec states the closed-set rules. The remaining gap
is the naming and contract layer:

- No ADR states the thesis, the rejected alternatives, and the citations.
- `trace-model` does not define the route-level `trace.attributes` surface.
- `component-metrics-emission` still lists three closed-set sources. The
  configuration-declared label value set is a fourth source.
- `metrics-configuration` does not document `metrics.instruments`, although
  the configuration schema does.

## What Changes

Included:

- New ADR `docs/adr/0108-user-defined-telemetry.md`. The ticket calls it
  ADR-0100, but `0100-confined-json-schema-reference-resolution.md` already
  exists. The next free number is 0108. The ADR states the thesis, the scope,
  the consequences, the rejected alternatives, and cites ADR-0032, ADR-0090,
  and ADR-0091.
- Delta spec `trace-model`: route-level `trace.attributes` attached to the
  route root span at root-span close. No user span name, no duration
  attribute, no span events, and no behaviour steering.
- Delta spec `component-metrics-emission`: the "Label values are closed sets"
  requirement names a fourth source. Values declared in configuration are
  validated at load and recognised by `lint-metric-labels`.
- Delta spec `metrics-configuration`: a new requirement documents
  `[observability.metrics] instruments` and its load-time validation.

Excluded:

- No runtime implementation. The route `trace` DSL field, the lint
  recognition, and the docs edits are follow-ups in `design.md`.
- No edits under `crates/**`, `.github/**`, `.opencode/**`, `flake.nix`,
  `CONTEXT-MAP.md`, README, or `openspec/specs/**`.
- No new bd tickets beyond the implementation follow-ups filed from
  `design.md` under the 2026-12-27 e_opus ruling
  (`ruling-eopus-rc-hf9ah-2026-12-27.md`).

## Acceptance criteria

- `docs/adr/0108-user-defined-telemetry.md` exists and carries the thesis,
  the citations, the consequences, and the rejected alternatives.
- The three delta specs validate:
  `openspec validate user-telemetry-contract --type change --json` exits 0.
- MODIFIED requirements keep the canonical requirement title.
- Each new or modified requirement has at least one scenario.
- `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`, and
  `cargo xtask lint-metric-labels` exit 0.
- `bash scripts/gates-local.sh` exits 0 with its actual per-gate results
  recorded; no changed-crate lane is required because no Rust or manifest
  file changed.

## Risk budget

This change edits one ADR and three delta specs. It changes no runtime
behaviour and no canonical spec. The main risk is wording that promises a
surface the follow-up cannot implement. Every requirement must name an
implementable rule and a checkable scenario. The cited code sites, config
keys, and error names must match the live tree.

Tracking: bd `rc-hf9ah` (parent epic `rc-e6324`).
