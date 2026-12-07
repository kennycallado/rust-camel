# Gate table — tokio-features-per-crate

Run 2026-12-07, worktree `/home/shared/rust-camel-worktrees/tokio-features-per-crate`
at `91d104f6c` + gate-table commit. `CARGO_TARGET_DIR=/home/shared/tmp/tokio-features-per-crate/target`,
`TMPDIR=/tmp`. Registry source of truth: AGENTS.md `## QUALITY GATES` (parsed by
`scripts/gates-local.sh` — it cannot drift).

## Sweep (transient systemd unit, polled in-turn)

`systemd-run --user --unit=gates-tokio-features --collect` → **exit 0**
(Result=success, ExecMainStatus=0; 37m14s wall, 49m42s CPU; journal:
`journalctl --user -u gates-tokio-features`). Evidence digest: all registry
gates below printed `PASS`; local lanes `PASS lane …` ×47; docker lanes
`SKIP … (GATES_LANES=all; CI owns)` ×~26; zero `FAIL` lines.

## Registry gates (via gates-local.sh — every gate in AGENTS.md)

| gate | exit | note |
|---|---|---|
| fmt check | 0 | PASS |
| clippy (workspace + 3 `-p` follow-ups) | 0 | PASS |
| lint-unwrap | 0 | PASS |
| lint-glob-imports | 0 | PASS |
| lint-unsafe-safety | 0 | PASS |
| lint-missing-docs-ratchet | 0 | PASS |
| lint-secrets | 0 | PASS |
| lint-single-source | 0 | PASS |
| lint-non-exhaustive | 0 | PASS |
| lint-log-levels | 0 | PASS |
| lint-log-redaction | 0 | PASS |
| lint-cancel-tokens | 0 | PASS |
| lint-test-sleep | 0 | PASS |
| lint-no-free-port | 0 | PASS |
| lint-no-raw-http-test-server | 0 | PASS |
| lint-no-env-mutation-unguarded | 0 | PASS |
| lint-unbounded-wait | 0 | PASS |
| lint-ignore | 0 | PASS |
| lint-publish-cycles | 0 | PASS |
| lint-publish-registration | 0 | PASS |
| lint-component-deps | 0 | PASS |
| lint-bridge-versions | 0 | PASS |
| lint-bridge-releases (`lint-bridge-versions --check-releases`) | 0 | PASS — ran inside the same gates-local sweep (registry `PASS` ×31, zero `FAIL`); no dedicated journal line |
| lint-gate-forwarding | 0 | PASS |
| lint-gate-parity | 0 | PASS |
| lint-no-deprecated | 0 | PASS |
| lint-context-citations | 0 | PASS |
| lint-doc-links | 0 | PASS |
| lint-metric-labels | 0 | PASS |
| lint-gates-lanes | 0 | PASS (56/56 internal cases) |
| schema-check | 0 | PASS (ts-rs warnings pre-existing, benign) |
| doc-build | 0 | PASS (`RUSTDOCFLAGS="-D warnings" cargo doc`, 8 `-p` crates) |
| lint-commits | N/A | conductor deviation: remote fetch; CI owns branch-diff |
| doc-guide-test | N/A | skipped by gates-local default (docs toolchain, CI); `docs/**` not modified by this change |
| cargo-audit | N/A | skipped by gates-local default (network, CI-owned) |

## Conductor additions (run separately, sequentially)

| gate | exit | note |
|---|---|---|
| cargo build --workspace | 0 | 11m02s |
| cargo check --workspace | 0 | Task 3.2 (5m07s) |
| cargo test --workspace --lib | 0 | all lib suites ok |
| cargo test -p camel-cli --test feature_profiles default_closure_matches_golden | 0 | fixture UNREGENERATED |
| cargo check -p camel-cli --no-default-features --features flavor-slim | 0 | 36s |
| cargo check -p camel-cli --no-default-features --features flavor-full | CI-OWNED | fails in `rdkafka-sys v4.10.0+2.12.1` build script: `error: failed to run custom build command ... panicked at cmake-0.1.58/src/lib.rs:1132:5` (cmake configure of librdkafka). Reconciliation with Task 3.1: plain `camel-component-kafka` (its `--all-targets` proof) uses `rdkafka = { features = ["tokio"] }` — the default non-CMake build path, which compiles on this host; `flavor-full` adds camel-cli's `kafka` feature = `camel-component-kafka/cmake-build` (`crates/camel-cli/Cargo.toml:209`), switching rdkafka-sys to the CMake build path, which fails here. Host toolchain limit, not a tokio gap; ticket AC 7 fallback per plan — CI's kafka lanes own it |
| per-crate `cargo check -p X --all-targets` + `cargo test -p X --doc --locked` ×63 | 0 | Task 3.1, `proof-per-crate.md` (fake-bridge `--doc` structural N/A → rc-kxl72) |
| AGENTS.md local lane rows for touched crates | 0 | 47 lane runs incl. the 9 added rows + camel-core/camel-test/camel-component-sql lanes |
| openspec validate tokio-features-per-crate --type change | valid | INFO only (skip_specs note) |

## Rust-changed N/A detection

This change is manifest-only (Cargo.toml + AGENTS.md + openspec evidence);
`git diff $(git merge-base HEAD main) --name-only | grep -cE '\.rs$|Cargo\.toml'`
is nonzero (Cargo.toml files), so all cargo gates applied and ran. No gate was
silently skipped; the three N/A rows above are the registry's own
network/docs-toolchain gates with conductor deviations documented in
conductor-light and AGENTS.md.

## Pre-existing-failure exemptions

None used. No gate failed.
