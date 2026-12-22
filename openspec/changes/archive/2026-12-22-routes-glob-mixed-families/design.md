# Design: routes-glob-mixed-families

## Probe / audit findings

**Guard mechanics** (`crates/camel-dsl/src/discovery.rs`):
`discover_routes_inner` walks each pattern independently
(`for pattern in patterns`), computes `is_json_pattern =
pattern_targets_json(pattern)` per pattern (:672), and a matched `.json` file
under a non-JSON-targeting pattern fails with
`JsonRequiresExplicitPattern` (:699-705). `pattern_targets_json` (:245) is a
pure string predicate: lowercase, last path segment ends with `.json`.
`discover_routes(&[String])` has been plural since the camel-config crate
(`4289a48b9`); the guard is per-pattern, never global.

**Flag plumbing** (`crates/camel-cli/src/commands/run.rs`): `--routes` is clap
`Option<String>` on `Run` only (main.rs:52-54). `run()` (commands/run.rs:674) →
`resolve_route_patterns(&Option<String>, &Option<Vec<String>>)` (:953) →
`resolve_route_patterns_with` (:812): override ⇒ `vec![ov.clone()]` (the
single-family bottleneck); else non-empty config routes ⇒ config list; else
`default_patterns()`. `WatchSpec` (:150-156) carries `patterns`,
`routes_override`, `config_routes`; every reload pass re-resolves (:525-561).
Callers of `run()`: exactly one (main.rs:214). `resolve_route_patterns*` test
call sites: run_tests.rs:63,75,88,107.

**Camel.toml already mixes families**: `camel_config.routes: Vec<String>`
already flows through the plural path — the bd report's need is met for config
users today; the flag is the gap.

**Glob-brace probe (pinned glob 0.3.4, runtime, tempdir fixture
a.yaml/b.json/c.txt)**:
- `dir/*.{yaml,json}` → **0 matches**
- `dir/{a.yaml,b.json}` → **0 matches**
- `dir/*.{ya,y}ml` → 0 matches; plain `dir/*.yaml` → matches.
The pinned `glob` crate has no brace alternation. A brace-glob option would
require a hand-rolled expansion dialect (nesting, escapes, combination caps)
inside `camel-dsl`, plus the identical rule mirrored in `camel compile`
(`compile/sources.rs:540` calls `pattern_targets_json` on declared patterns)
to keep the two authorization sites honest.

**Canon**: no spec requirement holds the broad-pattern JSON refusal rule — it
is code + tests only. The reserved-suffix gate IS canon
(`dsl/spec.md:257` "Reserved test suffix in route discovery"). Spec references
to `--routes` (dsl:261,288; mock-testkit:825) are singular-phrased scenarios
that remain valid under a repeatable flag; nothing pins arity 1.

## Chosen option: repeatable `--routes` (bd proposal option A)

- **`main.rs`**: `routes: Vec<String>` (`#[arg(long, value_name = "GLOB")]`);
  clap collects occurrences in order; absent ⇒ empty vec.
- **`run()`** (`commands/run.rs`): keeps parameter `routes: Vec<String>`;
  converts internally at the top —
  `let routes_override: Option<Vec<String>> = (!routes.is_empty()).then_some(routes);`
  (empty ⇒ `None`).
- **`WatchSpec.routes_override`**: `Option<Vec<String>>`; reload call site
  type-follows.
- **`resolve_route_patterns_with`**: override branch returns `ov.clone()`
  (ordered, verbatim — resolution keeps "patterns verbatim, discovery owns
  skip/error", rc-psohd flatten policy untouched).
- **`camel-dsl`**: zero production change.

Guard semantics preserved: `--routes 'dir/*'` still refuses JSON; mixing is
expressed as one explicit occurrence per family — the same deliberate opt-in
the gate encodes. Cross-pattern authorization (broad + explicit `.json`
occurrence in one invocation) stays out of scope: the per-pattern refusal is
today's semantics and its rationale (deliberate JSON opt-in) is intact.

## Rejected options

1. **Brace globs**: probe-proven unsupported by `glob` 0.3.4; hand-rolled
   dialect in DSL + compile mirror = largest surface, new pattern language.
2. **Auto-accept `.json` under broad patterns**: weakens a deliberate,
   test-locked gate; no canon to modify; silent behavior widening.

## Affected crates / boundaries

- **`camel-cli`** (Runtime boundary, CLI surface) — flag, run signature,
  resolution function, tests, plus in-scope doc text (`main.rs` Run doc
  comment, crate README `--routes` rows).
- **`camel-dsl`** — spec delta only (authorization semantics are already
  spec-less in canon; the delta documents per-pattern JSON authorization +
  repeatable override without touching DSL code). Cross-references the
  camel-cli flag doc at `cli-compile/spec.md:763` and the reserved-suffix
  `--routes` scenarios at `dsl/spec.md:294`, both of which stay valid.

## Test plan

Exact expected vectors (function names are fixed in tasks.md at plan-bless):

- **camel-cli** (run.rs tests):
  - two-occurrence resolution: override
    `["routes/*.yaml", "routes/*.json"]` ⇒ exactly that list;
  - single occurrence: `["routes/*.yaml"]` ⇒ exactly `["routes/*.yaml"]`
    (one-pattern override, backward compat);
  - precedence: override list beats non-empty config list
    `["other/*.yaml"]`;
  - absent flag + config `["r1/*.yaml", "r2/*.json"]` ⇒ config verbatim;
  - absent flag + empty config ⇒ `["routes/*.yaml"]` (default glob);
  - `Cli::try_parse_from(["camel", "run", "--routes", "routes/a.yaml",
    "--routes", "routes/b.json", ...])` ⇒ `routes ==
    ["routes/a.yaml", "routes/b.json"]`.
- **camel-dsl** (discovery tests): tempdir fixture `routes/a.json` (route id
  `from-json`) + `routes/b.yaml` (route id `from-yaml`);
  `discover_routes(["<dir>/routes/*.yaml", "<dir>/routes/*.json"])` returns
  exactly `[from-yaml, from-json]` (argument order, distinct from
  file-name order — this pins ordering falsifiably); broad-occurring
  mixed list `discover_routes(["<dir>/routes/*", "<dir>/routes/*.json"])`
  fails `json_requires_explicit_pattern` naming `a.json` and
  `<dir>/routes/*`.
- **Counts** (recorded before/after): camel-dsl `cargo test -p camel-dsl`:
  before 1584 passed / 0 failed / 51 suites; camel-cli
  `cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec`: before 1279 passed / 0 failed / 47 suites.
