# Tasks: adr-formal-verification-strategy

## Documentation (ADR-0107 and CONTEXT-MAP)

### Task 1.1: Author ADR-0107 tiered formal verification strategy and index it in CONTEXT-MAP.md

**Files:**
- `docs/adr/0107-tiered-formal-verification-strategy.md` (new)
- `CONTEXT-MAP.md` (modified)

**Steps:**
1. Create `docs/adr/0107-tiered-formal-verification-strategy.md` in English following `ste-writing` prose rules (short active sentences, expanded contractions, no em-dashes, no semicolons in prose, no slop verbs such as `leverage`, `utilize`, `facilitate`, `ensure`, or `prior to`, and no runnable `rust` fenced code blocks so `mdbook test` stays green).
2. Add the title `# ADR-0107: Tiered formal verification strategy (Verus, Kani, Loom, Stateright, proptest)` and bullet metadata matching ADR-0105 and ADR-0106:
   - `- Date: 2026-12-25`
   - `- Status: Proposed (2026-12-25). Flips to Accepted upon owner or master merge to main, which unblocks bd rc-cp3ds.2, rc-cp3ds.3, and rc-cp3ds.4.`
   - `- Source: bd rc-cp3ds.1 (parent epic rc-cp3ds), OpenSpec change adr-formal-verification-strategy.`
   - `- Amends: none`
   - `- Cross-refs:` relative links to sibling ADRs using exact filenames: `[ADR-0001](0001-tower-data-plane-split-from-control-plane.md)`, `[ADR-0002](0002-cqrs-runtime-bus-for-route-lifecycle.md)`, `[ADR-0003](0003-hexagonal-lifecycle-core.md)`, `[ADR-0018](0018-two-phase-route-lifecycle-persistence.md)`, `[ADR-0035](0035-leader-epoch-fencing-token.md)`, `[ADR-0055](0055-publish-topology-no-cyclic-devdeps.md)`, `[ADR-0061](0061-unified-transport-auth.md)`, `[ADR-0064](0064-two-tier-testing-contract.md)`, `[ADR-0069](0069-integration-tier-testing-contract.md)`, `[ADR-0075](0075-self-contained-executable-artifact-format.md)`, `[ADR-0101](0101-transacted-block-surface.md)`, `[ADR-0103](0103-host-capability-contracts.md)`, `[ADR-0105](0105-idempotent-reservation-ownership.md)`, and `[ADR-0106](0106-tls-provider-policy.md)`.
3. Write `## Context` summarizing the assurance gap left by unit tests, integration suites, `cargo-fuzz`, and `cargo-mutants` (unbounded state-machine invariants, exhaustive bitvector parity, atomic memory ordering), the risks of unconstrained adoption (breaking ADR-0055 publish topology, fragmenting `sccache`, tripping `clippy --workspace --all-features --all-targets -- -D warnings`, exhausting `conductor-light` autopilot caps), and stating explicitly that verification tiers are orthogonal to ADR-0064 and ADR-0069 unit and integration test tiers.
4. Write `## Decision` with five numbered subsections matching `design.md` Decisions 1 to 5 and incorporating all three #178 review notes:
   - **1. Verified pure synchronous core plus unverified async/Tower shell:** target small pure synchronous state machines and codecs. Keep Tokio `async/await` orchestration, Tower `BoxProcessor` (`Service<Exchange>`, ADR-0001), and I/O adapters outside Verus scope. Extract pure cores rather than annotating async shells.
   - **2. Tiered tool-to-problem, placement, and CI matrix:** include the six-row Markdown table covering Verus, Kani, Loom, Stateright, `proptest` + `cargo-fuzz`, and Rust typestate and module sealing. State the framing boundary explicitly (text and streaming framing in `camel-component-http` at `crates/components/camel-http/src/sse.rs` and DSL parsers use `proptest` and `cargo-fuzz`, while fixed-layout binary framing with offset arithmetic, overflow checks, and fail-closed bounds in ADR-0075 `trailer.rs` uses Kani or Verus). Cite ADR-0105 fenced leases and ADR-0035 leader epochs in the Stateright row. Specify `[workspace.lints.rust] unexpected_cfgs` (or crate `build.rs` `cargo::rustc-check-cfg`) rather than per-crate `[lints.rust]` for `cfg(kani)` and `cfg(loom)`. Specify `#[cfg(all(loom, test))]` (or `--lib` unit-test scope) for Loom shims in library modules so `loom` stays a `[dev-dependencies]` entry without leaking into publishable library builds, run with `RUSTFLAGS="--cfg loom"` and an isolated `CARGO_TARGET_DIR`.
   - **3. Workspace, publishability, differential oracle, and lockfile hygiene (ADR-0055):** ban inline `verus!` blocks and `vstd` dependencies in publishable workspace crates. Place Verus models in workspace-excluded `verification/` (`publish = false`, listed in root `Cargo.toml` `[workspace].exclude`, mirroring `fuzz/`). Place the differential `proptest` oracle inside `verification/` (path-depending on `camel-core`), run via `cargo test --manifest-path verification/Cargo.toml` under `devShells.verus` and the non-blocking CI leg using Verus ghost-erasure (compiling verified `exec` functions as regular Rust and comparing against the production pure core in `camel-core`). Require a `verification/Cargo.lock` drift check (`cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml`, mirroring `fuzz-lock-drift` in `.github/workflows/fuzz-smoke.yml`, `rc-v6xeu`) and require running verification builds in a linked worktree and asserting `./target` is absent from the main checkout.
   - **4. Nix and toolchain isolation (`flake.nix`):** define a dedicated `devShells.verus` with a dated pinned nightly `rustc_private` toolchain (separate from `fuzzNightly`) and pinned Z3, guarded by a CI lockstep check mirroring `rc-azd9a` in `.github/workflows/assurance-monthly.yml`. Keep Kani in its own shell or CI installer rather than `devShells.default`. Leave `devShells.default`, stable `rustToolchain`, `fuzzCargoShim`, and `sccache` untouched.
   - **5. CI and `conductor-light` governance:** run all solver and model-checker tiers (Verus, Kani, Stateright) plus Loom's `RUSTFLAGS` run as non-blocking legs in `.github/workflows/assurance-monthly.yml` (plus optional non-blocking path-filtered PR jobs), aligned with the binding anti-obstruction rule and the informational `cargo-mutants` harness posture in `AGENTS.md`. Report proof or check failures to GitHub Issues and bd triage, and fail jobs only on infrastructure errors (missing evidence, lockstep or lockfile drift, wrapper refusal). Ban solver and model-checker tiers from `AGENTS.md ## QUALITY GATES` and from blocking `conductor-light` autopilot workers (protecting the 3-escalation and 2-consecutive-task-rejection caps). Restrict Verus to Accepted ADRs with landed contracts.
