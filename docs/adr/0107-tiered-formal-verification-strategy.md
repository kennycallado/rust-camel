# ADR-0107: Tiered formal verification strategy (Verus, Kani, Loom, Stateright, proptest)

- Date: 2026-12-25
- Status: Accepted by the owner, 2026-12-25 (ratified after `e_opus` review; I1–I3/M1–M8 applied). Unblocks bd `rc-cp3ds.2`, `rc-cp3ds.3`, and `rc-cp3ds.4`.
- Source: bd `rc-cp3ds.1` (parent epic `rc-cp3ds`), OpenSpec change `adr-formal-verification-strategy`.
- Amends: none
- Cross-refs: [ADR-0001](0001-tower-data-plane-split-from-control-plane.md), [ADR-0002](0002-cqrs-runtime-bus-for-route-lifecycle.md), [ADR-0003](0003-hexagonal-lifecycle-core.md), [ADR-0018](0018-two-phase-route-lifecycle-persistence.md), [ADR-0035](0035-leader-epoch-fencing-token.md), [ADR-0055](0055-publish-topology-no-cyclic-devdeps.md), [ADR-0061](0061-unified-transport-auth.md), [ADR-0064](0064-two-tier-testing-contract.md), [ADR-0069](0069-integration-tier-testing-contract.md), [ADR-0075](0075-self-contained-executable-artifact-format.md), [ADR-0101](0101-transacted-block-surface.md), [ADR-0103](0103-host-capability-contracts.md), [ADR-0105](0105-idempotent-reservation-ownership.md), [ADR-0106](0106-tls-provider-policy.md)

## Context

The `rust-camel` workspace validates behavior through unit tests, integration suites, `cargo-fuzz`, and `cargo-mutants`. Those tools catch concrete regressions and coverage holes, but they leave three assurance gaps. First, sampling cannot prove unbounded state-machine invariants across arbitrary event logs. Second, example tests cannot prove exhaustive bitvector parity for security parsers or binary codecs. Third, standard tests rarely expose subtle atomic memory-ordering bugs under adversarial thread schedules.

Unconstrained adoption of formal verification creates severe engineering risks for this workspace:

- Adding `vstd` or inline `verus!` macros to publishable crates breaks the [ADR-0055](0055-publish-topology-no-cyclic-devdeps.md) publish topology and couples crates.io releases to the Verus-pinned toolchain with `rustc_private`.
- Installing verifier toolchains or global `RUSTFLAGS` in the default Nix shell fragments `sccache` keys across every build.
- Unconfigured conditional attributes trip `cargo clippy --workspace --all-features --all-targets -- -D warnings`.
- Blocking PR gates on SMT solver proofs exhausts `conductor-light` autopilot caps during routine refactors.

Verification tiers are orthogonal to the unit and integration test tiers defined in [ADR-0064](0064-two-tier-testing-contract.md) and [ADR-0069](0069-integration-tier-testing-contract.md). Those ADRs govern runtime test harness composition and boot profiles. This ADR governs static proof, bounded model checking, and concurrency exploration across workspace code.

## Decision

### 1. Verified pure synchronous core plus unverified async/Tower shell

Formal verification targets small, pure, synchronous state machines and binary codecs. Tokio `async/await` orchestration, Tower `BoxProcessor` (`Service<Exchange>`, [ADR-0001](0001-tower-data-plane-split-from-control-plane.md)), and I/O adapters stay outside Verus scope.

Production crates extract pure synchronous logic into isolated modules rather than annotating async shells. This preserves the data/control plane split ([ADR-0001](0001-tower-data-plane-split-from-control-plane.md), [ADR-0002](0002-cqrs-runtime-bus-for-route-lifecycle.md)) and the hexagonal lifecycle core ([ADR-0003](0003-hexagonal-lifecycle-core.md)).

### 2. Tiered tool-to-problem, placement, and CI matrix

Each assurance class uses the lightest tool that fits its semantics.

Framing boundary: text and streaming framing in `camel-component-http` (`crates/components/camel-http/src/sse.rs`) and DSL parsers use `proptest` and `cargo-fuzz`. Fixed-layout binary framing with offset arithmetic, overflow checks, and fail-closed bounds in [ADR-0075](0075-self-contained-executable-artifact-format.md) (`crates/camel-cli/src/compile/trailer.rs`) uses Kani or Verus.

