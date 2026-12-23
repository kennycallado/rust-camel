# Design: bridge-suite-selector-unset

## Probe results (current outcomes, base a65c13318)

Surfaces probed: `tests/support/bridge_skip.rs` (two gates), `tests/support/xml_bridge.rs`, `tests/support/cxf.rs`, the six suite files, `crates/services/camel-bridge/src/{spec,download}.rs` (component-side resolution), `crates/components/camel-validator/src/{component,xsd_bridge}.rs`.

State key: selector = `CAMEL_XML_BRIDGE_BINARY_PATH` (cxf: `CAMEL_CXF_BRIDGE_BINARY_PATH` or `CXF_BRIDGE_PATH`); native = worktree binary `bridges/{xml,cxf}/build/native/*` present. Outcome rows below are derived from code reading except xml_bridge_xslt_test's unset+native column, which is the bd reproduction.

| Suite | Gate | Require helper today | sel set valid | sel set invalid | unset + native | unset + no native |
|---|---|---|---|---|---|---|
| xml_bridge_xj_test | sel OR native | `require_xml_bridge_binary` (env-only) | green | panic | **partial: fixture pass, binary cases panic** | SKIP, exit 0 |
| xml_bridge_xslt_test | sel OR native | same | green | panic | **partial: 19 pass / 3 panic (bd repro)** | SKIP, exit 0 |
| xml_bridge_validator_test | sel OR native | `require_worktree_native_bridge` (env mandatory) | green | panic | **all binary cases panic** | SKIP, exit 0 |
| xml_bridge_xerces_diagnostics_test | sel OR native | same | green | panic | **partial (3 panic)** | SKIP, exit 0 |
| xml_bridge_charset_probe_test | sel OR native | same | green | panic | **partial (8 panic)** | SKIP, exit 0 |
| cxf_test | sel OR native | `require_cxf_bridge_binary` → resolve (env→alias→native) | green | panic | **green (native fallback)** | SKIP, exit 0 |

Corrections from the bless round that reshape this design:

- `xml_bridge_charset_probe_test` is an injected-path XSLT suite: it passes `require_worktree_native_bridge()`'s return into `XsltComponentConfig.bridge_binary_path` (`xml_bridge_charset_probe_test.rs:112-115`). Its env-mandatory helper is policy (native-only evidence), not a structural necessity.
- For validator/xerces the "silent download" premise was false: `ensure_binary_for_spec` resolves env override → **workspace build** → cache → download (`camel-bridge/src/download.rs:114-148`; canon `bridge-binary-resolution`), so with the workspace binary present the component takes the worktree build — the same binary the gate approved.

## Approach — chosen semantics

**Uniform option A across all six suites** (mission option A wording: "gate passes AND require helpers fall back to the derived worktree path"): one documented outcome per state, one rule, no family split. The gates already implement the uniform run rule (`selector set OR native present`); the defect is confined to the xml helpers' unset branches, so the change completes 528's design instead of replacing it:

- Selector set (valid) → green; set-but-invalid → hard failure naming the value, never skip, never fallback (invariant unchanged everywhere).
- Selector unset + native present → green against the worktree-native binary. Injected-path suites (xj, xslt, charset probe, cxf) get the path handed to the component. Validator/xerces construct `ValidatorComponent::new()` / `XsdBridgeBackend::new()` with no path argument; the component resolves it via the `camel-bridge` order above, which provably selects the workspace build in this state. `require_worktree_native_bridge` keeps its set-selector same-file check (native-only evidence preserved: a stale/downloaded selector path still hard-fails) and gains the unset→native fallback.
- Selector unset + native absent → exactly one loud `SKIP` line, exit 0, zero cases (528 shape). Helper panics remain as the defensive backstop for gate-bypassed callers only.

Alternative rejected: per-family modes with selector-unset SKIPs for validator/xerces. It rests on the false download premise, splits one rule into two, and strands provisioned worktrees. rc-h23d0 supersedes 528's "hard failure without SKIP" AC for this state.

Accepted trade-off (named): the unset-state fallback trusts the worktree build's currency (a pre-`BRIDGE_VERSION`-bump binary is used as-is) — identical to cxf's shipped behavior since 528; the set-selector path stays strict.

