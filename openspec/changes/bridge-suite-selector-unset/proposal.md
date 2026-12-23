# Proposal: bridge-suite-selector-unset

Affected crates: `camel-test` (one new src module + `tests/support/` helpers + suite header docs + README). bd: rc-h23d0 (p3 bug, post-528 state).

## Why

Mission 528 (rc-uu7ax) gave the six bridge suites a uniform gate: run when the env selector is set **or** the worktree-native binary is present, skip (one loud line, exit 0) only when both are absent. But only cxf's require helper can act on a present native binary (`resolve_cxf_bridge_binary`: selector → alias → native). The xml helpers cannot:

- `require_xml_bridge_binary` (xj, xslt) honors only `CAMEL_XML_BRIDGE_BINARY_PATH` and panics when unset → native-present/selector-unset runs the suite and the binary-needing cases panic while fixture-only cases pass (bd repro: 19 passed, 3 panicked in `xml_bridge_xslt_test`).
- `require_worktree_native_bridge` (validator, xerces diagnostics, charset probe) panics when the selector is unset even though the component can provision itself: `camel-bridge` `ensure_binary_for_spec` resolves env override → workspace build → cache → download, so with the workspace binary present no download happens. 528's AC called this state "hard failure without SKIP"; bd rc-h23d0 supersedes it: never a partial suite.

## What Changes

One documented outcome per state, uniform across all six suites (mission option A — "gate passes AND require helpers fall back to the derived worktree path"). One suite-pair qualification: the charset probe and xerces diagnostics suites keep their native-only evidence contract — their set selector must additionally BE the worktree-native build (same-file check), so a valid non-native selector path is a hard failure there, never a run:

| State | Outcome (all six suites) |
|---|---|
| selector set, valid path | run green against the selector path — except the suites calling `require_worktree_native_bridge` (validator, xerces diagnostics, charset probe), which additionally require the path to be the worktree-native build (same-file check; otherwise hard failure naming both paths) |
| selector set, invalid value | hard failure naming the value — never skip, never fallback |
| selector unset, native present | run green against the worktree-native binary |
| selector unset, native absent | one actionable `SKIP` line, exit 0, zero cases |

- xml helpers gain the worktree-native fallback in the unset branch (`require_xml_bridge_binary`, `resolve_xml_bridge_binary`, and `require_worktree_native_bridge`, which keeps its set-selector same-file check so a stale/downloaded binary can never substitute the native build). cxf is already conformant.
- The gate skip decision moves into a pure std-only core (`camel-test` src `bridge_gating` module, enum inputs, no feature gate so `cargo test --workspace --lib` runs its unit tests); `tests/support/` keeps the env/filesystem wrappers, with root-injectable inner variants so the fallback resolution is unit-testable against tempdir workspaces. Gate logic itself is unchanged — only helper unset-branches and docs change.
- Suite header docs stop citing the dead `XML_BRIDGE_PATH` alias and document the native auto-resolution; README selector-semantics table updated to the four-state table above.
- Delta spec canonizes the gating contract (ADDED `camel-test-bridge-suite-gating`) and updates the charset probe's "native-only evidence" scenario (MODIFIED), which 528 had already drifted (it archived proposal-only).

Explicitly excluded: camel-bridge / camel-validator production code, bridge Java/scripts, CI workflows (CI sets selectors, unaffected), `mtls_bridge_test` (already self-skipping), JMS suite (own contract), AGENTS.md (lane gap noted in the mission report).

## Acceptance criteria

- Native-present/selector-unset: all six suites run fully green against the worktree-native binary — never a partial suite. (Real-binary runs are N/A in this worktree — no `bridges/*/build/native/` binaries — so the mission evidences the decision logic, not live suites.)
- Selector unset + native absent: exactly one `SKIP` line per suite, exit 0 (528 shape preserved).
- Selector set: valid → green; invalid → hard failure naming the value in all six; charset probe / xerces native-only evidence intact (a non-native selector path still fails the same-file check).
- Decision unit tests pin the full state table as pure functions with injected inputs (no Docker, no real bridge binary, no unguarded env mutation).
- `openspec validate bridge-suite-selector-unset --type change --json` passes.

## Risk budget

Test-infrastructure only. Known accepted trade-off (same as cxf since 528): the native fallback trusts the worktree build's currency — a stale `bridges/xml/build/native/xml-bridge` from before a `BRIDGE_VERSION` bump is used as-is in the unset state; the set-selector same-file check keeps the override path strict. No production behavior changes.
