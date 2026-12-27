# Design: fuzz-lock-refresh

## Approach

Use the existing pinned nightly shim to update the separate fuzz lock. First request serde_json 1.0.157 and url 2.5.9 with targeted `cargo +nightly update --manifest-path fuzz/Cargo.toml -p PACKAGE --precise VERSION` commands. Cargo may also reconcile stale path-package metadata. Inspect that reconciliation instead of blindly refreshing all packages.

Keep manifests unchanged unless a proven constraint blocks resolution. Stop and park `blocked: scope-stop` if success requires changes outside `fuzz/Cargo.lock`, the conditionally allowed `fuzz/Cargo.toml`, and this change directory.

## Baseline probes

Base: `dba8585edf7d26648ed5fa44a6b611909e58cfc5`.
Evidence logs: `/home/shared/tmp/fuzz-lock-refresh/evidence/`.

The active cargo shim dispatches `+nightly` to
`/nix/store/17v8blxx2x3i2srr27mrjmi46jp4p6b9-rust-minimal-1.100.0-nightly-2026-09-24/bin/cargo`.
`cargo +nightly --version` prints `cargo 1.100.0-nightly (98a09e7e7 2026-09-21)`.
The matching rustc prints `rustc 1.100.0-nightly (6eeff9a52 2026-09-23)`.
The store date matches both flake `fuzzNightly` and CI `FUZZ_NIGHTLY`.
The shell already has `IN_NIX_SHELL=impure`; do not nest `nix develop`.

`cargo +nightly metadata --locked --format-version 1 --manifest-path fuzz/Cargo.toml` exits 101:

```text
error: cannot update the lock file /home/shared/rust-camel-worktrees/fuzz-lock-refresh/fuzz/Cargo.lock because --locked was passed to prevent this
help: to generate the lock file without accessing the network, remove the --locked flag and use --offline instead.
```

`cargo audit --file fuzz/Cargo.lock` exits 1. Exact advisory fields:

```text
Crate:     serde_json
Version:   1.0.151
ID:        RUSTSEC-2026-0659
Solution:  Upgrade to >=1.0.156
Crate:     serde_json
Version:   1.0.151
ID:        RUSTSEC-2026-0649
Solution:  Upgrade to >=1.0.157
Crate:     serde_json
Version:   1.0.151
ID:        RUSTSEC-2026-0650
Solution:  Upgrade to >=1.0.157
Crate:     url
Version:   2.5.8
ID:        RUSTSEC-2026-0592
Solution:  Upgrade to >=2.5.9
error: 4 vulnerabilities found!
warning: 8 allowed warnings found
```

Root `cargo metadata --locked --format-version 1` exits 0. Root `cargo audit` exits 0 with 11 allowed warnings. These probes ran from the feature worktree. Free space before work: 72 GiB; maintain the 15 GiB floor.

## Verification

Run `cargo +nightly check --locked --manifest-path fuzz/Cargo.toml --bins` and attempt `cargo +nightly fuzz check` if available. Record the fuzz-lock SHA-256 before and after compilation; neither command may change the reviewed lock. Then repeat fuzz/root locked metadata and audits on the final lock. Record full vulnerability and warning counts. A build limitation must name the exact failing command and error, not imply success.

For a lock-only diff, run `cargo fmt --check --all` explicitly as ordered, and run `GATES_ONLY="fmt check lint-gates-lanes lanes" bash scripts/gates-local.sh`. This selects formatting, the non-Rust lane harness, and touched-component detection. Enumerate every remaining cargo/Rust gate from AGENTS.md plus conductor build/test additions as `N/A — no Rust changed`; exclude lint-commits as required. Mark doc-guide-test N/A because no docs changed. Report this selected sweep honestly, not as a full unfiltered run.

If `fuzz/Cargo.toml` changes, the no-Rust exemption no longer applies. Run every registry gate individually except lint-commits, plus conductor build/test additions; run doc-guide-test only if docs changed. Run `GATES_SKIP="lint-commits doc-guide-test" bash scripts/gates-local.sh` with no GATES_ONLY filter. Require applicable gates to pass or stop with evidence.

Run OpenSpec validation. Inspect final package/version deltas, added/removed line counts, and unchanged root-lock hash. Use `CARGO_TARGET_DIR=/home/shared/tmp/fuzz-lock-refresh/target` and `TMPDIR=/home/shared/tmp`; remove mission target directories at park.

## Affected crates

- `camel-fuzz`: resolved dependencies only.
- Current path dependency packages: lock metadata reconciliation only.

## Architecture boundaries

No Runtime, DSL, Component, Service, Language, or Function contract changes. The Context Map identifies ADR-0107's isolated verification strategy; this change preserves that isolation and introduces no dependency into the production workspace. No delta spec applies.

## Alternatives considered

- Full lock regeneration: rejected because unrelated version churn obscures the security fix.
- Root-lock replacement: rejected because the fuzz workspace has a distinct graph.
- Audit ignores or toolchain changes: prohibited and unnecessary unless probes prove otherwise; stop rather than expand scope.
