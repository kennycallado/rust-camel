# Tasks: routes-glob-mixed-families

Single-phase plan (blessed spec: `specs/dsl/spec.md`, hash
`f9e97830…`; design: `design.md`). Baselines recorded at STAGE 1:
camel-cli (flavor-regular,exec) 1279 passed / 47 suites (raw evidence
`before-cli.out` under the mission tmp); camel-dsl 1584 passed / 51 suites
(re-verified by the spec-bless expert on this worktree, `--offline`).

## Task 1.1: Repeatable `--routes` flag reaching resolution (camel-cli production + unit tests)

Files:
- `crates/camel-cli/src/main.rs` (modified — Run variant flag + doc comment, clap parse test)
- `crates/camel-cli/src/commands/run.rs` (modified — production only: `run()` body, `WatchSpec` field, `resolve_route_patterns_with`, reload re-resolve site)
- `crates/camel-cli/src/commands/run_tests.rs` (modified — existing call sites to the new signature AND all new resolver tests; run.rs has no inline tests module — the `// Tests` marker at run.rs:961 is followed by `#[cfg(test)] #[path = "run_tests.rs"] pub(crate) mod tests;` (:977-979), so a new inline module would collide E0428)

Steps:
1. In `main.rs` `Commands::Run`: replace `routes: Option<String>` with
   `routes: Vec<String>` (same `#[arg(long, value_name = "GLOB")]`). Update
   the doc comment (:52) to name the repeatable, mixed-family form, e.g.:
   "Glob pattern for route files; repeat to mix families, e.g. `--routes
   'routes/*.yaml' --routes 'routes/*.json'` (overrides Camel.toml routes
   config)".
2. In `main.rs` the `Commands::Run { routes, .. }` destructure and the
   `commands::run::run(routes, ..)` call: pass the `Vec<String>` through
   unchanged — the call site is positional (:214), so no main.rs edit is
   needed beyond step 1.
3. In `commands/run.rs` `run()` (:674): rename the parameter
   `routes_override: Option<String>` to `routes: Vec<String>`; insert
   `let routes_override: Option<Vec<String>> = (!routes.is_empty()).then_some(routes);`
   as the FIRST statement of the body (the :723 and :731 uses of
   `routes_override` stay unchanged — absent flag = empty vec = `None`,
   preserving config/default fallback).
4. `WatchSpec.routes_override`: `Option<String>` → `Option<Vec<String>>`
   (field :154, construction :731, reload clone :525). The reload re-resolve
   (:561) needs no logic change — type-follows.
5. `resolve_route_patterns_with` (:812): change parameter to
   `routes_override: &Option<Vec<String>>`; override branch returns
   `ov.clone()` (the ordered list) instead of `vec![ov.clone()]`. Doc
   comment above it: `Some(override)` ⇒ the override list verbatim.
6. `resolve_route_patterns` (:953) signature follows; body unchanged.
7. Update existing call sites in `commands/run_tests.rs` (:75, :88, :107):
   `&Some(glob.clone())` → `&Some(vec![glob.clone()])` (and the :88/:107
   single-string cases wrap in `vec![...]`). Do not change assertions.
8. Add the new tests below: the two parse tests in `main.rs` as a NEW
   sibling module `#[cfg(test)] mod run_routes_flag_tests` placed after
   `run_config_env_tests` (ends :386, before the bare `mod tests` at :388),
   with `use super::Cli; use clap::CommandFactory as _;` — following the
   existing per-topic module convention (`run_otel_flags_tests` :286,
   `run_config_env_tests` :343). ALL resolver tests go in
   `commands/run_tests.rs` next to the existing resolver tests
   (`resolver_returns_unexpanded_globs`, :70).

Tests (new; exact vectors from blessed design §Test plan):
- name `parse_two_routes_occurrences_reach_run_as_ordered_list`
  (main.rs tests)
  - setup: none (pure clap parse).
  - action: `Cli::command().try_get_matches_from(["camel", "run",
    "--routes", "routes/a.yaml", "--routes", "routes/b.json"])`, then
    extract the run subcommand's `routes` values.
  - assert: values are exactly `["routes/a.yaml", "routes/b.json"]` in that
    order.
  - command: `cargo test -p camel-cli --no-default-features --features
    flavor-regular,exec parse_two_routes_occurrences`
  - expected: fails before step 1 (arity 1 drops or errors on the second
    occurrence), passes after.
