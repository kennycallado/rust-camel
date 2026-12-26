# Proposal: proptest-redact-sse

Tracking issue: bd `rc-cp3ds.5` (Stage 0b Mission 2a of `rc-cp3ds.2`, parent epic `rc-cp3ds` under ADR-0107).

## Why

`camel-api` (`crates/camel-api/src/redact.rs`) and `camel-component-http` (`crates/components/camel-http/src/sse.rs`) sit on untrusted-input boundaries: raw diagnostic URL strings and incremental SSE byte streams. Both currently rely solely on hand-authored example tests. ADR-0107 assigns UTF-8 string parsers, security redaction heuristics, and text streaming framers to the `proptest` verification tier running inside `AGENTS.md ## COMPONENT LANES`.

Static audit of `crates/camel-api/src/redact.rs` during spec authoring and review uncovered three real defects on adversarial inputs:

1. **Underflow panic (`redact.rs:391`):** `redact_url_with_query_allowlist_impl` computes `cap - 11` when reserving space for `#[redacted]`, panicking whenever `cap < 11`.
2. **Nested-window panic/corruption (`redact.rs:84-93`):** `authority_windows` emits overlapping nested windows `(s0, e0)` and `(s1, e0)` (`s0 < s1 < e0`) when a scheme-prefixed backslash run occurs inside an open window (e.g. `"//ab:\\1234@"` or `"http://ab:\\user:password@host"`), causing out-of-bounds panics or corrupted offsets in `mask_authority_windows`.
3. **Fragment leak (`redact.rs:355-394`):** `redact_url_with_query_allowlist_impl` splits `?`/`&` before stripping `#`, so a sensitive or credential-shaped query pair before `#...&<secret>` swallows `#` and leaks `&`-delimited fragment bytes verbatim (e.g. `tcp://host?password=p#a=1&b=SECRET` -> `tcp://host?password=<redacted>&b=SECRET`).

## What Changes

Affected crates: workspace root `Cargo.toml`, `camel-api`, and `camel-component-http`.

Included:
- Declare `proptest = "1"` in root `Cargo.toml` `[workspace.dependencies]` and add `proptest = { workspace = true }` to `[dev-dependencies]` of `camel-api` and `camel-component-http` only.
- Fix all three `redact.rs` defects: `cap.saturating_sub(11)`, non-overlapping `authority_windows`, and stripping `#` via `split_once('#')` before `split_once('?')` in `redact_url_with_query_allowlist_impl`.
- Add `proptest!` unit test suites inside `crates/camel-api/src/redact.rs` and `crates/components/camel-http/src/sse_tests.rs` (the `#[path = "sse_tests.rs"]` unit-test module of `sse.rs`), configured with `FileFailurePersistence::Off`.

Excluded:
- Adding `proptest` to any other crate or to `[dependencies]` anywhere in the workspace.
- Changing the 256-byte diagnostic cap policy of `redact.rs` or changing `SseFrameParser` framing semantics.
- Adding `cargo-fuzz`, Kani, Loom, Stateright, or Verus harnesses (owned by sibling missions under `rc-cp3ds`).

## Acceptance criteria

- `proptest` appears only in `[workspace.dependencies]` and `[dev-dependencies]` of `camel-api` and `camel-component-http`; `lint-publish-cycles`, `lint-component-deps`, and `lint-glob-imports` pass.
- All three `redact.rs` defects are fixed and pinned by deterministic regression tests.
- All `proptest!` invariants for `redact.rs` and `SseFrameParser` pass under `cargo test -p camel-api` and `cargo test -p camel-component-http` with zero untracked `proptest-regressions/` files.
- Workspace quality gates (`fmt`, `clippy`, xtask lints, and local component lanes) pass.

## Risk budget

Acceptable: three targeted safety/security fixes in private helpers of `redact.rs` (matching its documented contract) and dev-only `proptest` suites in local component lanes.

Out of bounds: production dependency leakage, breaking existing valid non-nested redaction outputs, asserting mathematically false invariants, or leaving untracked regression files.
