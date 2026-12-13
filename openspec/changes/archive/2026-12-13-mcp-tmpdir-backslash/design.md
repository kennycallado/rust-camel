# Design: mcp-tmpdir-backslash

## Approach

The failing test is `skill_file_is_served_through_resources_read`
(`crates/components/camel-component-mcp/tests/skills_extension_test.rs:734`).
Reading what it asserts shows the backslash name is **deliberate
coverage**, not incidental: the fixture `weird\..\name.md` exists to prove
that a manifest URI percent-encoding backslashes as `%5C`
(`skill://code-review/references/weird%5C..%5Cname.md`) is served from the
catalog instead of being rejected by `skill_uri_escapes` (which only
guards non-manifest URIs). Deleting the name would silently drop real
coverage, so the design splits the test:

1. **Main test** (`skill_file_is_served_through_resources_read`): keeps
   `SKILL.md`, `checklist.md`, and `my notes.md` (space — valid
   everywhere the lane runs). It retains the full proof: files served
   through `resources/read` with `ttlMs 0`, `CacheScope::Private`,
   on-disk byte equality, and the manifest-to-read round trip. The
   backslash fixture and its expected entry are removed from it (the
   advertised-list literal becomes an immutable three-entry array), with
   a comment pointing at the dedicated test.
2. **New dedicated test** (`backslash_manifest_uri_round_trips_when_filesystem_accepts`,
   `#[cfg(unix)]`): reproduces the `%5C` coverage in isolation.
   Portability detection follows the order's requirement — the test
   builds the fixture tree first (`write_code_review_fixture`, which
   creates `code-review/references/`), then attempts the **probe write**
   of the backslash-named file (the probe IS the fixture write, so no
   extra file pollutes the scanned catalog). A `std::io::ErrorKind::NotFound`
   error panics — a missing fixture directory is a test bug, never a
   hostile filesystem; any other write error prints the skip reason
   (`eprintln!`) and returns (soft skip). No path sniffing, no hardcoded
   TMPDIR check. When the probe succeeds, the test carries the FULL
   assertion set the removed block exercised — nothing is dropped:
   - the file is advertised by `skills/list` with the `%5C`-encoded URI,
     and the advertised spelling itself is read back (manifest round
     trip), not only the hardcoded literal;
   - `resources/read` of the `%5C` URI succeeds with `ttl_ms == Some(0)`
     and `cache_scope == Some(CacheScope::Private)`;
   - the returned content is `TextResourceContents` with mime
     `text/markdown`;
   - the returned text equals the on-disk bytes (UTF-8), for both the
     hardcoded and the manifest-advertised `%5C` URIs.

## Affected crates

- `camel-component-mcp`: `tests/skills_extension_test.rs` only (fixture
  names + one new test). No `src/` change, no `Cargo.toml` change.

## Architecture boundaries

Test-only change inside one component crate; the Runtime / DSL /
Components / Services / Languages / Functions split is untouched.
Production URI semantics (percent-encoded manifest segments served from
the catalog, `openspec/specs/mcp-component/spec.md` ~L1227–1308) are
unchanged, hence `skip_specs: true`.

## Sweep result (windows_names-hostile fixtures, whole crate)

Searched all `crates/components/camel-component-mcp/**` (src + tests +
fixtures) for `\`, `:`, `*`, `?`, `"`, `<`, `>`, `|` inside path-join
literals and for DOS-reserved names (CON/PRN/AUX/NUL/COM1-9/LPT1-9):

- `tests/skills_extension_test.rs:752,779` — the fixture this change
  fixes. FIXED by the split above.
- `src/adapter/server.rs:911` — production code splitting URIs on
  `/` and `\` (no filesystem path involved). Not a fixture; unchanged.
- All other `.join(` hits are string joins (`join(", ")`) or safe names
  (`SKILL.md`, `my notes.md`, `outside.txt`, `leak.md`,
  `does-not-exist`, `not-a-directory`). None hostile.

Lane note: `AGENTS.md ## COMPONENT LANES` gains no row — after the fix
the crate's tests run clean under any TMPDIR whose filesystem accepts
ordinary names; the one conditional test self-skips with a printed
reason rather than imposing an environment requirement.

## Phases (optional)

Omitted — single-phase, single-file change.
