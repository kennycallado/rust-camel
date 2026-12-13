# Proposal: mcp-tmpdir-backslash

## Why

The mission-mandated `TMPDIR=/home/shared/tmp` sits on an ntfs3 mount with
`windows_names`, which rejects literal backslashes in filenames
(`touch '/home/shared/tmp/back\slash'` → EINVAL). One
`camel-component-mcp` test fixture writes such a name, so the crate's lane
fails on that host while passing with `TMPDIR=/tmp`. This bit mission 717's
suite run and mission 698's `gates-local` sweep
(bd: `rc-bk0xb`; duplicate filing: `rc-jz6a8`). The defect is a host
property, not a camel bug — but a test suite that cannot run under the
mandated TMPDIR blocks the lane for every mission on this machine.

## What Changes

- The test `skill_file_is_served_through_resources_read`
  (`crates/components/camel-component-mcp/tests/skills_extension_test.rs`)
  deliberately covers a backslash filename: it proves a manifest URI
  containing `%5C` (percent-encoded backslash) is served from the catalog
  rather than rejected by `skill_uri_escapes`. The coverage is NOT
  incidental, so the fix follows the split shape:
  - the main test keeps only names valid on every filesystem the lane runs
    on (its proof — a skill file is served through `resources/read` with
    manifest round-trip — is unchanged);
  - the backslash `%5C` round-trip moves to a separate, explicitly-named
    test that detects filesystem hostility by attempting a probe file with
    a backslash name and, when the write is rejected, skips with a printed
    reason (no hardcoded path sniffing).
- Crate-wide sweep for other `windows_names`-hostile fixture names
  (backslash, `:`, `*`, `?`, `"`, `<`, `>`, `|`, DOS-reserved names):
  the backslash fixture is the only offender.
- No production code changes; `AGENTS.md` lane rows gain nothing.

Explicitly excluded: weakening the served-through-`resources/read`
assertion; changing production URI handling; touching `.opencode/*`,
`.github/*`, `flake.nix`, ADRs.

## Acceptance criteria

- `cargo test -p camel-component-mcp` passes with
  `TMPDIR=/home/shared/tmp` (exit 0) and with `TMPDIR=/tmp` (exit 0).
- The served-through-`resources/read` proof and the manifest round-trip
  are as strong as before; the `%5C` coverage survives on filesystems
  that accept the name (full assertion set: successful `resources/read`,
  `ttl_ms == Some(0)`, `CacheScope::Private`, `text/markdown`,
  on-disk byte equality — including the manifest-advertised `%5C`
  spelling), and prints its skip reason where they do not. The skip
  behavior is verified with `--show-output`: skip reason printed under
  `TMPDIR=/home/shared/tmp`, no skip under `TMPDIR=/tmp`. The probe
  distinguishes test bugs from hostile filesystems: `NotFound` panics
  (fixture tree is built first), any other write error skips with the
  printed reason.
- `openspec validate mcp-tmpdir-backslash --type change` passes
  (`skip_specs: true` — test-fixture-only change).
- Clippy `-D warnings`, `cargo fmt --check --all`, and the named
  `cargo xtask` lints pass.

## Risk budget

Low: one test file, fixture names only. Acceptable risk: the `%5C` test
skips on backslash-hostile hosts (coverage is conditional, printed).
Out of bounds: production code, spec canon, lane-table changes.