5. Write `## Pilot and exit criteria` matching `design.md` Decision 6:
   - Name all three ADR-0018 seams (`rc-cp3ds.3` followed by `rc-cp3ds.4`, ~60 LOC pure core): `RouteRuntimeAggregate` (`crates/camel-core/src/lifecycle/domain/route_runtime.rs`), `InMemoryRuntimeStore` replay (`apply_replayed_event` and `upsert_replayed_route` in `crates/camel-core/src/lifecycle/adapters/in_memory.rs`), and `RedbRuntimeEventJournal::compact` (`crates/camel-core/src/lifecycle/adapters/redb_journal.rs`).
   - Pin theorem scope: unbounded `replay(compact(log)) == replay(log)` on projected `(routes, statuses, recovered)` state (excluding raw retained `events` and `command_ids`), plus live-versus-replay version parity contingent on `rc-cp3ds.3` fixing `apply_command` idempotent no-ops (zero version bump on `Ok(vec![])`) and reconciling `u64` overflow (`saturating_add(1)` in `in_memory.rs` versus `+= 1` in `route_runtime.rs`) in one shared pure step function.
   - State the 2-week timebox and all four falsifiable Go gates (`<30s` proof step on CI `ubuntu-latest` excluding toolchain download and build, 3 of 3 consecutive CI runs with zero solver variance under pinned Z3 and explicit `rlimit`, differential `proptest` passing across `>= 10,000` generated sequences, proof-to-code ratio `<= 6:1` and `<= 2` proof-repair iterations per contract-preserving refactor).
   - State Go outcome (evaluate Pilot 2: `TxPhase` state machine in ADR-0101 or Trailer v2 framing in ADR-0075) and explicit No-Go disposition (do not open Pilot 2, retain the extracted pure core and `proptest` suites in `camel-core`, and freeze or retire `verification/` and `devShells.verus`).
6. Write `## Consequences` (Easier / Harder subsections) and `## Alternatives considered` (covering inline `verus!` in publishable crates, adding Verus/Kani to `devShells.default`, blocking PR/autopilot gates, and single-tool Verus-everywhere).
7. Write `## What this ADR does not claim` listing all seven exclusions from `design.md`: (1) Tokio scheduling, Tower `BoxProcessor`, and I/O adapters, (2) external database or broker scripts (ADR-0105 Redis Lua scripts) and OS `fsync` durability, (3) author trust claims such as `ClassifiedProcessor::pure` (ADR-0103), (4) verification TCB (Verus, Z3, Kani, Loom, `rustc`, Nix packaging), (5) differential-oracle finiteness (`proptest` samples finite inputs rather than proving full refinement), (6) boundedness of Kani, Loom, and Stateright outside configured unwind, thread, and depth bounds, and (7) native bridges, FFI, and third-party `unsafe` (`bridges/{jms,xml,cxf}`, `rdkafka-sys`, `aws-lc-sys`, `redb`, `wasmtime`).
8. Edit `CONTEXT-MAP.md` under `## Architecture Decisions` directly after the `- [0106](./docs/adr/0106-tls-provider-policy.md)` line to append one concise bullet linking `./docs/adr/0107-tiered-formal-verification-strategy.md`. Keep the bullet plain prose with existing ADR numbers only (zero unlanded symbol backticks and zero bare `.rs` line-number references so `lint-context-citations` passes).
9. Verify no files under `docs/audits/` are created or referenced.