| Verification tier | Problem class | Repo target | Placement and toolchain | Clippy, `sccache`, and CI posture |
| --- | --- | --- | --- | --- |
| Verus | Unbounded inductive synchronous cores | [ADR-0018](0018-two-phase-route-lifecycle-persistence.md) journal replay and compaction | Excluded `verification/` (`publish = false`), `devShells.verus` (the exact Rust release pinned by the chosen Verus release's `rust-toolchain.toml`, with `rustc-dev` and `llvm-tools`, plus pinned Z3) | Zero `vstd` in workspace. Non-blocking `assurance-monthly.yml` plus optional PR leg |
| Kani | Bounded unmodified Rust, bitvectors, `f64`, panic-freedom (unwrap, overflow, bounds) | `camel-api` `ssrf.rs` IPv4-mapped and NAT64 rules | Excluded `verification/` harness or `#[cfg(kani)]` with `[workspace.lints.rust] unexpected_cfgs` (or crate `build.rs` `cargo::rustc-check-cfg`). Dedicated Kani shell or CI installer | Clean under `clippy --all-targets -- -D warnings`. Non-blocking `assurance-monthly.yml` |
| Loom | Lock-free and hybrid `Atomic*` plus `Mutex` concurrency | `camel-processor` `circuit_breaker.rs` | Workspace `[dev-dependencies]` behind `#[cfg(all(loom, test))]` (or `--lib` unit-test scope) with `[workspace.lints.rust] unexpected_cfgs` | Run with `RUSTFLAGS="--cfg loom"`; because bare `loom` applies to the whole dependency graph, `rc-cp3ds.2` MUST prove the dependency tree still builds under it (or switch to project-specific `cfg(camel_loom)`), with isolated `CARGO_TARGET_DIR` (no default `sccache` split). Non-blocking CI |
| Stateright | Multi-actor async and crash-recovery protocols | [ADR-0105](0105-idempotent-reservation-ownership.md) fenced leases and [ADR-0035](0035-leader-epoch-fencing-token.md) leader epochs | Excluded `verification/` (`publish = false`), stable Rust | Isolated from workspace gates. Non-blocking `assurance-monthly.yml` |
| `proptest` + `cargo-fuzz` | UTF-8 and string parsers, streaming framing, security heuristics | `camel-api` `redact.rs`, `camel-component-http` (`crates/components/camel-http/src/sse.rs`), `fuzz/` | `proptest`: workspace `[dev-dependencies]`. `cargo-fuzz`: excluded `fuzz/` (`fuzzNightly` + `fuzzCargoShim`) | `proptest` runs in `AGENTS.md ## COMPONENT LANES`. `fuzz/` stays in `fuzz-smoke.yml` and `assurance-monthly.yml` |
| Rust typestate and module sealing | Structural compile-time invariants | [ADR-0061](0061-unified-transport-auth.md) unforgeable tokens | Workspace crates, zero extra dependencies; harnesses under `cfg(kani)`/`cfg(loom)` MUST NOT add constructors to sealed types, and in-crate sealing is review-level only (ADR-0061 Rule 8) | Enforced in standard workspace build and clippy |

The target crates (`camel-api`, `camel-core`, `camel-processor`) inherit `[lints] workspace = true` from root `Cargo.toml`. Cargo forbids adding a per-crate `[lints.rust]` table in those manifests. Declare `cfg(kani)` and `cfg(loom)` in `[workspace.lints.rust] unexpected_cfgs` (or via a crate `build.rs` emitting `cargo::rustc-check-cfg`) so `clippy --all-targets -- -D warnings` stays clean.

Cargo exposes `[dev-dependencies]` inside `src/` only during unit-test compilation. Gate Loom shims in library modules with `#[cfg(all(loom, test))]` (or keep them within `--lib` unit-test scope) so `loom` stays in `[dev-dependencies]` and never leaks into publishable library builds.

### 3. Workspace, publishability, differential oracle, and lockfile hygiene (ADR-0055)

Publishable workspace crates MUST NOT contain inline `verus!` blocks or depend on `vstd`. This rule preserves the [ADR-0055](0055-publish-topology-no-cyclic-devdeps.md) publish topology, `cargo clippy --workspace --all-features`, `cargo fmt --check --all`, `cargo-mutants`, and `sccache`.

Verus models live in a workspace-excluded `verification/` directory (`publish = false`), listed under root `Cargo.toml` `[workspace].exclude` in the same way as `fuzz/`.

To prevent model drift without adding `vstd` to workspace crates, `verification/` holds a differential `proptest` oracle that path-depends on `camel-core`. The oracle compiles verified `exec` functions under Verus ghost-erasure as regular Rust and compares their outputs against the production pure core in `camel-core`. Run this oracle via `cargo test --manifest-path verification/Cargo.toml` inside `devShells.verus` and the non-blocking CI leg, never inside workspace `cargo test`. The oracle requires a public entry point into the `camel-core` pure core because the adapters are `pub(crate)`; `rc-cp3ds.3` decides the export form (for example a `#[doc(hidden)] pub` module), since that is public API.

Mirroring `fuzz-lock-drift` in `.github/workflows/fuzz-smoke.yml` (`rc-v6xeu`), CI validates lockfile hygiene with `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml`. Verification jobs run builds in a linked worktree and use the existing CI `Cold-checkout assertion` step, never building in the main checkout.

### 4. Nix and toolchain isolation (`flake.nix`)

Define a dedicated `devShells.verus` in `flake.nix` with the exact Rust release pinned by the chosen Verus release's `rust-toolchain.toml` (with the `rustc-dev` and `llvm-tools` components), separate from `rustToolchain` and `fuzzNightly`, and a pinned Z3 solver. Guard the pin with a CI lockstep check mirroring `rc-azd9a` in `.github/workflows/assurance-monthly.yml`: flake Verus toolchain == the pinned Verus release's `rust-toolchain.toml`. The Verus toolchain MUST be at or above the workspace `rust-version` (1.97, edition 2024), because the oracle path-depends on `camel-core`; when the Verus pin lags, bump Verus before running the oracle.

Keep Kani in its own devShell or CI installer rather than `devShells.default`. Leave `devShells.default`, stable `rustToolchain`, `fuzzCargoShim`, and `sccache` configuration untouched.

### 5. CI and `conductor-light` governance

Run all solver and model-checker tiers (Verus, Kani, Stateright) plus Loom's `RUSTFLAGS` run as non-blocking legs in `.github/workflows/assurance-monthly.yml`, with optional non-blocking path-filtered PR jobs. This posture matches the workflow's binding anti-obstruction rule and the informational `cargo-mutants` harness policy in `AGENTS.md`.

Report proof or model-check failures to GitHub Issues and bd triage. Fail CI jobs only on infrastructure errors: missing evidence artifacts, lockstep or lockfile drift, or wrapper refusal.

Solver and model-checker tiers MUST NEVER enter `AGENTS.md ## QUALITY GATES` and MUST NEVER block `conductor-light` autopilot workers. This protects the 3-escalation and 2-consecutive-task-rejection autopilot caps from solver churn. Restrict Verus proofs to Accepted ADRs with landed contracts only.

## Pilot and exit criteria

Pilot 1 validates this strategy on three [ADR-0018](0018-two-phase-route-lifecycle-persistence.md) lifecycle persistence seams (`rc-cp3ds.3` followed by `rc-cp3ds.4`, about 60 LOC pure core):

- `RouteRuntimeAggregate` in `crates/camel-core/src/lifecycle/domain/route_runtime.rs`
- `InMemoryRuntimeStore` replay (`apply_replayed_event` and `upsert_replayed_route`) in `crates/camel-core/src/lifecycle/adapters/in_memory.rs`
- `RedbRuntimeEventJournal::compact` in `crates/camel-core/src/lifecycle/adapters/redb_journal.rs`

### Theorem scope

Pilot 1 targets two invariants over the extracted pure core:

1. Unbounded compaction equivalence: `replay(compact(log)) == replay(log)` on the projected `(routes, statuses, recovered)` state, excluding raw retained `events` and command-id dedup state (`seen` / redb `command_ids`).
2. Live-versus-replay version parity: live command application and journal replay advance route versions identically. This theorem is contingent on `rc-cp3ds.3` fixing `apply_command` idempotent no-ops (zero version bump on `Ok(vec![])`) and reconciling `u64` overflow (`saturating_add(1)` in `in_memory.rs` versus `+= 1` in `route_runtime.rs`) inside one shared pure step function. `rc-cp3ds.3` records changing the no-op version bump to zero as an ADR-0018 amendment; ADR-0107 itself amends none.

### Go/No-Go gates (2-week timebox)

The 2-week timebox starts when `rc-cp3ds.4` is claimed, after `rc-cp3ds.3` lands. Pilot 1 passes only if all four gates succeed:

1. **Runtime:** the Verus proof step finishes in `<30s` on CI `ubuntu-latest`, excluding toolchain download and build.
2. **Determinism:** 3 consecutive `workflow_dispatch` (or path-filtered PR) runs of the Verus leg on the same commit produce an identical verdict for every proof obligation and no `rlimit` exhaustion.
3. **Differential binding:** `cargo test --manifest-path verification/Cargo.toml` passes across `>= 10,000` generated command and event sequences.
4. **Maintenance cost:** proof-to-code ratio stays `<= 6:1` (about 360 proof and spec lines for ~60 LOC core) with `<= 2` proof-repair iterations per contract-preserving refactor. The pilot performs at least one scripted contract-preserving refactor of the extracted core and records the repair iterations.

### Exit disposition

- **Go:** evaluate Pilot 2 on either the `TxPhase` state machine ([ADR-0101](0101-transacted-block-surface.md)) or Trailer v2 binary framing ([ADR-0075](0075-self-contained-executable-artifact-format.md)).
- **No-Go:** if any gate fails or the 2-week timebox expires, do not open Pilot 2. Retain the extracted pure core and `proptest` suites in `camel-core`, and freeze or retire `verification/` and `devShells.verus`.

## Consequences

### Easier

- Workspace crates stay publishable on stable Rust with zero `vstd` coupling ([ADR-0055](0055-publish-topology-no-cyclic-devdeps.md)).
- Daily developer builds keep `devShells.default`, `clippy`, `cargo-mutants`, and `sccache` fast and undisturbed.
- Extracting pure synchronous cores improves unit testability and property testing even if Verus reaches No-Go.
- Matching each verification tool to its problem class avoids fighting SMT solvers over floating point, bitvectors, or atomics.

### Harder

- Contributors must keep pure state logic separated from async orchestration and I/O adapters.
- Verus requires a separate Nix shell (`devShells.verus`), a Verus-pinned toolchain, and lockstep maintenance in CI.
- The differential `proptest` oracle checks finite traces between `verification/` and `camel-core` instead of compiling proofs directly inside production crates.

## Alternatives considered

- **Inline `verus!` blocks in publishable crates:** Rejected. Inline proofs couple crates.io releases to the Verus-pinned toolchain with `rustc_private`, break `clippy --workspace --all-features`, and break `cargo-mutants`.
- **Add Verus and Kani to `devShells.default`:** Rejected. Bundling solver toolchains bloats every developer and CI shell and risks splitting `sccache` keys across routine builds.
- **Make solver and model-checker tiers blocking PR or autopilot gates:** Rejected. Solver variance and proof maintenance during unrelated refactors would exhaust `conductor-light` autopilot escalation and rejection caps.
- **Use Verus for every verification tier:** Rejected. Bitvector arithmetic, `f64`, atomic memory ordering, and UTF-8 streaming parsers fit Kani, Loom, and `proptest`/`cargo-fuzz` at much lower proof cost.

## What this ADR does not claim

Formal verification under this strategy does NOT cover or guarantee:

1. **Async runtime and Tower shell:** Tokio scheduling, Tower `BoxProcessor`, channel backpressure, and I/O adapters remain outside proof scope.
2. **External systems and OS durability:** external database or broker scripts (such as [ADR-0105](0105-idempotent-reservation-ownership.md) Redis Lua scripts) and OS `fsync` or crash-storage durability are not verified.
3. **Author trust claims:** declarative host-capability annotations such as `ClassifiedProcessor::pure` ([ADR-0103](0103-host-capability-contracts.md)) remain author-declared contracts, not machine-checked proofs.
4. **Verification trusted computing base (TCB):** Verus, Z3, Kani, Loom, `rustc`, and Nix packaging are trusted components, not verified outputs.
5. **Differential-oracle finiteness:** `proptest` compares `verification/` models against `camel-core` across finite generated inputs rather than proving full refinement.
6. **Bounded checker limits:** Kani, Loom, and Stateright provide guarantees only within their configured unwind, thread, and state-depth bounds.
7. **Native bridges, FFI, and third-party `unsafe`:** out-of-process bridges (`bridges/{jms,xml,cxf}`) and third-party native or `unsafe` dependencies (`rdkafka-sys`, `aws-lc-sys`, `redb`, `wasmtime`) lie outside this verification scope.
8. **Review-level in-crate sealing:** constructors sealed inside a crate ([ADR-0061](0061-unified-transport-auth.md) Rule 8) are enforced at review level only, including for `cfg(kani)`/`cfg(loom)` harnesses, and are not machine-checked here.
