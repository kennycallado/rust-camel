## ADDED Requirements

### Requirement: Camel.toml bean declarations in the test tiers

The FULL boot SHALL register the WASM bean plugins declared in the
profile-selected bean sections of the document's nearest `Camel.toml`
(e.g. `[default.beans.*]`) on the booted context's bean registry before
route compilation, through the same shared loader `camel run` uses, with
the same validations (plugin-name charset, `plugins_dir` validation,
canonical path-escape rejection) and the same project-root trust model. A
validation or load failure SHALL surface as a `full-boot-failure` document
error. This registration SHALL run only for the FULL boot. Notwithstanding
the smoke-path selection for all-in-memory documents, a scenario document
whose route source invokes a bean SHALL run through the full boot so the
bean executes on the booted context; a scenario document with a wired
scheme outside the boot set keeps today's `infra-unavailable` adapter
error (the carve-out applies only where the smoke path was the selected
outcome); in a build where no full boot exists
(no integration feature), such a document SHALL report the
`infra-unavailable` apparatus class naming the missing full boot instead
of silently running the smoke path. A build without the `wasm` feature
booting a document whose `Camel.toml` declares beans SHALL fail closed
with a `full-boot-failure` error naming the `wasm` feature and the
declared bean names. The LEAN tier SHALL NOT load user beans (including
WASM or native beans) — when a LEAN document's routes invoke a bean it
does not stub and only `Camel.toml` declares, `camel test` SHALL reject
the document before boot naming the bean, the file, and the tier policy,
reading the declared bean names from the same sealed, profile-selected
view the FULL boot loads; that read SHALL run only when the document has
an uncovered bean invocation, and any read failure SHALL fall back to
today's route-add failure rather than becoming a new rejection class. A
LEAN stub bean whose name matches a `Camel.toml` bean
declaration SHALL resolve to the stub; the two populations never share a
registry, so no silent shadowing occurs. LEAN documents with no
`Camel.toml` ancestor keep today's behavior (the stub registry alone is
populated); scenario documents with no `Camel.toml` ancestor keep the
existing named no-ancestor rejection.

#### Scenario: FULL boot registers Camel.toml WASM beans

- **GIVEN** a scenario document whose routes invoke `bean: text_utils`
  (method `upper`) and a project `Camel.toml` declaring
  `[default.beans.text_utils] plugin = "text_utils"` with the plugin
  present in the project's `plugins/` directory
- **WHEN** `camel test` runs the document on the FULL boot
- **THEN** the `bean:` step resolves to the WASM plugin, the route reply is
  the uppercased body, and the document passes (today this fails with
  `Bean not found: text_utils`)

#### Scenario: LEAN still refuses Camel.toml beans with a pointed error

- **GIVEN** a LEAN (unit-tier) document with no `beans:` block whose route
  invokes `bean: text_utils`, and a `Camel.toml` declaring
  `[default.beans.text_utils]`
- **WHEN** `camel test` runs the document
- **THEN** the document fails before boot with an error naming
  `text_utils`, the `Camel.toml` that declares it, the LEAN policy that user
  beans are never loaded, and the escapes (declare a stub bean or use a
  scenario document) — never a bare `Bean not found`

#### Scenario: LEAN stub wins over a same-named Camel.toml bean

- **GIVEN** a LEAN document whose `beans:` block declares a stub named
  `text_utils`, and a `Camel.toml` that also declares
  `[default.beans.text_utils]` as a WASM plugin whose plugin file is
  absent from `plugins/` (loading it would fail loudly)
- **WHEN** `camel test` runs the document
- **THEN** the stub executes with stub semantics, the document passes (no
  attempt to load the absent plugin was made), and the collision resolved
  by tier isolation, not by silent shadowing

#### Scenario: no Camel.toml keeps stub-only behavior

- **GIVEN** a LEAN document that declares its stub beans and has no
  `Camel.toml` ancestor
- **WHEN** `camel test` runs the document
- **THEN** behavior is unchanged: the stub registry alone is populated and
  the document runs as today

#### Scenario: no-wasm build fails closed naming feature and bean

- **GIVEN** a build of `camel-cli` without the `wasm` feature but with a
  full-boot-capable feature set, and a scenario document whose `Camel.toml`
  declares `[default.beans.text_utils]`
- **WHEN** `camel test` boots the document
- **THEN** the boot fails closed with a `full-boot-failure` error naming
  the `wasm` feature and `text_utils`, and no `Bean not found` error from
  the route compiler is produced

#### Scenario: bean-invoking all-fake document runs through the full boot

- **GIVEN** a scenario document whose wired endpoints are all `fake:` and
  whose route source invokes a bean declared in `Camel.toml` with the
  plugin present
- **WHEN** `camel test` runs the document
- **THEN** the document runs through the full boot — the bean loads and the
  routes compile on the booted context (observable counterpart: the same
  document with the plugin file absent fails with the named plugin
  rejection, where the smoke path would have passed it)

#### Scenario: bean-invoking document in a build without the full boot

- **GIVEN** a build of `camel-cli` with no integration feature (no full
  boot compiled) and a scenario document whose route source invokes a bean
- **WHEN** `camel test` runs the document
- **THEN** the document reports the `infra-unavailable` apparatus class
  naming the missing full boot, and no smoke-path pass is reported

#### Scenario: plugin validation failures fail the boot loudly

- **GIVEN** a scenario document whose `Camel.toml` declares a bean whose
  plugin name contains characters outside alphanumeric/`-`/`_`, or whose
  plugin file is missing from `plugins/`, or whose resolved plugin path
  escapes the plugins directory
- **WHEN** `camel test` boots the document on the FULL tier
- **THEN** the boot fails with the same named rejection `camel run`
  produces for the same input, surfaced as a `full-boot-failure` document
  error
