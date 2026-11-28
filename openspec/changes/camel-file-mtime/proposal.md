# Proposal: camel-file-mtime

## Why

`filetime 0.2.30` marks `set_file_mtime` deprecated when compiled on rustc >= 1.99
(the crate's build script enables the `rust_199` cfg), and this workspace's clippy
registry runs `-D warnings` on rustc 1.99.1. The 2026-11-27 dependency batch
(bd rc-gnzlt) therefore held `filetime` at 0.2.29. Before that bump can land, the
workspace must stop calling the deprecated function. Reproduction (probe crate,
rustc 1.99.1, filetime 0.2.30):

```
warning: use of deprecated function `filetime::set_file_mtime`: use `std::fs::set_times` with `FileTimes::set_modified` instead
```

All three `filetime` call sites in `crates/` are test code that backdates a file's
mtime to drive mtime-based GC: two in `camel-component-file`'s atomic-write test
module, one in `camel-core`'s disk-offload sweeper tests. Production code only
*reads* mtime (temp-file staleness sweeps). The std replacement `std::fs::File::set_times`
(stable since 1.75) takes an open handle instead of a path; a probe (recorded in
design.md) proves the two APIs behave identically on Linux for every case the
call sites can reach.

## What Changes

- Replace all `filetime::set_file_mtime` calls in `crates/` with
  `std::fs::File::set_times` + `FileTimes::set_modified` (no `#[allow(deprecated)]`).
- Remove the `filetime` dependency from `camel-component-file`, `camel-core`, and
  the workspace manifest. The lock keeps `filetime` only as a transitive dep of
  `tar`; bump it to 0.2.30 (lock-only, separate commit) to unblock rc-gnzlt's held bump.
- Codify the mtime contract the sweeps depend on as a new capability spec
  (`camel-file-mtime`): mtime-by-age GC for temp files, ownership requirement for
  setting mtime, and probe-backed API equivalence.
- Add the missing `camel-component-file` component lane row (the crate has a
  `tests/` integration surface but no lane entry).

Out of scope: any change to sweep behavior, `scripts/xtask/**` (the
deprecation ratchet is untouched), `tar`, and any other dependency.

## Acceptance criteria

- No `filetime::` call remains in `crates/` (grep); `lint-no-deprecated` stays green.
- The four prescribed tests pass: `mtime_is_set_via_std_file_times`,
  `mtime_update_works_on_a_read_only_owned_file_or_reports_the_permission_error`,
  `cache_freshness_uses_the_documented_mtime_contract`,
  `atomic_write_durable_still_persists_content_after_the_migration`.
- Existing sweep tests keep passing unchanged in behavior (mtime backdating still
  drives both GC sweeps).
- `cargo metadata --locked` exits 0 after the lock bump to filetime 0.2.30.

## Risk budget

Low. Test-only call-site migration; behavior-preserving per the recorded probe.
Out of bounds: `#[allow(deprecated)]` anywhere, sweeping changes to file semantics,
new dependencies.

Affected crates: `camel-component-file`, `camel-core` (tests only), workspace
`Cargo.toml`/`Cargo.lock`. bd: rc-5jzr7 (prereq of rc-gnzlt).
