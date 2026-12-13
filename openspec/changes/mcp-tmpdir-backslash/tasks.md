# Tasks: mcp-tmpdir-backslash

Single-phase, single-file change. The fixture split is atomic (removing
the `%5C` coverage from the main test and restoring it in the dedicated
test land together — no intermediate state where the coverage is gone).

## camel-component-mcp

### Task 1.1: Split the backslash fixture into a probe-guarded dedicated test

**Files:**
- `crates/components/camel-component-mcp/tests/skills_extension_test.rs` (modified)

**Steps:**
1. In `skill_file_is_served_through_resources_read` (~line 734): delete the
   `#[cfg(unix)]` fixture write of `code-review/references/weird\..\name.md`
   (the `std::fs::write` block ending `.expect("write backslash fixture")`,
   (~lines 744–755) and the matching `#[cfg(unix)] expected.push` block
   (~lines 772–780). Replace them with a short comment: the `%5C`
   manifest round-trip coverage lives in
   `backslash_manifest_uri_round_trips_when_filesystem_accepts` (same
   file), because the backslash file name is rejected by `windows_names`
   filesystems (ntfs3 mounts answer EINVAL on open).
2. Keep everything else in the main test unchanged: fixtures
   `SKILL.md`, `checklist.md`, `my notes.md`; the expected list (now an
   immutable three-entry binding — drop the `mut` the removed
   `expected.push` leaves behind); the
   read loop asserting `ttl_ms == Some(0)`, `cache_scope ==
   Some(CacheScope::Private)`, `TextResourceContents` with mime
   `text/markdown`, and on-disk byte equality; and the manifest-to-read
   round trip (`skills/list` → every advertised URI read and
   byte-compared, count equality).
3. Add a new `#[cfg(unix)] #[tokio::test]` async fn
   `backslash_manifest_uri_round_trips_when_filesystem_accepts`
   immediately after `skill_file_is_served_through_resources_read`
   (that fn ends at line 859; related coverage stays adjacent):
   a. `let root = TempDir::new("backslash-roundtrip");` then
      `write_code_review_fixture(root.path())` FIRST — it creates
      `code-review/` and `code-review/references/` (via `create_dir_all`
      inside `write_skill`); `std::fs::write` does not create parents.
   b. THEN attempt the backslash fixture write (the probe IS the fixture
      write, so no extra file pollutes the scanned catalog):
      `std::fs::write(root.path().join("code-review/references/weird\\..\\name.md"), "weird\n")`.
      With the parent directory present, this write fails with EINVAL on
      the hostile mount (the observed result on ntfs3 `windows_names`;
      other filesystems accept it). Error discrimination: `ErrorKind::NotFound`
      must NOT trigger the skip — if
      `error.kind() == std::io::ErrorKind::NotFound`, panic with a message
      saying the fixture directory is missing, which is a test bug, not a
      hostile filesystem). On any other `Err(error)`: `eprintln!` a skip
      reason naming the probe failure and the errno (e.g. "skipping:
      filesystem rejects backslash file names, probe write failed:
      {error} — %5C manifest round-trip coverage needs a filesystem that
      accepts the name") and `return`. No `.expect()` on this write; no
      path/TMPDIR sniffing. The catalog is scanned at `spawn_with_root`,
      after all writes complete, so the backslash fixture written here is
      simply part of the catalog when the filesystem accepted it.
   c. On probe success: spawn the server with
      `spawn_with_root(&next_bind(), Some(root.path()))`, connect with
      `common::raw_rmcp_client(addr).await` — same helpers the main test
      uses.
   d. Read the hardcoded `skill://code-review/references/weird%5C..%5Cname.md`
      via `read_resource` and assert the full set: `ttl_ms == Some(0)`,
      `cache_scope == Some(CacheScope::Private)`, `TextResourceContents`
      with `mime_type == Some("text/markdown")`, text equals the on-disk
      bytes of `code-review/references/weird\..\name.md`.
   e. `list_skills(None)`; assert the manifest advertises exactly the
      three fixture files (`SKILL.md`, `checklist.md`, the backslash
      file with URI `skill://code-review/references/weird%5C..%5Cname.md`);
      find the advertised backslash entry and read ITS returned URI
      spelling via `read_resource`, asserting the same full set
      (ttl, private scope, markdown mime, byte equality) — the manifest
      round trip, not just the hardcoded literal.
4. Run `cargo fmt --check --all` and
   `cargo clippy -p camel-component-mcp --all-targets -- -D warnings`;
   fix any issue.
5. Run the mission lints and validate: `cargo xtask lint-test-sleep`,
   `cargo xtask lint-unwrap`, `cargo xtask lint-context-citations`,
   `openspec validate mcp-tmpdir-backslash --type change` — all exit 0.

**Tests:** (executable spec — name, arrange, act, assert)
- `skill_file_is_served_through_resources_read` (existing, modified): setup
  temp root + `write_code_review_fixture` + `my notes.md`, no backslash
  fixture → spawn server, read each advertised URI, walk manifest →
  passes under BOTH `TMPDIR=/home/shared/tmp` and `TMPDIR=/tmp`; exit 0.
- `backslash_manifest_uri_round_trips_when_filesystem_accepts` (new): setup
  temp root + `write_code_review_fixture` FIRST (creates
  `code-review/references/`) + probe write of the backslash fixture → on
  `ErrorKind::NotFound` panic (missing fixture dir is a test bug, never a
  hostile filesystem); on any other probe failure print reason and
  return; on success spawn server, read hardcoded and manifest-advertised
  `%5C` URIs → under `TMPDIR=/home/shared/tmp` the test PASSES with the
  skip reason visible in output; under `TMPDIR=/tmp` it PASSES with no
  skip line and all assertions executed.
- Command: `TMPDIR=/home/shared/tmp cargo test -p camel-component-mcp --test skills_extension_test -- --show-output` (expect exit 0, skip reason printed for the new test).
- Command: `TMPDIR=/tmp cargo test -p camel-component-mcp --test skills_extension_test -- --show-output` (expect exit 0, no skip line).

**Acceptance:**
- `cargo test -p camel-component-mcp` exits 0 with `TMPDIR=/home/shared/tmp` (the point of the change).
- `cargo test -p camel-component-mcp` exits 0 with `TMPDIR=/tmp`.
- `--show-output` proves both branches: skip reason printed under the hostile TMPDIR, absent under `/tmp`.
- The main test still asserts serving, ttl, scope, mime, byte equality, and the manifest round trip (assertions preserved, only the name moved).
- `cargo clippy -p camel-component-mcp --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-unwrap`,
  `cargo xtask lint-context-citations` each exit 0.
- `openspec validate mcp-tmpdir-backslash --type change` exits 0.
- No `src/` or `Cargo.toml` change (`git diff --stat` touches only the test file).

- [x] 1.1