**Pure decision core.** New std-only, fully documented `camel-test` src module `bridge_gating` (no feature gate, so `cargo test --workspace --lib` — already a mission gate — runs its unit tests; note AGENTS.md's camel-test local lanes today run named targets/`--no-run` only, so the park report records the `--lib` mission-gate evidence and the lane gap). Enum inputs per ADR-0091 (no positional bools): `SelectorState { Set, Unset }`, `NativePresence { Present, Absent }` → `GateDecision { Run, Skip }`; `Run` iff `Set || Present`. `tests/support/bridge_skip.rs` wraps it (env `var_os` + `is_file` reads; cxf folds its two selectors into `SelectorState::Set`). Gate wiring and suite gate call sites are unchanged.

**Helper changes (`tests/support/xml_bridge.rs`).** `require_xml_bridge_binary` / `resolve_xml_bridge_binary`: primary selector authoritative (invalid fails hard naming the value in both — `resolve` abandons its old silent-`None`-on-invalid contract and aligns with cxf's `selector_file` panic, so `None` uniquely means unset-and-absent), unset → worktree-native if a file, no alias fallback. `require_worktree_native_bridge`: native-absent panic kept (build hint); set-selector same-file check kept; a set selector is evaluated before the native-absent check — a non-existing value panics naming the selector and the value, an existing value that is not the worktree-native file panics naming both paths, and only an unset selector reaches the native-absent panic with the build hint; the unset branch now returns the native path instead of panicking, and the `Err(_)` arm is split so a non-Unicode value is reported accurately instead of as "not set". Module and resolve doc comments rewritten (528's hard-failure wording superseded; stale-binary trade-off named). `cxf.rs` is already conformant — untouched. `xml_bridge_binary_or_skip` (only caller `mtls_bridge_test`) keeps its env-only per-case skip semantics intentionally: mtls is not one of the six gated suites, its self-skip shape is fine, and the README keeps describing it. Stale helper text brought along: the "(unset it to skip)" tail of the gates' SKIP lines (`bridge_skip.rs:34,63` — wrong before and after the change, since unset + native-present runs), the "Re-run with … set" panic hints (`xml_bridge.rs:133,162`), and the validator suite's inline comment at `xml_bridge_validator_test.rs:322-323`. The skip-shape spec requirement describes the line's required content (selector, provisioning command, export instruction) without freezing that tail phrase.

**Suite files / docs.** Headers of `xml_bridge_{xj,xslt,validator}_test.rs` stop citing the dead `XML_BRIDGE_PATH` alias and document the native auto-resolution; the other suite headers and all `suite_skip_gate` doc comments already match the uniform rule. README's selector-semantics table replaced with the qualified four-state table (charset probe / xerces same-file qualification included) and keeps the `mtls_bridge_test` row unchanged (its env-only per-case skip stays intentional).

**Testability without Docker.** Three layers, none needing a real bridge binary:

1. **Lib unit tests (pure core).** `cargo test --workspace --lib` pins the 2×2 decision table of `suite_gate_decision` (`SelectorState` × `NativePresence` enums). Runs in an existing mission gate; AGENTS.md has no camel-test `--lib` lane today (its local rows are named targets / `--no-run`), so the park report records the mission-gate evidence and the lane gap.
2. **Dedicated wrapper test target** `tests/bridge_gating_support_test.rs`, `#![cfg(feature = "integration-tests")]` (required: `support::xml_bridge` is feature-gated at `support/mod.rs:149`). Because `find_workspace_root()` walks the compile-time `CARGO_MANIFEST_DIR`, the helpers gain root-injectable inner variants (`*_from_root(root, …)`) that the public wrappers call with the derived root; the tests drive the inner variants with tempdir fake workspace roots (never repo paths) and scoped env guards (`EnvGuard` pattern, as in `camel-bridge` download tests) for the selector variable — covering the new unset→native fallbacks of all three helpers, invalid-set-value panics, and non-Unicode reporting. In-support `#[cfg(test)]` tests are deliberately avoided: `support/` compiles into every suite binary, where env-mutating tests would race the suites' own selector reads. No lane runs a new test target today, so the evidence command `cargo test -p camel-test --features integration-tests --test bridge_gating_support_test` runs as an explicit mission gate (same park-recorded lane gap).
3. **Suite-level evidence (runnable here — no bridge binary needed).** (a) selectors unset, native absent → run one xml suite binary: exit 0 with exactly one `SKIP` line. (b) selector set to a nonexistent path → the same binary must NOT skip: fixture cases pass, binary cases panic naming the offending value (exit non-zero). (c) contested-state plumbing proof: touch a fake (non-executable-content) file at the gitignored `bridges/xml/build/native/xml-bridge`, run `xml_bridge_xslt_test` and `xml_bridge_validator_test` with the selector unset → no `SKIP` line and no "CAMEL_XML_BRIDGE_BINARY_PATH is not set" panic (cases proceed to spawn failures against the fake file, which is the expected boundary for a fake binary); remove the fake file afterwards (path is gitignored, never committed). Full green runs need real native builds: **N/A in this worktree**; recorded in the park report.

**Spec.** 528 archived proposal-only, so the gating contract has no canon; `bridge-binary-resolution` covers production `camel-bridge`, a different surface. Delta ADDs capability `camel-test-bridge-suite-gating` (uniform gate, native fallback, selector authority, skip shape) and MODIFIES the charset probe's "native-only evidence" scenario in `xml-bridge-charset-support` (528 already drifted it): stale/downloaded selector binary → panic; unprovisioned → one loud SKIP, never silent; every executed run uses the worktree-native binary.

## Affected crates

- `camel-test`: new `src/bridge_gating.rs` (+ unit tests), `tests/support/xml_bridge.rs`, `tests/support/bridge_skip.rs` (docs + delegation), suite header doc fixes, README table. `cxf.rs` untouched.

## Architecture boundaries

Test-infrastructure only; no Runtime/DSL/Components/Services/Languages/Functions changes. `camel-bridge`/`camel-validator` are read-only probe dependencies; the design depends on the canon `bridge-binary-resolution` order (workspace build before cache/download).

## Phases

Single phase: core + helpers + docs + tests land as one coherent slice (six suites must not disagree mid-change).
