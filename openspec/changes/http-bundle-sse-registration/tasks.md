# Tasks: http-bundle-sse-registration

## camel-test (integration lane)

### Task 1.1: Fix stale Test 4 — HttpBundle registration set {http, https, sse}

**Files:**
- `crates/camel-test/tests/http_test.rs` (modified)

**Steps:**
1. Update the Test 4 section comment (lines 196-198, currently
   `// Test 4: Bundle registration — HttpBundle registers http and https schemes`)
   to `// Test 4: Bundle registration — HttpBundle registers http, https and sse schemes`.
2. Rename the test fn `http_bundle_registers_http_and_https_schemes` (line 201) to
   `http_bundle_registers_http_https_and_sse_schemes` (the old name names two schemes
   and would be wrong after the fix).
3. Restructure the test body to cover both blessed spec scenarios, keeping the
   existing local `TestRegistrar` struct (which pushes
   `component.scheme().to_string()`) and the `HttpBundle::from_toml(toml::Value)`
   construction pattern:
   - Run A (spec scenario 1, empty config): build the bundle from an empty TOML table
     (`toml::Value::Table(toml::map::Map::new())`), `register_all` into a fresh
     `TestRegistrar`, then sort the recording in place (`registrar.schemes.sort()`).
   - Run B (spec scenario 2, non-default config): build a second bundle from a table
     carrying one non-default value — insert key `"connect_timeout_ms"` with integer
     value `1000` into a fresh `toml::map::Map` — `register_all` into a second fresh
     registrar, then sort that recording in place.
   - Assert both sorted recordings equal `vec!["http", "https", "sse"]` (sorted
     order: http < https < sse). Sorted equality asserts exact membership AND
     uniqueness — a duplicate registration, a missing scheme, or an extra scheme
     fails; order cannot fail the test.
4. Change nothing else in the file. `bundle.rs` and its in-crate unit test
   (`http_bundle_registers_expected_schemes`) are out of scope; the production code
   is correct.

**Tests:**
- `http_bundle_registers_http_https_and_sse_schemes`:
  setup: the existing local `TestRegistrar` and two `HttpBundle` configs — an empty
  TOML table, and a TOML table with `connect_timeout_ms = 1000` →
  action: `register_all` both bundles into separate fresh registrars and sort both
  recordings →
  assert: both recordings equal `["http", "https", "sse"]` exactly, each scheme once.
  command: `CARGO_TARGET_DIR=/home/shared/tmp/http-bundle-sse-registration/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-test --features integration-tests http_bundle`
  expected: PASS against the current bundle — the production code is correct, only
  the test was stale. (The pre-fix test `http_bundle_registers_http_and_https_schemes`
  fails on main; that failure is the defect evidence, mission 698 / bd rc-ashz5.)

**Acceptance:**
- `cargo test -p camel-test --features integration-tests http_bundle` (same env
  prefix as the test command above) exits 0, AND its output reports
  `http_bundle_registers_http_https_and_sse_schemes ... ok` — exit 0 alone is not
  sufficient (the filter also matches the neighboring `http_bundle` config tests);
  the renamed test itself must report `ok`.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-test --features integration-tests --all-targets -- -D warnings` exits 0.
- Scope check, whole worktree against the plan-bless commit, untracked files
  included: `git status --porcelain` (from the worktree root) lists nothing except
  ` M crates/camel-test/tests/http_test.rs` and
  ` M openspec/changes/http-bundle-sse-registration/tasks.md` (the `- [x] 1.1`
  checkbox tick) — no other modified, deleted, or untracked (`??`) entries. This
  guards root manifests (`Cargo.toml`, `Cargo.lock`) too, which a `crates/`-scoped
  diff would miss.
- Old name check:
  `grep -c "http_bundle_registers_http_and_https_schemes" crates/camel-test/tests/http_test.rs`
  prints `0` — judge on the printed count, NOT the exit code (`grep -c` exits 1 when
  the count is zero, by design). New name check:
  `grep -c "http_bundle_registers_http_https_and_sse_schemes" crates/camel-test/tests/http_test.rs`
  prints `1`.

- [x] 1.1
