# Proposal: dependabot-93

## Why

Dependabot PR #93 groups 4 cargo version updates. Standing policy: a dependabot PR is not a merge path — consume the content as a change, land it, then the human closes the PR with a pointer to the landing commit (precedent: `4d729c8be` landed #92/#90). bd: rc-2a6pf.

## What Changes

One `Cargo.lock` commit; **`Cargo.lock` is the only implementation change** — no source edits in this mission (all four deps are caret ranges — `rmcp = "3"`, `surrealdb = "4"`, `serde = "1"`, `rand = "0.10"` — so the lock move is compatible with the declared requirements). If either consumer fails to compile against the new versions, park with the failing call sites and get approval to widen scope; do not fix in-mission:

| crate | from | to | consumer | risk |
|---|---|---|---|---|
| `rmcp` | 3.12.1 | 3.13.0 | `camel-component-mcp` | transport/server fixes; one additive API (`max_line_length` on `TokioChildProcessBuilder`) |
| `surrealdb` | 4.0.2 | 4.1.0 | `camel-component-surrealdb` | minor bump; check for API changes |
| `serde` | 1.0.229 | 1.0.230 | everywhere | patch, lock only |
| `rand` | 0.10.4 | 0.10.5 | latest of three rand majors in the lock | patch, lock only |

Explicitly excluded: the Dependabot PR branch and the PR itself (human closes #93), `.opencode/*`, `.github/*`, `flake.nix`, ADR edits, feature-set edits, `cargo test --workspace`, whole-workspace builds, `gates-local.sh`.

## Acceptance criteria

- Lock moves via exactly these commands (disambiguated package specs — the lock carries three `rand` majors):
  `cargo update -p rmcp@3.12.1 --precise 3.13.0`,
  `cargo update -p surrealdb@4.0.2 --precise 4.1.0`,
  `cargo update -p serde@1.0.229 --precise 1.0.230`,
  `cargo update -p rand@0.10.4 --precise 0.10.5`.
  The authorized movements are the four targets plus their lockstep companions: `rmcp-macros`, `serde_core`/`serde_derive`, the `surrealdb*` family (including the new `surrealdb-cbor` member) and `surrealmx`, and the collapse of the duplicate `jsonwebtoken 10.4.0` entry into the workspace's existing `11.1.0` line. The authority is the package-set delta (`cargo metadata --locked`, name@version before vs after), pasted in the park and read by a human: **any name@version change outside those families stops the mission** (`unexplained-drift`). Dependency-list rewrites inside already-present records are cargo's normal bookkeeping, not drift, and need no authorization.
- Sandbox posture: no name from the deny set `wasmtime*`, `pulley*`, `wiggle*`, `cranelift*`, `wasmparser`, `wasm-encoder`, `wasm-compose`, `wasm-metadata`, `wasmprinter`, `wit-*` may appear in the package-set delta. A record that already exists may gain a dependency-list rewrite (for example a `rand` ref inside `wasmtime-wasi`, whose own version does not change): that is not a package-set change and needs no authorization.
- `cargo check --locked -p camel-component-mcp --all-targets` and `cargo check --locked -p camel-component-surrealdb --all-targets` exit 0, run on Rust 1.97.0 where that toolchain is available locally; the workspace-wide MSRV floor check stays with CI under ADR-0095. Compile failure is a scope-widening event per "What Changes", not an in-mission fix.
- `cargo test --locked -p camel-component-mcp` (own tests/) and `cargo test --locked -p camel-component-surrealdb --lib` pass. Docker/integration lanes (`integration-surreal`, `itest-e2e`) are explicitly deferred to CI.
- All five order gates pass (exit 0) with exit codes recorded: `cargo xtask lint-publish-cycles`, `cargo xtask lint-component-deps`, `cargo xtask schema --check`, `cargo fmt --check --all`, `cargo clippy -p camel-component-mcp -p camel-component-surrealdb --all-targets -- -D warnings`.
- ADR-level triggers checked and stated in the park report: MSRV floor, feature removal, sandbox posture.
- Mission parks at the merge gate: no merge, no push, no archive, bd stays open.

## Risk budget

- Acceptable: companion movements inside the four named families; the `cargo metadata --locked` package-set delta is the authority.
- Not acceptable: source edits in this mission (compile/test failures park with the failing call sites for a scope-widening decision), manifest edits, silent feature drops, any name@version change outside the authorized families in the package-set delta, any deny-set family movement (`wasmtime*`, `pulley*`, `wiggle*`, `cranelift*`, `wasmparser`, `wasm-encoder`, `wasm-compose`, `wasm-metadata`, `wasmprinter`, `wit-*`) — unexplained lock drift, merge/push/archive from the mission.
- Fallback: `@experts/e_gpt` blessing first, single `@experts/e_glm` fallback per the mission order.
