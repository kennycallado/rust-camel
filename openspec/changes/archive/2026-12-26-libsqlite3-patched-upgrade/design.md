# Design: libsqlite3-patched-upgrade

## Approach

Two file edits, no code: run `cargo update -p libsqlite3-sys` in the worktree (writes `Cargo.lock`), then remove the RUSTSEC-2026-0459 entry from `.cargo/audit.toml` (comment block + the `"RUSTSEC-2026-0459"` token in `ignore`) provisionally, to run `cargo audit`. Verify with `cargo metadata --locked`, `cargo audit`, and the SQL lanes. Scope rules: the lock diff must be exactly one package entry (`libsqlite3-sys`, only `version` and `checksum` changed) — any expansion stops the change for reporting; if the upgrade cannot land, the original audit block and ignore token are retained unchanged; a test requiring a `Cargo.toml` or source edit stops and reports before widening scope.

## Probe evidence (recorded 2026-12-26, worktree at main 1b2cda201)

- Reverse dependency tree — `cargo tree -i libsqlite3-sys@0.30.1 --workspace`: single entry path `camel-component-sql → sqlx 0.9.1 → sqlx-sqlite 0.9.1 → libsqlite3-sys 0.30.1`; all other consumers reach it through `camel-component-sql` (dev-dependencies and examples). No second independent path exists, so no manifest change is needed anywhere.
- Range check — `sqlx-sqlite 0.9.1` (locked) declares `libsqlite3-sys >=0.30.1, <0.41.0`; patched releases are `>=0.39.0`, so the range covers the fix without any manifest edit. The existing audit rationale itself records this range, the patched minimum, and the 0.40.0 resolution (`.cargo/audit.toml` RUSTSEC-2026-0459 entry, verified during rc-z4286); the stale state is the lock pin and the exception, not the rationale.
- Resolution — `cargo update -p libsqlite3-sys --dry-run`: `Locking 1 package to highest compatible version; Updating libsqlite3-sys v0.30.1 -> v0.40.0`. Exactly one package moves; no unrelated transitive bumps are expected. `git diff Cargo.lock` is audited after the real update against the acceptance rule (one entry, version + checksum only); any extra change stops the change for reporting.
- MUSL — the nix-provided toolchain sysroot (`rustc --print sysroot`) contains `x86_64-unknown-linux-gnu` and `wasm32-wasip2` only; `x86_64-unknown-linux-musl` std is absent (`NO-MUSL-STD`). The MUSL build is `integration-deferred-to-CI`, naming the release-matrix musl leg. No fake pass is recorded.
- SQL lanes — `cargo test -p camel-component-sql` is mission-required and runs locally in this mission. `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` is both mission-required and the AGENTS.md `## COMPONENT LANES` local row triggered by `camel-component-sql`; it runs locally too. Docker SQL suites (`camel-test --features integration-tests --test sql_transacted_test`, `camel-cli ... --features integration-sql,itest-e2e --test test_scenario_cli_e2e`) are CI-owned: `integration-deferred-to-CI`, named but not claimed as local passes.
- Disk — 114 G free on `/home/shared` at mission start (floor 15 G); `CARGO_TARGET_DIR=/home/shared/tmp/libsqlite3-sys-upgrade/target`.

## Affected crates

- No crate source changes. `camel-component-sql` is the only runtime consumer of `libsqlite3-sys` (via sqlx); its lane tests are the verification surface. `camel-component-sql` stays untouched unless a test genuinely fails on the new bundled SQLite version — reported before any edit (mission constraint).

## Architecture boundaries

No boundary is touched. This change moves one dependency version inside the SQL component's driver and deletes one audit exception. No new port, no API change, no config schema change, no route semantics change. The exchange-data trust boundary (ADR-0032, CONTEXT-MAP.md) is unaffected: the advisory's precondition (a mixed-trust writer planting a `-wal` beside an operator-owned database file) stays dominated by operator trust, exactly as the rationale records. `libsqlite3-sys` remains bundled through sqlx's `sqlite` feature; the `sqlite-unbundled` alternative stays with bd rc-xobmp.

## Alternatives considered

- Switch `camel-component-sql` to `sqlite-unbundled` against a system SQLite ≥ 3.54.0: rejected here — tracked separately in bd rc-xobmp; adds buildtime bindgen and a system-library coupling, a different change.
- Keep the ignore and only refresh its rationale: rejected — the upgrade path exists and resolves cleanly; keeping the ignore would leave a false statement in the audit file.
- Edit the other three advisories' rationales while in the file: rejected — out of scope; their removal conditions are separate bd tickets.
