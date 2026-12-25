# Design: adr-formal-verification-strategy

## Approach

Author `docs/adr/0107-tiered-formal-verification-strategy.md` and index it in `CONTEXT-MAP.md`. Match the metadata and section structure of ADR-0105 and ADR-0106 (`Date`, `Status`, `Source`, `Amends: none`, `Cross-refs`, `Context`, `Decision`, `Consequences`, `Pilot and exit criteria`, `What this ADR does not claim`). Record `- Status: Proposed (2026-12-25)` on the feature branch, noting that it flips to `Accepted` upon owner/master merge to `main`, which unblocks `rc-cp3ds.2`, `rc-cp3ds.3`, and `rc-cp3ds.4`. Omit runnable `rust` fenced code blocks so `mdbook test` passes cleanly.

ADR-0107 codifies six binding strategy decisions. Verification tiers are orthogonal to ADR-0064 and ADR-0069 unit/integration test tiers.

### 1. Verified pure synchronous core plus unverified async/Tower shell

Formal verification targets small, pure, synchronous state machines and codecs. Tokio `async/await` orchestration, Tower `BoxProcessor` (`Service<Exchange>`, ADR-0001), and I/O adapters stay outside Verus scope. Production crates extract pure logic rather than annotating async shells.

### 2. Tiered tool-to-problem, placement, and CI matrix

Framing boundary: text and streaming framing (`crates/components/camel-http/src/sse.rs`, DSL parsers) uses `proptest` and `cargo-fuzz`. Fixed-layout binary framing with offset arithmetic, overflow checks, and fail-closed bounds (ADR-0075 `trailer.rs`) uses Kani or Verus.

| Verification tier | Problem class | Repo target | Placement & toolchain | Clippy / `sccache` / CI posture |
| --- | --- | --- | --- | --- |
| Verus | Unbounded inductive sync cores | ADR-0018 journal replay/compaction | Excluded `verification/` (`publish = false`), `devShells.verus` (pinned nightly `rustc_private` + Z3) | Zero `vstd` in workspace. Non-blocking `assurance-monthly.yml` + optional PR leg |
| Kani | Bounded unmodified Rust, bitvectors, `f64`, `allow-unwrap` | `camel-api` `ssrf.rs` IPv4-mapped/NAT64 | Excluded `verification/` harness or `#[cfg(kani)]` with `[lints.rust] unexpected_cfgs` check-cfg. Dedicated Kani shell/CI installer | Clean under `clippy --all-targets -- -D warnings`. Non-blocking `assurance-monthly.yml` |
| Loom | Lock-free and hybrid `Atomic*` + `Mutex` concurrency | `camel-processor` `circuit_breaker.rs` | Workspace `dev-dependency` behind `#[cfg(loom)]` with `unexpected_cfgs` check-cfg | Run with `RUSTFLAGS="--cfg loom"` and isolated `CARGO_TARGET_DIR` (no default `sccache` split). Non-blocking CI |
| Stateright | Multi-actor async and crash-recovery protocols | ADR-0105 fenced leases, ADR-0035 leader epochs | Excluded `verification/` (`publish = false`), stable Rust | Isolated from workspace gates. Non-blocking `assurance-monthly.yml` |
| `proptest` + `cargo-fuzz` | UTF-8/string parsers, streaming framing, security heuristics | `camel-api` `redact.rs`, `camel-component-http` (`crates/components/camel-http/src/sse.rs`), `fuzz/` | `proptest`: workspace `dev-dependency`. `cargo-fuzz`: excluded `fuzz/` (`fuzzNightly` + `fuzzCargoShim`) | `proptest` runs in `AGENTS.md ## COMPONENT LANES`. `fuzz/` stays in `fuzz-smoke.yml` and `assurance-monthly.yml` |
| Rust typestate & sealing | Structural compile-time invariants | ADR-0061 unforgeable tokens | Workspace crates, zero extra deps | Enforced in standard workspace build and clippy |

### 3. Workspace, publishability, differential oracle, and lockfile hygiene (ADR-0055)

Publishable crates MUST NOT contain inline `verus!` blocks or depend on `vstd`, preserving ADR-0055 publish topology, `cargo clippy --workspace --all-features`, `cargo fmt --check --all`, `cargo-mutants`, and `sccache`. Verus models live in workspace-excluded `verification/` (listed in root `Cargo.toml` `[workspace].exclude`, mirroring `fuzz/`).

Drift binding runs inside `verification/` (`publish = false`, path-depending on `camel-core`), executed via `cargo test --manifest-path verification/Cargo.toml` under `devShells.verus` and the non-blocking CI leg (not workspace `cargo test`). Single-source mechanism: `verification/` compiles the verified `exec` functions under Verus ghost-erasure as ordinary Rust and runs a differential `proptest` oracle comparing them against the production pure core in `camel-core`. Mirroring `fuzz-smoke.yml` (`rc-v6xeu`), CI runs a `verification/Cargo.lock` drift check (`cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml`) and a cold-checkout `./target` assertion in a linked worktree.

### 4. Nix and toolchain isolation (`flake.nix`)

