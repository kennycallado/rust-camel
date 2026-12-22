## ADDED Requirements

### Requirement: Repeatable route pattern override for camel run

`camel run --routes` SHALL accept the flag more than once, with exactly one
value per occurrence (the value is never split on delimiters; a `,` inside a
value stays literal). Every occurrence SHALL append one glob pattern to the
override list, preserving argument order. The override list SHALL replace the
`Camel.toml` `routes` list and the default glob — resolution precedence stays:
override list, else non-empty config list (verbatim, in declared order), else
the default glob `routes/*.yaml`; an absent flag with a present-but-empty
config list falls back to the default glob. Patterns SHALL reach discovery
verbatim and unexpanded, in argument order. Discovery SHALL evaluate each
pattern's JSON authorization independently: a pattern whose file target names
`.json` authorizes JSON for its own matches only, and a broad pattern — any
pattern whose file target does not name `.json` — SHALL still refuse a
`.json` file matched by that pattern with the `json_requires_explicit_pattern`
failure class, even beside a `.json`-targeting occurrence in the same
invocation. Discovery output order SHALL be deterministic: within one
pattern, matches in ascending file-name order per directory (pinned `glob`
0.3.4 order); patterns in list order (argument order for the override, or
declared order for `Camel.toml`). A single occurrence resolves to a
one-pattern override list; resolution and discovery behave as the
single-value flag did.

#### Scenario: Command line with two occurrences reaches run as an ordered list

- **GIVEN** the argument vector `camel run --routes routes/a.yaml --routes
  routes/b.json`
- **WHEN** the CLI arguments are parsed
- **THEN** the run command carries the override list
  `["routes/a.yaml", "routes/b.json"]` in that exact order

#### Scenario: Two occurrences override the config list and load both families

- **GIVEN** a tempdir with `routes/a.json` (route id `from-json`) and
  `routes/b.yaml` (route id `from-yaml`), and a `Camel.toml` with
  `routes = ["other/*.yaml"]`
- **WHEN** route patterns resolve with the override list
  `["<dir>/routes/*.yaml", "<dir>/routes/*.json"]`
- **THEN** the resolution is exactly that override list — the config list is
  not used — and discovery over it returns exactly the route ids
  `[from-yaml, from-json]` in that order (argument order, not file-name
  order)

#### Scenario: Broad occurrence still refuses JSON beside a JSON-targeting occurrence

- **GIVEN** a tempdir with `routes/a.json` and `routes/b.yaml`
- **WHEN** discovery runs with the override list
  `["<dir>/routes/*", "<dir>/routes/*.json"]`
- **THEN** discovery fails with the `json_requires_explicit_pattern` failure
  class naming `a.json` and the pattern `<dir>/routes/*` — the
  `.json`-targeting second occurrence does not authorize the broad first
  occurrence's matches

#### Scenario: Single occurrence is a one-pattern override

- **GIVEN** a `Camel.toml` with `routes = ["other/*.yaml"]` and the override
  list `["routes/*.yaml"]`
- **WHEN** route patterns resolve
- **THEN** the resolution is exactly `["routes/*.yaml"]`, and the config list
  `["other/*.yaml"]` is not used

#### Scenario: Absent flag uses the config list verbatim

- **GIVEN** no `--routes` occurrence and a `Camel.toml` with
  `routes = ["r1/*.yaml", "r2/*.json"]`
- **WHEN** route patterns resolve
- **THEN** the resolution is exactly `["r1/*.yaml", "r2/*.json"]`

#### Scenario: Empty config list falls back to the default glob

- **GIVEN** no `--routes` occurrence and a `Camel.toml` with an empty
  `routes` list
- **WHEN** route patterns resolve
- **THEN** the resolution is exactly the default glob `routes/*.yaml`