- name `routes_value_keeps_comma_literal` (main.rs tests)
  - setup: none (pure clap parse).
  - action: `Cli::command().try_get_matches_from(["camel", "run",
    "--routes", "routes/a.yaml,routes/*.json"])`, extract the run
    subcommand's `routes` values.
  - assert: exactly one element `["routes/a.yaml,routes/*.json"]` — the
    comma stays literal (clap's default has no `value_delimiter`; pins the
    SHALL "never split on delimiters").
  - command: `cargo test -p camel-cli --no-default-features --features
    flavor-regular,exec routes_value_keeps_comma_literal`
  - expected: passes before AND after (characterization lock on the clap
    default).
- name `resolve_two_occurrences_return_ordered_list` (run_tests.rs)
  - setup: none.
  - action: `resolve_route_patterns(&Some(vec!["routes/*.yaml".into(),
    "routes/*.json".into()]), &Some(vec!["other/*.yaml".into()]))`.
  - assert: result is exactly
    `vec!["routes/*.yaml", "routes/*.json"]` — argument order, unexpanded,
    and the config list `["other/*.yaml"]` is NOT used (falsifiable per
    blessed scenario 2's GIVEN).
  - command: `cargo test -p camel-cli --no-default-features --features
    flavor-regular,exec resolve_two_occurrences`
  - expected: fails before (type mismatch), passes after.
- name `resolve_single_occurrence_is_one_pattern_override` (run_tests.rs)
  - setup: none. action: `resolve_route_patterns(&Some(vec!["routes/*.yaml".into()]),
    &Some(vec!["other/*.yaml".into()]))`.
  - assert: exactly `vec!["routes/*.yaml"]` — one-pattern override wins
    over the config list.
  - command: `cargo test -p camel-cli --no-default-features --features
    flavor-regular,exec resolve_single_occurrence`
  - expected: fails before, passes after.
- name `resolve_empty_config_falls_back_to_default_glob` (run_tests.rs)
  - setup: none. action: `resolve_route_patterns(&None,
    &Some(Vec::new()))`.
  - assert: exactly `vec!["routes/*.yaml"]` (default glob;
    `default_patterns()` at run.rs:799).
  - command: `cargo test -p camel-cli --no-default-features --features
    flavor-regular,exec resolve_empty_config_falls_back`
  - expected: passes before AND after (characterization lock on the
    empty-config fallback).
- name `resolve_multi_entry_config_list_verbatim_in_declared_order`
  (run_tests.rs)
  - setup: none. action: `resolve_route_patterns(&None, &Some(vec![
    "r1/*.yaml".into(), "r2/*.json".into()]))`.
  - assert: exactly `vec!["r1/*.yaml", "r2/*.json"]` — multi-entry config
    list verbatim, in declared order (pins blessed scenario "Absent flag
    uses the config list verbatim").
  - command: `cargo test -p camel-cli --no-default-features --features
    flavor-regular,exec resolve_multi_entry_config_list`
  - expected: passes before AND after (characterization lock).

Existing tests to keep green (updated call sites only, unchanged asserts):
`none_returns_defaults_verbatim` (run_tests.rs:53-69),
`resolver_returns_unexpanded_globs` (:70-84), `override_passthrough_untouched`,
`config_routes_passthrough_untouched`, `literal_test_doc_path_reaches_discovery`.

Acceptance:
- `cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec` exits 0 with 1285 passed / 0 failed / 47 suites
  (1279 baseline + 6 new tests); no existing test regressed.
- `git diff --stat -- crates/` shows ONLY the three files listed above (the
  openspec change dir is exempt).
- `cargo clippy -p camel-cli -- -D warnings` exits 0 AND
  `cargo clippy -p camel-cli --no-default-features --features
  flavor-regular,exec --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.1

## Task 1.2: Discovery characterization tests for mixed-family patterns (camel-dsl, tests-only)

Files:
- `crates/camel-dsl/src/discovery.rs` (modified — `#[cfg(test)]` module ONLY; no production change)

Steps:
1. Locate the existing discovery tests module and the tempdir + inline
   route-document fixture style it uses: JSON route docs shaped
   `{"routes":[{"id": ..., ...}]}` with tempdir glob fixtures at
   discovery.rs:1488-1527 and more at :1800+ — reuse that established style
   (do NOT use the synthetic `routes/api.yaml` error-class strings at
   :1253).
2. Add the three tests below. Do NOT touch any non-test code in the crate.

Tests:
- name `multi_pattern_mixed_families_load_in_argument_order`
  - setup: tempdir with `routes/a.json` containing one JSON route with id
    `from-json` and `routes/b.yaml` containing one YAML route with id
    `from-yaml` (same minimal route shape the existing fixtures use).
  - action: `discover_routes(&[format!("{}/routes/*.yaml", dir),
    format!("{}/routes/*.json", dir)])`.
  - assert: Ok, and route ids are exactly `["from-yaml", "from-json"]` in
    that order — argument order, deliberately distinct from ascending
    file-name order (`a.json` would sort first), pinning spec scenario
    "Two occurrences override the config list and load both families".
  - command: `cargo test -p camel-dsl multi_pattern_mixed_families`
  - expected: passes before AND after (characterization lock — this is the
    first multi-pattern discovery test; it fails only if a future change
    breaks per-pattern authorization or ordering).
- name `broad_occurrence_refuses_json_beside_explicit_occurrence`
  - setup: same tempdir fixture as above (`a.json` + `b.yaml`).
  - action: `discover_routes(&[format!("{}/routes/*", dir),
    format!("{}/routes/*.json", dir)])`.
  - assert: Err with variant `JsonRequiresExplicitPattern` whose `path`
    names `a.json` and whose `pattern` is `<dir>/routes/*` — pinning spec
    scenario "Broad occurrence still refuses JSON beside a JSON-targeting
    occurrence" (per-pattern independence).
  - command: `cargo test -p camel-dsl broad_occurrence_refuses_json`
  - expected: passes before AND after (characterization lock).
- name `matches_within_one_pattern_are_ascending_by_file_name`
  - setup: tempdir with `routes/a.yaml` (route id `zeta`) and
    `routes/b.yaml` (route id `alpha`) — ids deliberately REVERSED relative
    to file names.
  - action: `discover_routes(&[format!("{}/routes/*.yaml", dir)])`.
  - assert: Ok, route ids exactly `["zeta", "alpha"]` — ascending file-name
    walk order under one pattern, not id-sorted order (pins the SHALL
    "within one pattern, matches in ascending file-name order per
    directory").
  - command: `cargo test -p camel-dsl matches_within_one_pattern_are_ascending`
  - expected: passes before AND after (characterization lock).

Acceptance:
- `cargo test -p camel-dsl` exits 0 with the three new tests passing and
  1587 passed / 0 failed / 51 suites (1584 baseline + 3).
- `git diff crates/camel-dsl/src/discovery.rs` touches ONLY the
  `#[cfg(test)]` module (verify: diff hunk headers contain `mod tests` or
  `#[cfg(test)]` context; no production symbol changes).
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.2

## Task 1.3: Crate README rows for the repeatable flag (camel-cli docs)

Files:
- `crates/camel-cli/README.md` (modified — two `--routes` mentions only)

Steps:
1. `:95` options block row becomes: `--routes <GLOB>   Route file glob;
   repeat to mix families, e.g. --routes 'routes/*.yaml' --routes
   'routes/*.json' (overrides Camel.toml routes config)`. Keep the existing
   column alignment style of the block.
2. `:150` sentence becomes: "The `--routes` flag overrides whatever `routes`
   is set to in the config file; repeat it once per family to load YAML and
   JSON route files in one run."
3. No other README changes; no `docs/**` edits (that is a recorded master
   park item: `docs/src/getting-started/cli.md:47`).

Tests: none (docs-only task).

Acceptance:
- `git diff crates/camel-cli/README.md` shows exactly two changed hunks at
  the two sites above; nothing else.
- `grep -c "repeat" crates/camel-cli/README.md` ≥ 2.
- `bash scripts/gates-local.sh`-relevant subset for docs: no Rust gates
  affected; the full gate sweep runs at STAGE 4.

- [x] 1.3
