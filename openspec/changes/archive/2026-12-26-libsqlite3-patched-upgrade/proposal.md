# Proposal: libsqlite3-patched-upgrade

## Why

RUSTSEC-2026-0459 (`libsqlite3-sys` 0.30.1, bundled C SQLite CVE-2026-119375, uninitialized WAL page cache, CVSS 6.8) is ignored in `.cargo/audit.toml`. The rationale already records the upgrade path: `sqlx-sqlite 0.9.1` is locked, declares `libsqlite3-sys >=0.30.1, <0.41.0`, the advisory is patched in `>=0.39.0`, and `cargo update -p libsqlite3-sys --dry-run` resolves 0.40.0 changing exactly one package. The stale state is the lock pin (0.30.1) and the exception itself — an obsolete ignore that exists only because the lock was never bumped.

Removing the ignore clears a CVSS 6.8 advisory the workspace can patch with a one-command lock update.

## What Changes

- `Cargo.lock`: bump `libsqlite3-sys` 0.30.1 → 0.40.0 with `cargo update -p libsqlite3-sys`.
- `.cargo/audit.toml`: remove the RUSTSEC-2026-0459 comment block and its `"RUSTSEC-2026-0459"` string from the `ignore` list. Keep the RUSTSEC-2023-0071, RUSTSEC-2026-0387, and RUSTSEC-2026-0620 entries and their rationales byte-identical.
- Explicitly excluded: no `Cargo.toml` changes (the range already permits the target through sqlx-sqlite), no crate source changes, no change to Camel's specified API, configuration, or route semantics (the bundled SQLite security fix is intentional), no other crates. `libsqlite3-sys` stays bundled (the `sqlite` feature) as today.

## Acceptance criteria

- `cargo metadata --locked` exits 0 and the lock resolves `libsqlite3-sys` 0.40.0.
- `git diff Cargo.lock` touches exactly one package entry: `libsqlite3-sys`, changed only in `version` and `checksum`. If the diff expands beyond that, stop and report before widening scope.
- `cargo audit` exits 0 with no RUSTSEC-2026-0459 ignore present. The entry is removed provisionally to run `cargo audit`; if the upgrade cannot land, the original audit block and ignore token are retained unchanged.
- If any SQL test requires a `Cargo.toml` or source edit, stop and report before widening scope (mission constraint: `camel-component-sql` only when genuinely required).
- `cargo test -p camel-component-sql` passes.
- `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` passes.
- The x86_64-unknown-linux-musl build is recorded `integration-deferred-to-CI` (target std absent locally); Docker SQL lanes are recorded `integration-deferred-to-CI`. Neither is claimed as a local pass.

## Risk budget

- Acceptable: only `version` and `checksum` may change in the single `libsqlite3-sys` entry, targeting 0.40.0 (dry-run confirms 1 package). A dependency-list change must stop the work, not pass the risk budget. Rationale edits confined to the 0459 entry.
- AMENDMENT (owner ruling 2026-12-26, e_opus delegated owner authority — `reference/ruling-eopus-rc-u5tld-2026-12-26.md` in this change dir): the original stop rule fired on the real update. Probes proved the two getrandom edge flips are pre-existing lock drift, independent of the target version: `cargo update -p libsqlite3-sys --precise 0.30.1` (no-op re-lock) reproduces both flips; `--precise 0.39.0` and 0.40.0 produce identical ripples. The allowed `Cargo.lock` diff is EXACTLY (a) libsqlite3-sys 0.30.1→0.40.0 plus its checksum, (b) the ahash edge addition `getrandom 0.3.4`, (c) the tempfile edge swap `getrandom 0.4.4`→`0.3.4`. Any other byte (new package, version change, other edge) still stops the work. The lock comes only from `cargo update -p libsqlite3-sys`; hand-editing stays forbidden; no manifest or source changes. Fresh spec bless waived by owner authority for this scope amendment.
- Out of bounds: touching the other three advisories or their rationales, moving to `sqlite-unbundled` (tracked in bd rc-xobmp), Docker-dependent verification claims, edits to docs, CI, flakes, or ADRs.
