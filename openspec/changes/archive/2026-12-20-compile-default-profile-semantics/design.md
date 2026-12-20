# Design: compile-default-profile-semantics

## Probe findings (compile path)

`crates/camel-cli/src/compile/sources.rs`:

- `validate_profile_name` (:623-633) rejects only empty/`.`/`..`/path separators/control chars — `"default"` is accepted.
- Selected-profile loop (:887-929): each deduplicated `--profile <name>` is validated, then looked up as a top-level table in the config document, then in include tables in resolution order. A found section is parsed, wrapped under the selected profile name (:918 — `default` only because that is the name selected here), and re-serialized as a synthesized `<name>.profile.toml` entry with `StoreEntryKind::Profile` (source formatting is NOT preserved) and appended to `config_references`. On a `[default]`-carrying config, `--profile default` therefore finds `[default]` itself and synthesizes `default.profile.toml` containing a re-serialized copy of that same section — self-referential selection, duplicated content.
- Strict gate (:931-948): fires only when the document carries profile structure and declares none of the selected profiles. With `--profile default`, `has_selected_profile` is true (`default` section present), so the gate passes — no fail-closed violation.
- Profile-less compile of a `[default]`-carrying config stays green through the `!selection.profiles.is_empty()` guard (empty-profiles guard).

## Probe findings (runtime mirror)

`camel-config::config::apply_profile` (:3537-3553): with `Some("default")`, `has_selected_profile(config, ["default"])` is true → `select_profile_sections(config, ["default"])`. In `camel-dsl::config_semantics::select_profile_sections` (:100-122): `base = [default] section`, then the loop merges the `default` section into that same base — an idempotent self-merge — and `*value = base`. **The runtime accepts `CAMEL_PROFILE=default`; selection with `default` yields the same TOML VALUE as the no-profile selection** (both keep exactly the `[default]` content). Compile and runtime are symmetric: both accept, both selection-no-ops. Note the two compiled ARTIFACTS (with vs without `--profile default`) do NOT have identical contents — one embeds the extra `default.profile.toml` fragment — but they RESOLVE to equal configuration values.

## Decision: option (B) — lock current behavior with tests

- **(A) rejected**: reserving `default` in `validate_profile_name` (camel-cli) would make compile reject a selection the runtime accepts (`apply_profile` has no such reservation). That breaks compile/runtime parity. Restoring parity requires rejecting `default` in `apply_profile`/`select_profile_sections` — a camel-config/camel-dsl runtime change, OUT OF SCOPE per the mission order (reported here, not attempted).
- **(B) chosen**: tests only, camel-cli alone, parity preserved, no behavior change. Directly satisfies "Prefer the option that is cleanly implementable in camel-cli alone without breaking parity."

## Affected crates

- `camel-cli`: test code only — `tests/compile_command_test.rs` (executable end-to-end locks next to the existing `compile_repeated_profile_flag_is_deduplicated` test) and one unit-test extension in `src/compile/sources.rs` (validator contract). No production-logic edits.

## Architecture boundaries

Runtime (camel-config), DSL (camel-dsl `config_semantics`) and Components are untouched; they are read as parity references. The CLI compile surface is exercised through its existing public test seams (`camel_cli::compile::sources`, virtual-store decode, `compile_full` harness).

## Spec disposition

`skip_specs: true` (set in `.openspec.yaml`): option (B) changes no behavior — canon `openspec/specs/cli-compile/spec.md` has no profile-name-validation requirement to modify, and locking existing observable behavior with tests does not add, modify, or remove any requirement.

## Tests

1. `compile_default_profile_self_selection_is_locked` (`tests/compile_command_test.rs`): `[default]`-carrying config + `--profile default` → exit 0; exactly one profile entry `default.profile.toml`; the fragment PARSES to exactly the expected wrapper table (the compiler parses the section and re-serializes it under the selected profile name — sources.rs:916-926 — so source formatting is not preserved; assert `toml::from_str::<toml::Value>(fragment) == expected wrapper` where the wrapper maps `"default"` to the config's parsed `[default]` table, plus first line `[default]`); referenced exactly once in `config_references`.
2. `compile_default_profile_resolves_like_no_profile` (`tests/compile_command_test.rs`): the resolved configuration of the `--profile default` artifact equals the resolved configuration of the same compile without `--profile` — equality checked through the runtime discovery seam `camel_dsl::discover_virtual_store` (the same entry `config_compile_parity.rs` uses), asserting both resolutions retain a known non-default fixture value (e.g. `log_level = "info"` from `[default]`). Describes equal resolved configuration, not byte-identical runtime behavior.
3. `validate_profile_name_accepts_default` (unit, `sources.rs` test mod): `"default"` accepted — the contract option (A) would have inverted.
4. Regression set stays green: `--profile prod`/`prod.eu`, include-only rejection, dedup, empty-profiles guard (existing suites).

## Phases (optional)

Single-phase; omitted.
