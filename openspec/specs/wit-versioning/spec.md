# wit-versioning Specification

## Purpose
WIT package versioning and consistency. Every `camel:plugin` WIT file declares
version `1.0.0`, no `TODO(WIT-006)` markers remain, `camel-wit` stays
dependency-free, and a cross-crate test enforces canonical and host copies
match.
## Requirements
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

### Requirement: No WIT-006 markers

The system SHALL NOT contain any `TODO(WIT-006)` markers in source files
after versioning is applied.

#### Scenario: Negative search for WIT-006

- **GIVEN** the full source tree excluding `target/`, `.worktrees/`,
  `docs/archived/`, and `docs/audits/` (historical audit records are
  immutable snapshots)
- **WHEN** `grep -r 'TODO(WIT-006)'` runs
- **THEN** zero matches are found

### Requirement: camel-wit zero-dependency leaf

The system SHALL keep `camel-wit` free of runtime dependencies after dead
code removal.

#### Scenario: Cargo.toml has no dependencies

- **GIVEN** `crates/camel-wit/Cargo.toml` after dead code removal
- **WHEN** the `[dependencies]` section is read
- **THEN** it is empty or absent (zero entries)

#### Scenario: No external caller references removed symbols

- **GIVEN** the full source tree excluding `camel-wit/src/lib.rs` itself
- **WHEN** `grep` searches for `WitHost`, `APPLICATION_JSON`,
  `TEXT_PLAIN`, `APPLICATION_OCTET_STREAM`, `TEXT_HTML`, `APPLICATION_XML`,
  `APPLICATION_FORM_URLENCODED`, and `wit_dir`
- **THEN** zero matches are found outside `camel-wit/src/lib.rs`

### Requirement: Cross-crate WIT comparison test is unconditional

The system SHALL enforce WIT file consistency between canonical and host
copies without an existence-guard escape hatch, covering all three
host-copy files.

#### Scenario: No if-exists guard in comparison test

- **GIVEN** the `test_host_wit_matches_canonical` test in
  `camel-wit/src/lib.rs`
- **WHEN** the test source is read
- **THEN** it does NOT contain `if !.*exists` or `if !.*exists { return; }`
  patterns

#### Scenario: All three host-copy files compared

- **GIVEN** the `test_host_wit_matches_canonical` test
- **WHEN** the test runs
- **THEN** it compares `camel-plugin.wit`, `camel-bean.wit`, AND
  `camel-source.wit` between canonical and host directories (not just one
  file)

#### Scenario: Hard-fail on missing host directory

- **GIVEN** the host-copy WIT directory at
  `crates/components/camel-component-wasm/wit/`
- **WHEN** the comparison test runs and the directory does not exist
- **THEN** the test fails (panics or assertion error) rather than silently
  passing via an early return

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

### Requirement: Merged WIT document consistency

The system SHALL keep `crates/camel-wit/wit/camel-all.wit` consistent with the canonical
split files (`camel-plugin.wit`, `camel-bean.wit`, `camel-source.wit`): every interface and
world of the `camel:plugin` package present in the split files SHALL appear in the merged
document with identical structure — type definitions, function signatures, `use` clauses,
`@since` stability annotations, and world imports/exports — and identical doc comments.
Parity SHALL be checked on both packages printed by `wit_component::WitPrinter` with
`emit_docs(true)`: the package header plus top-level `interface` and `world` blocks keyed by
kind and name, compared in both directions (a block present on only one side is a difference;
blocks with the same kind and name must be identical). Top-level declaration order is
irrelevant; member order inside a block stays significant. The `// TODO(WIT-001)` header
comment lines SHALL be stripped before parsing so those file-level tool comments are not
compared as doc comments; no `.wit` file is edited for this.

#### Scenario: The stale source contract pair is gone

- **GIVEN** `camel-all.wit` and `camel-source.wit`
- **WHEN** `interface source-host` is read from both files
- **THEN** both declare `http-request.body` as `stream-body-handle`, and the merged
  `use types.{...}` clause includes `stream-body-handle`

#### Scenario: No structural difference in any interface or world

- **GIVEN** a resolution of `camel-all.wit` alone and a resolution of the three split files
  as one package, each printed by `WitPrinter` with `emit_docs(true)`
- **WHEN** the package header and every top-level `interface`/`world` block are compared by
  kind+name in both directions
- **THEN** zero differences are found

#### Scenario: Doc comments match

- **GIVEN** the same two resolutions after stripping the `// TODO(WIT-001)` header comment
  lines
- **WHEN** the printed blocks, including the doc comment of each interface, world, type, and
  function, are compared by kind+name
- **THEN** zero differences are found (the `accept-http`, `host`, `world plugin`, and
  `world bean` doc drift is synced)