Verus runs in `devShells.verus` with a dated pinned nightly `rustc_private` toolchain (separate from `fuzzNightly`) and pinned Z3. A CI lockstep check mirrors the `rc-azd9a` `fuzzNightly` check in `.github/workflows/assurance-monthly.yml`. Kani uses its own shell or CI installer rather than `devShells.default`. `devShells.default`, stable `rustToolchain`, `fuzzCargoShim`, and `sccache` stay untouched.

### 5. CI and `conductor-light` governance

All solver and model-checker tiers (Verus, Kani, Stateright) plus Loom's `RUSTFLAGS` run execute as non-blocking legs in `.github/workflows/assurance-monthly.yml` (with optional non-blocking path-filtered PR legs), matching its anti-obstruction policy and the informational `cargo-mutants` harness in `AGENTS.md`. Proof or check failures become GitHub Issue content and bd triage items. Only infrastructure errors (missing evidence, lockstep or lockfile drift, wrapper refusal) fail a job. Solver and model-checker tiers MUST NEVER enter `AGENTS.md ## QUALITY GATES` or block `conductor-light` autopilot workers (protecting the 3-escalation and 2-consecutive-task-rejection caps). Verus targets Accepted ADRs with landed contracts only.

### 6. Pilot 1 seams, theorem scope, and falsifiable Go/No-Go criteria

Pilot 1 covers three ADR-0018 seams (`rc-cp3ds.3` then `rc-cp3ds.4`, ~60 LOC pure core): `RouteRuntimeAggregate` (`route_runtime.rs`), `InMemoryRuntimeStore` replay (`apply_replayed_event` and `upsert_replayed_route` in `in_memory.rs`), and `RedbRuntimeEventJournal::compact` (`redb_journal.rs`).

Theorem scope:
- Unbounded `replay(compact(log)) == replay(log)` on projected `(routes, statuses, recovered)` state (excluding raw retained `events` and `command_ids`).
- Live-versus-replay version parity, contingent on `rc-cp3ds.3` fixing `apply_command` idempotent no-ops (zero version bump on `Ok(vec![])`) and reconciling `u64` overflow (`saturating_add(1)` in `in_memory.rs` versus `+= 1` in `route_runtime.rs`) in the shared pure step function.

Go/No-Go exit gates (2-week timebox):
1. Proof step finishes in `<30s` on CI `ubuntu-latest` (excluding toolchain download/build).
2. 3 of 3 consecutive CI runs produce zero solver variance under pinned Z3 and explicit `rlimit`.
3. Differential `proptest` passes (`cargo test --manifest-path verification/Cargo.toml`) across `>= 10,000` generated sequences.
4. Proof-to-code ratio `<= 6:1` (~360 proof/spec lines for ~60 LOC core) and `<= 2` proof-repair iterations per contract-preserving refactor.

Go opens Pilot 2 evaluation (`TxPhase` state machine in ADR-0101 or Trailer v2 in ADR-0075). No-Go (any missed gate or timebox expiry) halts Pilot 2, keeps the extracted pure core and `proptest` suites in `camel-core`, and freezes or retires `verification/` and `devShells.verus`.

### Explicit non-claims and index update

`## What this ADR does not claim` excludes: (1) Tokio scheduling, Tower `BoxProcessor`, and I/O adapters, (2) external DB/broker scripts (ADR-0105 Redis Lua scripts) and OS `fsync` durability, (3) author trust claims such as `ClassifiedProcessor::pure` (ADR-0103), (4) the verification TCB (Verus, Z3, Kani, Loom, `rustc`, Nix), (5) differential-oracle finiteness (`proptest` samples finite inputs, not full refinement), (6) boundedness of Kani, Loom, and Stateright outside configured unwind/thread/depth bounds, and (7) native bridges, FFI, and third-party `unsafe` (`bridges/{jms,xml,cxf}`, `rdkafka-sys`, `aws-lc-sys`, `redb`, `wasmtime`).

`CONTEXT-MAP.md` adds one plain-prose bullet under `## Architecture Decisions` linking `./docs/adr/0107-tiered-formal-verification-strategy.md` with no unlanded symbol backticks.

## Affected crates

- None. Modifies `docs/adr/0107-tiered-formal-verification-strategy.md` and `CONTEXT-MAP.md` only.

## Architecture boundaries

No Runtime, DSL, Components, Services, Languages, or Functions code changes. Preserves the data/control plane split (ADR-0001, ADR-0002), hexagonal lifecycle core (ADR-0003), publish topology (ADR-0055), test tiers (ADR-0064, ADR-0069), and host-capability trust posture (ADR-0103). `skip_specs: true` applies because `openspec/specs/**` holds no formal-verification capability spec.

## Alternatives considered

- **Inline `verus!` in publishable crates:** Rejected. Couples crates.io releases to nightly `rustc_private`, breaks `clippy --all-features`, and breaks `cargo-mutants`.
- **Add Verus/Kani to `devShells.default`:** Rejected. Bloats every shell and fragments `sccache` keys.
- **Make solver tiers blocking gates:** Rejected. Solver churn would exhaust `conductor-light` autopilot caps on unrelated PRs.
- **Use Verus for every tier:** Rejected. Bitvectors, `f64`, atomics, and UTF-8 parsers fit Kani, Loom, and `proptest`/`cargo-fuzz` at far lower cost.
