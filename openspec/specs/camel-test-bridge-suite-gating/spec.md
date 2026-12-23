# camel-test-bridge-suite-gating Specification

## Purpose
TBD - created by archiving change bridge-suite-selector-unset. Update Purpose after archive.
## Requirements
### Requirement: Uniform suite gate decision

The `camel-test` crate SHALL expose a pure, std-only gating decision core that maps `(selector state, native-binary presence)` to `Run` or `Skip` without reading process environment or the filesystem, and the suite-level gates of all six gated bridge suites (`xml_bridge_xj_test`, `xml_bridge_xslt_test`, `xml_bridge_validator_test`, `xml_bridge_xerces_diagnostics_test`, `xml_bridge_charset_probe_test`, `cxf_test`) SHALL delegate every skip decision to it. The rule is uniform across all six: the suite runs when a selector is set (for cxf, either `CAMEL_CXF_BRIDGE_BINARY_PATH` or `CXF_BRIDGE_PATH` counts as set) or the worktree-native binary is present; otherwise the suite skips. Inputs SHALL be enums, not positional booleans. Unit tests in the `camel-test` library SHALL pin the decision function's full table over all four `SelectorState` × `NativePresence` combinations (selector set — valid or invalid counts as set — with native present, selector set with native absent, selector unset with native present, selector unset with native absent) using injected inputs only — no Docker, no real bridge binary, no unguarded environment mutation; the per-suite wrapper mapping is pinned by a dedicated integration test target in the same crate.

#### Scenario: Uniform decision table

- **GIVEN** the decision core with enum inputs `SelectorState` and `NativePresence`
- **WHEN** it is evaluated for each of the three provisioning states
- **THEN** selector set yields `Run`, selector unset with native present yields `Run`, and selector unset with native absent yields `Skip`

#### Scenario: Decision core is pure and locally run

- **GIVEN** the decision function's public API in the `camel-test` library (not feature-gated)
- **WHEN** `cargo test --workspace --lib` runs
- **THEN** the unit tests exercise the full decision table with injected inputs, never touching process environment, filesystem, network, or containers

### Requirement: Worktree-native fallback in the unset branch

The xml require/resolve helpers (`resolve_xml_bridge_binary`, `require_xml_bridge_binary`, `require_worktree_native_bridge`) SHALL resolve the bridge binary with the explicit selector authoritative and the worktree-native binary (`bridges/xml/build/native/xml-bridge` derived from the crate manifest dir) as the selector-unset fallback, matching `resolve_cxf_bridge_binary`'s shipped order minus the alias step (the xml helpers honor no alias) — except where the same-file check below narrows a set selector for the native-only suites. In the selector-unset/native-present state the suite SHALL therefore run fully green against the worktree-native binary: injected-path suites (xj, xslt, charset probe, cxf) receive the resolved path for their component config, and validator/xerces rely on the `camel-bridge` resolution order (env override → workspace build → cache → download), which selects the workspace build in this state. The selector-unset/native-absent panic with the provisioning hint SHALL remain as a defensive backstop for gate-bypassed callers, and a non-Unicode selector value SHALL be reported as such, not as "not set".

#### Scenario: Native-present, selector-unset runs green

- **GIVEN** a file at the worktree-native xml-bridge path and `CAMEL_XML_BRIDGE_BINARY_PATH` unset
- **WHEN** any of the five xml suites executes
- **THEN** the require helper returns (or the component resolves) the worktree-native path, and every case passes without any process environment mutation and without a cache or download fallback

#### Scenario: Unset and native-absent keeps the provisioning panic

- **GIVEN** neither the selector nor the worktree-native binary is present and the suite gate is bypassed
- **WHEN** a require helper is called
- **THEN** it panics naming `CAMEL_XML_BRIDGE_BINARY_PATH` and the provisioning commands, without skipping

#### Scenario: Non-Unicode selector is reported accurately

- **GIVEN** `CAMEL_XML_BRIDGE_BINARY_PATH` set to a non-Unicode value
- **WHEN** a require helper evaluates it
- **THEN** the failure names the variable and the non-Unicode value, never claiming the variable is unset

### Requirement: Set selector is authoritative

Across all six gated suites, a set selector SHALL always suppress the skip, and a set-but-invalid selector SHALL be a hard failure naming the selector and the offending value — never a skip and never a fallback to the alias or the worktree-native binary. For the xml helpers (which read the selector as a `String`) invalid includes a non-Unicode value; the cxf helpers read the selector with `var_os` and therefore accept an existing non-Unicode path, which is their shipped behavior. The `require_worktree_native_bridge` same-file check SHALL keep its semantics when the selector is set: the override must resolve to the same file as the worktree-native build, so a stale or downloaded binary can never substitute the native build (native-only evidence for the charset probe and xerces diagnostics suites).

#### Scenario: Invalid selector never degrades into a skip

- **GIVEN** `CAMEL_XML_BRIDGE_BINARY_PATH` (or a cxf selector) set to a path that is not an existing file
- **WHEN** any gated suite starts
- **THEN** the suite does not skip; the require helper fails hard naming the selector and the offending value

#### Scenario: Non-native selector path fails the same-file check

- **GIVEN** the worktree-native binary present and `CAMEL_XML_BRIDGE_BINARY_PATH` set to a different existing file
- **WHEN** `xml_bridge_charset_probe_test` or `xml_bridge_xerces_diagnostics_test` executes a case calling `require_worktree_native_bridge`
- **THEN** the case fails hard naming both paths, and the worktree-native build is never substituted

### Requirement: Unprovisioned skip shape

When a gated suite's selectors are absent and the worktree-native binary is absent, the suite SHALL print exactly one actionable `SKIP <suite>` line to stderr naming the selector variable, the provisioning command, and the export instruction, then exit 0 with zero cases executed. The provisioning command named SHALL match the suite family: `cargo xtask build-xml-bridge` for the five xml suites, `cargo xtask build-cxf-bridge` for `cxf_test`. The require helpers SHALL NOT be reachable in this state through the gates; their panics apply only to direct callers that bypass the gate.

#### Scenario: Unprovisioned workspace skips loudly once

- **GIVEN** all suite selectors unset and no worktree-native binary
- **WHEN** any of the six gated suites starts
- **THEN** exactly one `SKIP` line naming the selector and that suite family's provisioning command is printed and the test binary exits 0 with zero cases run

#### Scenario: Provisioned worktree never skips

- **GIVEN** the selectors unset but the worktree-native binary built for a suite family (`cargo xtask build-xml-bridge` for the xml suites, `cargo xtask build-cxf-bridge` for `cxf_test`)
- **WHEN** a suite of that family starts
- **THEN** the suite runs (no `SKIP` line, no panic), because the native binary satisfies the gate and the helpers resolve it

