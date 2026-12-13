# Design: dependabot-93

## Context

Lock-only consumption of dependabot PR #93. Four `cargo update -p <crate> --precise <version>` invocations produce one `Cargo.lock` commit. The two consumer crates (`camel-component-mcp` for rmcp, `camel-component-surrealdb` for surrealdb) must compile `--all-targets` and pass their order-designated suites. serde/rand are patch, lock-only — no direct consumer proof beyond workspace gates that read the lock (`lint-publish-cycles`, `schema --check`).

## Probes (run in design, conclusions recorded here)

1. **Manifest shape** (workspace `Cargo.toml`): `rmcp = { version = "3", features = [client, server, transport-streamable-http-server, transport-streamable-http-client, transport-streamable-http-client-reqwest] }` (line 166); `surrealdb = { version = "4", default-features = false, features = [protocol-ws, protocol-http, rustls, kv-mem] }` (line 167); `serde = "1"` + derive (194); `rand = "0.10"` (299). All caret ranges → **no manifest edits required**; the lock move cannot violate a declared requirement. Lock-only delivery: source fixes are out of scope in-mission (scope widening needs approval).
2. **crates.io probe** (2026-12-13, crates.io API v1): `rmcp 3.13.0` msrv **1.88**, not yanked; `surrealdb 4.1.0` declares **no msrv** (floor unverified upstream — not treated as a pass); `serde 1.0.230` msrv **1.71**; `rand 0.10.5` msrv **1.85**. Workspace MSRV is **1.97** (`Cargo.toml:65`).
3. **Feature survival**: every consumer-declared feature exists in the target versions (rmcp 5/5 of the 29 features; surrealdb 4/4 of the 17). **No feature removal.**
4. **rmcp 3.13.0 delta** (bd rc-2a6pf / PR body): transport/server fixes (SSE resume, Last-Event-ID, cursor rejection, sink/frame completion) and one **additive** API (`max_line_length` on `TokioChildProcessBuilder`). Additive API ⇒ no expected consumer change; the `--locked --all-targets` compile proof is the oracle. A compile failure parks with the failing call sites for a scope-widening decision; it is never fixed in-mission.
5. **Pre-plan lock probe** (2026-12-13, run on the identical base lock; the lock was reverted between runs): the four `--precise` updates move the four targets and their lockstep companions - `rmcp-macros`, `serde_core`/`serde_derive`, the `surrealdb*` family (including the new `surrealdb-cbor` member), `surrealmx` - and collapse the duplicate `jsonwebtoken 10.4.0` entry into the workspace's existing `11.1.0` line, so workspace code sees no jsonwebtoken version change (`Cargo.toml:197`). Dependency-list rewrites inside already-present records are what cargo does when versions move: refs to moved versions (`rand 0.10.4` to `rand 0.10.5`; `itertools`/`getrandom` re-points) and feature-unification growth (`ahash` gains `getrandom 0.3.4`; `jsonwebtoken 11.1.0` gains the seven dependency lines of its `rust_crypto` feature because `surrealdb-expr 4.1.0` declares a wasm-target-gated dep on it). They are not drift and need no authorization. The probe's conclusion is stated as families, not counts: the package-set delta (name@version before vs after) is the contract, produced by `cargo metadata --locked`, read by a human, and recorded in the park. **Sandbox posture**: no deny-set family changes name@version; `wasmtime-wasi 51.0.1` keeps its identity and only gains a `rand` ref rewrite, so it does not appear in the package-set delta. **JWT native backend** (registry metadata, crates.io API 2026-12-13): `surrealdb-expr 4.1.0` declares one jsonwebtoken dep for native targets and one for wasm targets; `aws-lc-rs` was already in the record from the workspace's own `aws_lc_rs` feature, and under resolver v2 native builds keep it. STAGE 3 proves it by observation with `cargo tree --locked -p camel-component-surrealdb -i jsonwebtoken -e features`.

## ADR-level trigger checks (answers for the park report)

- **MSRV floor**: no trigger at the declared-metadata level — rmcp/serde/rand all declare msrv ≤ 1.97; surrealdb declares none, so its floor is verified operationally: the locked consumer checks run on Rust **1.97.0** where that toolchain is available locally, and the workspace-wide floor check stays with CI under ADR-0095. surrealdb 4.1.0 declares no MSRV, so the floor is proven by the locked consumer `cargo check` on 1.97.0; if that toolchain is not installed locally the park says "floor unproven locally, owned by CI (ADR-0095)" instead of "no trigger".
- **Feature removal**: no trigger — all declared features survive; manifests untouched.
- **Sandbox posture**: proven by observation at STAGE 3 - no name from the deny set (`wasmtime*`, `pulley*`, `wiggle*`, `cranelift*`, `wasmparser`, `wasm-encoder`, `wasm-compose`, `wasm-metadata`, `wasmprinter`, `wit-*`) may appear in the package-set delta. A dependency-list rewrite inside a record that already exists (for example a `rand` ref) is not a package-set change: it needs no authorization and is not an exception.

## Risks & mitigations

- Transitive drift: `cargo update -p <pkg> --precise <ver>` is minimal by construction, but lockstep families move with it. The stop rule is the package-set delta: any name@version change outside {`rmcp`, `rmcp-macros`, `serde`, `serde_core`, `serde_derive`, `rand 0.10.x`, `surrealdb*`, `surrealmx`} or any deny-set family name stops the mission as `unexplained-drift`; the diff is pasted in the park.
- surrealdb 4.1 minor bump: no API-change intel available pre-compile; the `--locked --all-targets` proof plus `--locked --lib` suite is the oracle. A failure parks with call sites for scope widening; it is not fixed in-mission. The live lane (`integration-surreal` CI job, docker) is **deferred to CI** and marked as such.
- Disk: `CARGO_TARGET_DIR=/home/shared/tmp/dependabot-93/target`, `TMPDIR=/home/shared/tmp`, `SCCACHE_CACHE_SIZE=12G`; df pre-check done (81 G free ≥ 55 G); target deleted at park.

## Phases

Single-phase change: no `## Phase N` decomposition — the lock commit precedes proof, and proof is one coherent block.

## Rejected alternatives

- Merging PR #93 directly: policy — dependabot PRs are not a merge path (2026-12-12, #92/#90 precedent).
- `cargo update` without `--precise`: would drag unrelated transitives and blur the delta table.