### Requirement: Parity test runs unconditionally

The system SHALL enforce merged-document parity through a test in `camel-wit` that runs on
every CI run: it SHALL NOT be `#[ignore]`d, SHALL NOT contain a file-existence early-return
escape hatch, and SHALL use `wit-parser` and `wit-component` as dev-dependencies only, keeping
`camel-wit` a zero-runtime-dependency leaf. On failure it SHALL panic once listing all
differing top-level blocks (`package` header, interfaces, worlds) and the differing lines in
each block.

#### Scenario: Red against the pre-fix merged document

- **GIVEN** the pre-change `camel-all.wit` (source-host declaring `body: list<u8>`)
- **WHEN** the parity test runs against it
- **THEN** the test fails with one panic listing all differing blocks — including
  `interface host`, `interface source-host`, `world bean`, and `world plugin` — and the
  `interface source-host` entry includes the differing `body: list<u8>` line (merged) and
  `body: stream-body-handle` line (split); `interface types` is not listed because its only
  difference is the stripped `// TODO(WIT-001)` header comment

#### Scenario: Green after the fix and on CI

- **GIVEN** the corrected `camel-all.wit`
- **WHEN** `cargo test -p camel-wit` (and CI's `cargo test --workspace`) runs
- **THEN** the parity test passes and compiles `wit-parser` and `wit-component` from
  dev-dependencies only

#### Scenario: Runtime dependencies stay zero

- **GIVEN** `crates/camel-wit/Cargo.toml`
- **WHEN** `[dependencies]` is read
- **THEN** it is empty or absent; `wit-parser` and `wit-component` appear only under
  `[dev-dependencies]`

### Requirement: Copy verification continuity

The system SHALL keep verifying derived WIT copies: the host-copy comparison
(`test_host_wit_matches_canonical`) SHALL continue to compare all three
`camel-component-wasm/wit/` files against canonical, and the example `.wit` copies SHALL be
asserted byte-equal to the canonical split files.

#### Scenario: Host copies still verified

- **GIVEN** `cargo test -p camel-wit`
- **WHEN** the host-copy comparison test runs
- **THEN** `camel-plugin.wit`, `camel-bean.wit`, and `camel-source.wit` under
  `crates/components/camel-component-wasm/wit/` match the canonical files after the test's existing
  comment normalization

#### Scenario: Example copies verified

- **GIVEN** every `.wit` file under `examples/` whose basename matches a canonical split file
- **WHEN** the copy-verification test in `camel-wit` runs
- **THEN** each example copy is byte-equal to `crates/camel-wit/wit/<basename>`

### Requirement: Published-contract compatibility notice

The system SHALL document, in `crates/camel-wit/README.md` and `CONTEXT.md`, that the split
files are the canonical WIT sources and `camel-all.wit`/`FULL_WIT` is the merged reference
document, and SHALL carry a compatibility notice for `camel-wit` releases from 0.23.0 up to
the release that ships this fix: the shipped `FULL_WIT` `source` world declared
`http-request.body` as `list<u8>` and components built against it fail instantiation against
any rust-camel host.

#### Scenario: README names the canonical sources

- **GIVEN** `crates/camel-wit/README.md`
- **WHEN** the WIT-files section is read
- **THEN** the split files are identified as canonical and `camel-all.wit` as a merged
  reference document, not as "canonical merged package"

#### Scenario: Compatibility notice present

- **GIVEN** `crates/camel-wit/README.md`
- **WHEN** the compatibility notice is read
- **THEN** it names the affected range as from 0.23.0 up to the release that ships the fix
  (no fixed upper version number), the stale `http-request.body: list<u8>` declaration, the
  instantiation linker-matching failure, and the recovery (build `source` guests from the
  split files)

### Requirement: WIT package version unchanged

The system SHALL NOT change the WIT package version for this document correction: all four
canonical files SHALL continue to declare `package camel:plugin@1.1.0;`, and no host-copy or
example `.wit` file SHALL change its package declaration.

#### Scenario: Package id stable across the fix

- **GIVEN** the corrected `camel-all.wit` and the untouched split, host-copy, and example
  files
- **WHEN** each file's package declaration is read
- **THEN** every one still declares `package camel:plugin@1.1.0;`

### Requirement: check-wit-sync.sh retired

The system SHALL remove `scripts/check-wit-sync.sh` from the repository with zero remaining
operational references in `.github/`, `docs/`, `scripts/`, build scripts, or xtask code.
Descriptive mentions in OpenSpec artifacts are allowed.

#### Scenario: Script gone, no references

- **GIVEN** `.github/`, `docs/`, `scripts/`, the crate build scripts, and the xtask sources
- **WHEN** a search for `check-wit-sync` runs
- **THEN** zero references are found

