# Proposal: template-reload-on-exceptions-kind

## Why

bd rc-u5wt1 (audit rc-5u8co follow-up): `TemplateReload` sits in `DEFERRED_VARIANTS` in `crates/camel-dsl/src/compile.rs`, rejected as an `error_handler.on_exceptions` kind with a placeholder rationale ("pending an in-pipeline raise path decision"). The mission must decide with evidence: register or exclude. The probe (see design.md) enumerated every `CamelError::TemplateReload` raise/conversion site and found no built-in path that delivers the variant unchanged to a built-in route error handler: the producer render path deliberately maps render failures to `CamelError::ProcessorError`, exchange-time dynamic-endpoint creation drops the construction error, and every surviving `TemplateReload` raise is control-plane (endpoint creation, route-start lifecycle build, reload lifecycle commands). Decision: exclude, adopting the 24ba1ee9-pattern classification (`STARTUP_UNMATCHABLE_VARIANTS`) and replacing the deferred note with the audited raise-site inventory.

## What Changes

- `crates/camel-dsl/src/compile.rs` (source + test module only):
  - Doc comment of `supported_exception_kinds()`: delete the deferred paragraph; document the audited control-plane-only raise sites and the exclusion rationale.
  - Test module: move `"TemplateReload"` from `DEFERRED_VARIANTS` to `STARTUP_UNMATCHABLE_VARIANTS`; delete the now-empty `DEFERRED_VARIANTS` and its guard references; update stale comments and the deferred-pinning test name; add an explicit `ensure_known_exception_kind("TemplateReload")` rejection assertion.
- `docs/src/concepts/error-handling.md`: replace "deferred pending a lifecycle-path decision" with the decided exclusion.
- Excluded: no other crate, no `openspec/specs/` delta (`skip_specs: true` — canon `dsl/spec.md` pins the inventory rule and the `TemplateReload` rejection; this change preserves both exactly — see design.md "Spec disposition"), no ADR edits.

## Acceptance criteria

- Probe inventory with file:line for every non-test `TemplateReload` raise/conversion site recorded in design.md, each classified endpoint-creation / route-start / lifecycle-command / watcher-background, with exchange-time erasure paths audited; none delivers the variant unchanged to a built-in route error handler.
- `TemplateReload` classified in exactly one bucket (`STARTUP_UNMATCHABLE_VARIANTS`); classification guard green with all 33 variants accounted.
- `ensure_known_exception_kind("TemplateReload")` rejects as unknown (pinned by test).
- `cargo test -p camel-dsl --lib`, `cargo clippy -p camel-dsl --all-targets -- -D warnings`, `cargo fmt --check --all` green.
- bd rc-u5wt1 decision evidence recorded in design.md (bd itself is closed by the human/master, not by this mission).

## Risk budget

- Single crate (`camel-dsl`) + one doc file. Vocabulary and matcher stay byte-identical (no registration, no arm removal). Acceptable risk: comment/test churn only. Out of bounds: behavior changes to `exception_kind_matches`, new camel-api surface, spec canon edits, ADR edits, any change outside `camel-dsl` + `docs/src/concepts/error-handling.md`.

Bd: rc-u5wt1