**Tests:** (docs-only executable verification specifications)
- `adr-0107-structure-and-status`:
  - `setup`: Task 1.1 files written in the worktree.
  - `action`: inspect headings, status line, #178 technical notes, fenced code blocks, and STE slop markers in `docs/adr/0107-tiered-formal-verification-strategy.md`.
  - `command`: `test -f docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "^# ADR-0107:" docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "^- Status: Proposed (2026-12-25)" docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "^## Context$" docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "^## Decision$" docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "^## Pilot and exit criteria$" docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "^## Consequences$" docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "^## What this ADR does not claim$" docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "workspace\.lints\.rust" docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "cfg(all(loom, test))" docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "linked worktree" docs/adr/0107-tiered-formal-verification-strategy.md && grep -q "absent from the main checkout" docs/adr/0107-tiered-formal-verification-strategy.md && ! grep -q '^```rust' docs/adr/0107-tiered-formal-verification-strategy.md && ! grep -niE "—|leverage|utilize|facilitate|ensure|prior to|seamless|robust|powerful|it is important to note" docs/adr/0107-tiered-formal-verification-strategy.md`
  - `assert`: exits 0 (all required sections, status, #178 notes present, zero runnable rust fences, zero STE slop markers).
  - `expected`: fails before Task 1.1 (file absent), passes after Task 1.1.
- `context-map-adr-0107-entry`:
  - `setup`: `CONTEXT-MAP.md` updated in the worktree.
  - `action`: confirm ADR-0107 is indexed immediately after ADR-0106 under `## Architecture Decisions` with a valid relative path.
  - `command`: `grep -n "0107-tiered-formal-verification-strategy.md" CONTEXT-MAP.md && grep -A1 "0106-tls-provider-policy.md" CONTEXT-MAP.md | grep -q "0107-tiered-formal-verification-strategy.md"`
  - `assert`: exits 0 with exactly one ADR-0107 bullet directly following ADR-0106.
  - `expected`: fails before Task 1.1, passes after Task 1.1.
- `doc-and-repo-lints`:
  - `setup`: Task 1.1 applied in the worktree (run from worktree root inside Nix devShell).
  - `action`: execute documentation and repository hygiene linters from `AGENTS.md ## QUALITY GATES`.
  - `command`: `cargo xtask lint-doc-links && cargo xtask lint-context-citations && cargo xtask lint-secrets && cargo xtask lint-ignore && cargo xtask lint-single-source`
  - `assert`: every linter exits 0 with zero violations.
  - `expected`: passes after Task 1.1 (catches broken ADR links, invalid `CONTEXT-MAP.md` citations, tracked audit paths, or secret hits).
- `mdbook-build-and-test`:
  - `setup`: Task 1.1 applied in the worktree (`docs/**` changed).
  - `action`: build the mdBook site (invoking `docs/scripts/mdbook-adrs.py`) and run `mdbook test`.
  - `command`: `(cd docs && mdbook build && mdbook test)`
  - `assert`: exits 0 with zero build or doctest errors and ADR-0107 rendered in the book output.
  - `expected`: passes after Task 1.1.
- `openspec-change-valid`:
  - `setup`: Task 1.1 applied in the worktree.
  - `action`: validate OpenSpec change structure.
  - `command`: `openspec validate adr-formal-verification-strategy --type change --json`
  - `assert`: exits 0 with `"valid": true` and `"failed": 0`.
  - `expected`: passes before and after Task 1.1.
- `docs-only-diff-scope`:
  - `setup`: Task 1.1 applied in the worktree (uncommitted or committed against `main`).
  - `action`: check tracked and untracked files against `main` for any Rust source or manifest changes.
  - `command`: `! { git diff main --name-only && git ls-files --others --exclude-standard; } | grep -E '\.rs$|Cargo\.toml$|Cargo\.lock$|flake\.nix$'`
  - `assert`: exits 0 (zero Rust source, Cargo manifest, lockfile, or flake changes).
  - `expected`: passes after Task 1.1.

**Acceptance:**
- `docs/adr/0107-tiered-formal-verification-strategy.md` exists, carries `- Status: Proposed (2026-12-25)`, covers all decisions and non-claims in `design.md` plus all three #178 notes, and passes `adr-0107-structure-and-status`.
- `CONTEXT-MAP.md` contains the ADR-0107 index entry directly after ADR-0106 and passes `context-map-adr-0107-entry`.
- `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`, `cargo xtask lint-secrets`, `cargo xtask lint-ignore`, and `cargo xtask lint-single-source` all exit 0.
- `(cd docs && mdbook build && mdbook test)` exits 0.
- `openspec validate adr-formal-verification-strategy --type change --json` exits 0 with `"valid": true`.
- `docs-only-diff-scope` exits 0 (zero `.rs`, `Cargo.toml`, `Cargo.lock`, or `flake.nix` changes).

- [x] 1.1
