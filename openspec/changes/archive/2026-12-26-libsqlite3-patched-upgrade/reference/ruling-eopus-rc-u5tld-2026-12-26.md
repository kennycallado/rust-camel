# e_opus ruling — rc-u5tld (Mission 833 scope-stop) — 2026-12-26

Session `ses_d4e909065ffeX7kzYejUCkd4C3` (delegated owner authority).

## VERDICT: Option A′ (narrowed A)

Accept exactly the 9-line lock diff that was observed. Do not hand-edit `Cargo.lock`
and do not defer.

Why: e_opus ran `cargo update -p libsqlite3-sys --precise 0.30.1` in the mission
worktree; it re-locks the version already in the lock and still produces the same
two getrandom edge flips (`ahash` gains `getrandom 0.3.4`; `tempfile` goes
`getrandom 0.4.4 -> 0.3.4`). The ripple is a fixed-point drift already in main's
`Cargo.lock`: any `--precise` re-resolution hits it. `cargo update -p vcpkg`
produced no change. B is wrong (waits on an upstream change that is not the cause).
C is unnecessary: cargo produces the bytes deterministically. Pinning tempfile or
ahash would add manifest changes for no benefit.

## Authorization wording for the new mission order

> Owner ruling 2026-12-26 (rc-u5tld): The getrandom edge re-resolution (ahash
> `+ "getrandom 0.3.4"`; tempfile `getrandom 0.4.4 → 0.3.4`) is pre-existing lock
> drift, proven independent of the target version by the `--precise 0.30.1` no-op
> probe. Task 1.1's byte-exact rule is amended: the allowed `Cargo.lock` diff is
> EXACTLY (a) libsqlite3-sys version 0.30.1→0.40.0 plus its checksum, (b) the
> ahash edge addition, (c) the tempfile edge swap. Any other byte (new package,
> version change, other edge) → stop as before. The lock must come only from
> `cargo update -p libsqlite3-sys`; hand-editing stays forbidden. No manifest or
> source changes.

- **Branch and worktree:** reuse `feature/libsqlite3-sys-upgrade` and its
  worktree. Rebase onto the current main first, then re-run the probe. If the diff
  differs from the allowed set on the new base, stop.
- **Docs:** commit the ruling in the same commit as the openspec amendment. Add an
  amendment note to the proposal's risk budget and to `tasks.md` Task 1.1 step 4,
  citing this ruling and the probe evidence.
- **Bless cap:** a fresh spec bless is waived, because owner authority replaces it
  for this scope amendment. The plan-bless cap is raised by exactly **2
  dispatches**: 1 re-bless of the amended Task 1.1 plus 1 retry. If a 3rd dispatch
  is needed, park again. No other plan edits are allowed under this exception.
- **Drop the ignore:** remove the RUSTSEC-2026-0459 entry and its rationale from
  `.cargo/audit.toml` in the same change, and only once `cargo audit` is clean
  without it.

## Ticket note

Add to rc-u5tld: "Unblocked by owner ruling 2026-12-26: getrandom edge ripple is
pre-existing lock drift (reproduced by `--precise 0.30.1` no-op); scope amended to
the 3-hunk allowlist."

## Verification conditions before landing

- `cargo metadata --locked` exits 0. The lock diff matches the 3-hunk allowlist
  exactly; attach the diff to the report.
- `cargo audit` exits 0 with the RUSTSEC-2026-0459 ignore removed, and no new
  advisories appear.
- `cargo tree -i getrandom@0.4.4 --workspace` and `cargo tree -i getrandom@0.3.4
  --workspace` are recorded in the report. tempfile and ahash must resolve inside
  their declared semver ranges; cargo guarantees this, but the report must still
  show it.
- Run the SQL lanes locally:
  - `cargo test -p camel-component-sql`
  - `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`
  - `cargo clippy -p camel-component-sql --all-targets -- -D warnings`
- `bash scripts/gates-local.sh` exits 0. Set `GATES_REQUIRE_INFRA=1` only if Docker
  is available.
- CI-owned before merge, and the park report must say they are pending:
  - the `x86_64-unknown-linux-musl` release-matrix leg (bundled SQLite cc build)
  - `sql_transacted_test`
  - camel-cli `integration-sql,itest-e2e`
- Use `chore(deps)` / `fix(deps)` commit subjects ending with `Bd: rc-u5tld`.
  Commit locally only; do not push.
