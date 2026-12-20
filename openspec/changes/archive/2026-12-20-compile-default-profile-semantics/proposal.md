# Proposal: compile-default-profile-semantics

## Why

`camel compile --profile default` on a `[default]`-carrying configuration resolves the `[default]` section itself and synthesizes a `default.profile.toml` store fragment (`crates/camel-cli/src/compile/sources.rs` selected-profile loop). The runtime accepts the same selection (`CAMEL_PROFILE=default` → `apply_profile` finds the section, `select_profile_sections(["default"])` merges `[default]` into itself — a semantic no-op), so parity holds and there is no fail-closed violation. But the semantics — self-referential profile selection plus fragment content duplication — are untested and untracked (bd rc-qn1ku, surfaced by the e_glm stage-4 review of rc-f2bdx).

## What Changes

- **Decision recorded (see design.md): option (B) — lock the current behavior with explicit executable tests.** Option (A) (reserving `default` in `validate_profile_name`) is rejected: the runtime accepts a `default` profile selection, so a camel-cli-only reservation would break compile/runtime parity, and the runtime change needed to restore it is out of scope for this change.
- Tests in `camel-cli` locking: `--profile default` compiles, synthesizes exactly one `default.profile.toml` fragment whose parsed content is a re-serialized copy of the `[default]` section, references it once in the index, and resolves — through the `camel_dsl::discover_virtual_store` runtime seam — to the same resolved configuration as a compile without any `--profile` flag (observable parity).
- Unit-level lock: `validate_profile_name("default")` is accepted (the validator contract option (A) would have inverted).
- No behavior change: no source-logic edits in `sources.rs` beyond test code; `--profile prod` / `prod.eu`, include-only rejection, dedup, and profile-less `[default]` compile stay green.

## Acceptance criteria

- Explicit tests cover the locked `--profile default` semantics: fragment existence, fragment content (the `[default]` section, duplicated), single config-reference, and parity with the profile-less compile's resolved configuration.
- `validate_profile_name` unit test locks that `"default"` is accepted.
- Existing profile suites stay green: `prod`, `prod.eu`, include-only rejection, repeated-flag dedup, empty-profiles guard.
- Spec disposition: `skip_specs: true` — no behavior changes, so no canon delta (see design.md).

## Risk budget

- Zero-risk: tests only. Acceptable risk: none taken on runtime crates (camel-config / camel-dsl are read-only references for this change).
- Out of bounds: runtime changes to profile semantics; reserving `default` without a matching runtime change.

Affected crates: `camel-cli` (tests only). bd: rc-qn1ku.
