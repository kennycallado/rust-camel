# Tasks: validator-schema-refusals

## camel-component-validator

### Task 1.1: Refuse separators in `normalize_virtual` and cover with table rows

**Files:**
- `crates/components/camel-validator/src/schema_set.rs` (modified)

**Steps:**
1. In `fn normalize_virtual` (schema_set.rs ~:591), insert immediately after
   the `raw.is_empty()` check and BEFORE the `raw.starts_with('/')` check
   (mirrors the Java order empty → backslash → absolute):
   ```rust
   if raw.contains(['\\', '?', '#']) {
       return Err(ValidatorError::endpoint(format!(
           "schema path '{raw}' contains a refused separator (backslash, '?', '#') and is refused"
       )));
   }
   ```
   If `raw.contains(['\\', '?', '#'])` does not compile (`[char; N]` needs
   Rust ≥ 1.71), use `raw.chars().any(|c| matches!(c, '\\' | '?' | '#'))`.
2. Update the `normalize_virtual` doc comment: state that `\`, `?`, `#` are
   refused anywhere in the received input — the literal root basename, or an
   alias value / resolved import target after its single percent-decode —
   a deliberate fail-closed superset of the bridge (Java re-checks only `\`
   post-decode).
3. Extend the `traversal_outside_root_is_rejected` table (~:1414) with rows
   (location strings are pure XML data; no separator-named files are created,
   so no `cfg` gate is needed — the refusal fires in `resolve_ref` /
   `normalize_aliases` before any filesystem access):
   - `("backslash location", false, "a\\b.xsd", None)`
   - `("query location", false, "weird?.xsd", None)`
   - `("hash location", false, "c#d.xsd", None)`
   - `("backslash from nested", true, "a\\b.xsd", None)`
   - `("query from nested", true, "weird?.xsd", None)`
   - `("hash from nested", true, "c#d.xsd", None)`
   - `("alias backslash", false, "child.xsd", Some("a\\b.xsd"))`
   - `("alias query", false, "child.xsd", Some("weird?.xsd"))`
   - `("alias hash", false, "child.xsd", Some("c#d.xsd"))`
   and add a per-row `expected: &str` fragment column driving the assertion
   (the current rows' refusals come from TWO different sites, so one shared
   fragment would be wrong):
   - `"escapes the schema root"` for `dotdot`, `nested dotdot`,
     `alias escape` (refused in `normalize_virtual`/`normalize_aliases`);
   - `"absolute filesystem path"` for `absolute from root`,
     `encoded absolute from root`, `absolute from nested`,
     `encoded absolute from nested` (refused in `resolve_ref` at
     schema_set.rs ~:571-576, `normalize_virtual` is never reached);
   - `"refused separator"` for the nine new rows;
   and change the per-row assertion from `!err.to_string().is_empty()` to
   `err.to_string().contains(expected)`.
4. Add `#[cfg(unix)] #[test] fn separator_root_filename_is_refused`: table
   over root filenames `["a\\b.xsd", "weird?.xsd", "c#d.xsd"]`; for each,
   `tempfile::tempdir()` and call
   `discover_schema_set(&tmp.path().join(name), &empty_aliases())` WITHOUT
   writing any file (the refusal fires at the root-basename
   `normalize_virtual`, schema_set.rs ~:229, before any filesystem access —
   the fixture write would break on NTFS-backed TMPDIR hosts and adds no
   provenance since only `normalize_virtual` emits the message); expect an
   error whose message contains `"refused separator"`. Keep `#[cfg(unix)]`
   (on Windows the `join` splits the component).
5. Reverse the two encoded-filename tests (~:924-935): rename
   `encoded_fragment_filename_is_discovered_once` →
   `encoded_fragment_filename_is_refused` and
   `encoded_query_filename_is_discovered_once` →
   `encoded_query_filename_is_refused`; replace the helper
   `assert_encoded_filename_discovered_once` with
   `assert_encoded_filename_is_refused(reference, child_name)` that keeps the
   same fixture writes (root importing `nested/<reference>`, the literal
   `nested/<child_name>` file, `nested/grandchild.xsd`, `grandchild.xsd`, and
   the `CAMEL_TEST_SCHEMA_FIXTURE_DIR` portability fallback) but now asserts
   `discover_schema_set_with(...)` returns an error whose message contains
   `"refused separator"` (decode of `%23`/`%3F` produces `#`/`?`; the literal
   files exist, proving the refusal is the separator policy and not a missing
   file). Keep `#[cfg(unix)]` on both tests and the helper.
6. Add a direct unit table test `normalize_virtual_separator_refusals` (add
   `normalize_virtual` to the `use super::{...}` import list of `mod tests`):
   - refused rows `"a\\b.xsd"`, `"weird?.xsd"`, `"c#d.xsd"`,
     `"a/b\\c.xsd"`, `"a?b/c#d.xsd"` → each error message contains
     `"refused separator"`;
   - kept-green rows: `normalize_virtual("a/b.xsd")` → `Ok("a/b.xsd")`,
     `normalize_virtual("a/../b.xsd")` → `Ok("b.xsd")`,
     `normalize_virtual("./a/./b.xsd")` → `Ok("a/b.xsd")`;
   - pre-existing refusals stay: `""` → contains `"schema path is empty"`,
     `"/a.xsd"` → contains `"is absolute"`, `"../a.xsd"` → contains
     `"escapes the schema root"`.
7. Add `#[test] fn alias_key_with_separators_is_accepted`: insert
   `aliases.insert("http://example.com/p.xsd#frag".to_string(),
   "root.xsd".to_string())` (absolute-URI KEY containing `#`, separator-free
   VALUE), fixture = plain `root.xsd` + `xsd_with_refs("xs", &[])`;
   `discover_schema_set` must SUCCEED and retain the key verbatim in
   `set.aliases` (alias keys are validated as absolute URIs and never pass
   through `normalize_virtual` — pins the blessed spec's non-refusal
   boundary against future over-refusal). No `cfg` gate needed.

**Tests:** (executable spec)
- `traversal_outside_root_is_rejected`: existing 7 rows + 9 new rows; each
  row's error must contain its `expected` fragment → command
  `cargo test -p camel-component-validator --lib traversal_outside_root_is_rejected`,
  expected PASS after step 1 (new rows FAIL before: they currently resolve).
- `separator_root_filename_is_refused`: literal separator root filenames are
  refused with `"refused separator"` → command
  `cargo test -p camel-component-validator --lib separator_root_filename_is_refused`,
  expected FAIL before step 1 (discovery succeeds today), PASS after.
- `encoded_fragment_filename_is_refused` /
  `encoded_query_filename_is_refused`: encoded-delimiter imports are refused
  despite the literal files existing → command
  `cargo test -p camel-component-validator --lib encoded_`,
  expected PASS after step 5 (their pre-reversal forms FAIL after step 1 —
  that failure is the signal the arm works).
- `normalize_virtual_separator_refusals`: direct table → command
  `cargo test -p camel-component-validator --lib normalize_virtual_separator_refusals`,
  expected FAIL before step 1, PASS after.
- `alias_key_with_separators_is_accepted`: separator-bearing alias KEY with
  clean value → discovery succeeds → command
  `cargo test -p camel-component-validator --lib alias_key_with_separators_is_accepted`,
  expected PASS both before and after (regression guard for over-refusal).

**Acceptance:**
- `cargo test -p camel-component-validator --lib` exits 0 with 202 + new
  tests passing, 0 failed (reversed tests counted once under new names).
- `cargo clippy -p camel-component-validator --all-targets -- -D warnings`
  exits 0.
- `cargo fmt --check --all` exits 0.
- No `unwrap()` introduced outside `mod tests` (`cargo xtask lint-unwrap`
  exits 0).

- [x] 1.1

### Task 1.2: Refuse DOCTYPE-bearing resources in `parse_schema_refs`

**Files:**
- `crates/components/camel-validator/src/schema_set.rs` (modified)

**Steps:**
1. In `fn parse_schema_refs` (schema_set.rs ~:689), add an explicit arm
   BEFORE the `Ok(_) => {}` catch-all:
   ```rust
   Ok((_, Event::DocType(_))) => {
       return Err(ValidatorError::endpoint(
           "schema document declares a DOCTYPE; DTD-bearing schema resources are refused",
       ));
   }
   ```
   One arm covers both filesystem discovery (`Discoverer::offer` ~:451) and
   embedded discovery (~:352) — both parse through `parse_schema_refs`.
2. Update the `parse_schema_refs` doc comment: DOCTYPE-bearing resources are
   refused (mirror of the bridge `preparseForDoctype`), no DTD is ever
   loaded.
3. Add direct unit test `doctype_resource_is_refused` (add
   `parse_schema_refs` to the `use super::{...}` import list of `mod tests`
   if not already imported): call `parse_schema_refs` on the COMPLETE
   document bytes (exactly one XML declaration, then the DOCTYPE, then the
   schema element — do NOT prepend anything to `xsd_with_refs`, which already
   emits its own declaration):
   `<?xml version="1.0"?><!DOCTYPE xs:schema SYSTEM "http://example.com/evil.dtd"><xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"/>`
   → error message contains `"schema document declares a DOCTYPE"` (assert
   the specific refusal text so a generic XML parser error cannot pass);
   also assert a DOCTYPE with an internal subset as a complete document —
   `<?xml version="1.0"?><!DOCTYPE xs:schema [<!ENTITY x "y">]><xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"/>`
   — is refused with the same fragment.
4. Add discovery-level test `doctype_root_is_refused_at_discovery`: write
   `root.xsd` via `std::fs::write` with a COMPLETE standalone document (one
   XML declaration, then `<!DOCTYPE xs:schema SYSTEM "http://example.com/evil.dtd">`,
   then an `<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"/>`
   element — again NOT `xsd_with_refs`, which would duplicate the
   declaration), then
   `discover_schema_set(&root_path, &empty_aliases())` → error message
   contains `"schema document declares a DOCTYPE"` (refusal at endpoint
   creation, before any bridge call). No `cfg` gate needed (no
   separator-named files involved).

**Tests:** (executable spec)
- `doctype_resource_is_refused`: complete documents (one XML declaration)
  with a DOCTYPE (external SYSTEM id and internal-subset forms) → `Err`
  containing `"schema document declares a DOCTYPE"` → command
  `cargo test -p camel-component-validator --lib doctype_resource_is_refused`,
  expected FAIL before step 1 (currently returns `Ok(refs)`), PASS after.
- `doctype_root_is_refused_at_discovery`: DOCTYPE-bearing root (complete
  document) refused during `discover_schema_set` → command
  `cargo test -p camel-component-validator --lib doctype_root_is_refused_at_discovery`,
  expected FAIL before step 1, PASS after.
- Regression guard: the existing clean-schema suite (e.g.
  `single_file_without_imports_is_one_entry`,
  `diamond_included_once_without_duplicate_error`) must stay green — a
  DOCTYPE-free XSD must still parse.

**Acceptance:**
- `cargo test -p camel-component-validator --lib` exits 0, 0 failed.
- `cargo clippy -p camel-component-validator --all-targets -- -D warnings`
  exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.2

### Task 1.3: Document the refusal policy in CONTEXT.md and record verification

**Files:**
- `crates/components/camel-validator/CONTEXT.md` (modified)

**Steps:**
1. In the `## Schema-set discovery and resolution` section, immediately after
   the sentence ending "an absolute filesystem path
   is refused.", insert:
   "A virtual path containing a backslash, a question mark, or a hash —
   literal, or produced by the single percent-decode applied to alias values
   and resolved import targets — is refused, as is any resource whose XML
   declares a DOCTYPE; both refusals happen at endpoint creation, before any
   bridge call (a fail-closed superset of the Java bridge, which re-checks
   only the backslash after decoding)."
2. Do NOT touch README.md (it enumerates configuration knobs, not refusal
   rules) and do NOT touch `docs/**`.
3. Record verification numbers (no file edit — report in the task result):
   run `cargo test -p camel-component-validator` (full crate) and
   `cargo test -p camel-component-validator --lib`, record pass counts
   (baseline before this change: 202 lib tests pass, 0 failed).

**Tests:** (executable spec)
- No new tests; the crate suite is the guard → command
  `cargo test -p camel-component-validator` expected: all pass; record the
  exact `test result:` line for the park report.

**Acceptance:**
- `crates/components/camel-validator/CONTEXT.md` contains the inserted
  sentence and no other diff in the crate.
- `cargo test -p camel-component-validator` exits 0 (record counts).
- `openspec validate validator-schema-refusals --type change --json` reports
  `valid: true`.

- [x] 1.3
