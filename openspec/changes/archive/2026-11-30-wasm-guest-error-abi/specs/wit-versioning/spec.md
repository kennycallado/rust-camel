## MODIFIED Requirements

### Requirement: WIT package version

The system SHALL declare `package camel:plugin@1.1.0;` in every WIT file
that belongs to the `camel:plugin` package.

#### Scenario: Canonical WIT files carry the version

- **GIVEN** the four canonical WIT files in `crates/camel-wit/wit/`
- **WHEN** a build or test reads any of them
- **THEN** each file's first non-comment, non-blank line contains
  `package camel:plugin@1.1.0;`

#### Scenario: Host-copy WIT files carry the version

- **GIVEN** the three host-copy WIT files in
  `crates/components/camel-component-wasm/wit/`
- **WHEN** `cargo build -p camel-component-wasm` runs
- **THEN** the build succeeds and each file declares
  `package camel:plugin@1.1.0;`

#### Scenario: Example WIT files carry the version

- **GIVEN** the eight example `.wit` files across `examples/`
- **WHEN** any example is compiled
- **THEN** each file declares `package camel:plugin@1.1.0;`

## ADDED Requirements

### Requirement: A 1.1.0 host MUST keep linking 1.0.0 guests

Per ADR-0053 rule 5, a compatible contract addition increments the minor
package version. A guest compiled against `camel:plugin@1.0.0` SHALL link and
run against a host built from `camel:plugin@1.1.0`: the linker semver-matches
the version, the shared `types` interfaces are unchanged, and an instance with
one extra host function is a subtype of the 1.0.0 interface.

#### Scenario: a 1.0.0 plugin guest runs on the 1.1.0 host

- **GIVEN** the prebuilt 1.0.0 plugin fixtures used by
  `streaming_integration` and `producer_emission_test`
- **WHEN** those tests instantiate them
- **THEN** instantiation succeeds and the guest executes

#### Scenario: a 1.0.0 bean guest runs on the 1.1.0 host

- **GIVEN** the prebuilt 1.0.0 bean fixtures `text_utils.wasm` and
  `emit_stream.wasm`
- **WHEN** `bean_streaming_integration` and `return_stream_integration` run
- **THEN** instantiation succeeds and the guest executes

#### Scenario: a 1.0.0 authorization-policy guest runs on the 1.1.0 host

- **GIVEN** the prebuilt policy fixtures used by `security_policy`
- **WHEN** the suite runs
- **THEN** instantiation succeeds

#### Scenario: the four-case variant is unchanged

- **WHEN** `crates/components/camel-component-wasm/wit/` is read
- **THEN** `variant wasm-error` declares exactly `processor-error`,
  `type-conversion`, `io` and `timeout`
