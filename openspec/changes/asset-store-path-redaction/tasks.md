# Tasks: asset-store-path-redaction

Single-phase change. Ordering per e_opus ruling Q2: camel-bundles first (field, Display,
label), then camel-cli (prepare layer, then decode layer). Redaction authority: the
STORE entry's asset_class via `policy::is_secret_asset_class` — NEVER the manifest's
class. One label const, one lookup helper. Contract-violation and structural rejections
get NO redaction (out of scope per spec). Unit tests assert variant and Display
behavior only; exit-2 process behavior stays owned by the existing integration tests
`artifact_rejects_marked_corruption` (crates/camel-cli/tests/compiled_artifact_test.rs:4306)
and `unencodable_materialization_path_fails_before_boot`
(crates/camel-cli/tests/compiled_asset_roundtrip_test.rs:1763), which already assert
exit-2 end to end and are pinned as regression guards by the lane/sweep runs.

Registry-state coverage design: the process-global registry is populate-once and never
reset, so prepare-seam tests that need the populated state SEED it explicitly
(`AssetRegistry::global().populate(vec![], &[])` — an empty all-or-nothing populate
that leaves the registry populated; an `Err(AlreadyPopulated)` result is acceptable,
the required state is `is_populated() == true`), and the site-1 (unpopulated) arm is
pinned by a FRESH-PROCESS check: a single-test filtered `cargo test` invocation runs
exactly one test in its own process, whose registry is fresh by construction. Sites
without registry involvement (site 2 via a direct `rewrite_store_entries` call, site 7
via a direct `validate_typed_references` call, all decode-layer tests) are
order-independent by construction.

## camel-bundles

### Task 1.1: Registry label const, `RegistryAsset.secret`, verify()-time redaction + bundles tests

**Files:**
- `crates/camel-bundles/src/asset_registry.rs` (modified)
- `crates/camel-bundles/src/lib.rs` (modified)
- `crates/camel-bundles/tests/asset_registry_population_test.rs` (modified)

**Steps:**
1. In `asset_registry.rs`, add beside the `RegistryAsset` struct doc:
   `pub const SECRET_ASSET_LABEL: &str = "<secret asset>";` documented as the single
   opaque diagnostic label for secret-class asset paths (camel-cli reuses this const;
   no second literal anywhere).
2. In `crates/camel-bundles/src/lib.rs:36`, extend the existing re-export list with
   `SECRET_ASSET_LABEL` so camel-cli reaches it as `camel_bundles::SECRET_ASSET_LABEL`.
3. Add to `RegistryAsset` (after `bytes`, `asset_registry.rs:33-41`):
   `pub secret: bool`, documented: store-side secretness verdict supplied by the caller
   from `SECRET_ASSET_CLASS` only (via `camel_cli::compile::policy::is_secret_asset_class`);
   used solely for diagnostic redaction; never affects map keys or `lookup`.
4. Add a private helper in `asset_registry.rs`:
   `fn diagnostic_path(path: String, secret: bool) -> String { if secret { SECRET_ASSET_LABEL.to_string() } else { path } }`
   — redaction happens when the diagnostic (error variant) is built.
5. In `verify()` (`asset_registry.rs:225-282`), route the `logical_path` operand of all
   five error constructions through `diagnostic_path`: `MissingManifestCounterpart`
   (:233-236), `KindMismatch` (:239-244), `LengthMismatch` (:247-252),
   `DigestMismatch` (:256-261), `DuplicateLogicalPath` (:270-273). The HashMap
   insert (:266-268) keeps the REAL path — on error nothing is stored, on success
   `lookup` keys stay real.
6. Update the variant-field doc comments (`asset_registry.rs:62-115`): `logical_path`
   now carries the rendered identifier — the real store path, or `SECRET_ASSET_LABEL`
   when the entry is secret-class (mirrors the manifest's null-path withholding,
   bd rc-p823t).
7. In `crates/camel-bundles/tests/asset_registry_population_test.rs:15-16`, update the
   `asset()` helper to construct `RegistryAsset` with all four fields
   (`logical_path`, `kind`, `bytes`, `secret: false`) so the existing population tests
   compile unchanged in behavior.
8. Add module-level unit tests at the bottom of `asset_registry.rs` (module level, not a
   nested `mod tests`, matching the existing `asset_registry_stays_empty_outside_artifacts`
   placement convention at :302-314). These call the PRIVATE `verify()` directly —
   they must never touch the `AssetRegistry::global()` singleton.

**Tests:** (executable spec — name, arrange, act, assert)
- `secret_entry_errors_render_the_label`: arrange five (store, manifest) pairs over
  `RegistryAsset { logical_path: "assets/tls/server.key", secret: true, .. }` forcing
  each variant — MissingManifestCounterpart (manifest shorter), KindMismatch (manifest
  kind differs), LengthMismatch (manifest length differs), DigestMismatch (manifest
  digest differs), DuplicateLogicalPath (two store entries with the same path, the
  second secret, AND a manifest declaring BOTH entries with matching kinds, lengths,
  and digests so the duplicate fires at the map insert (:266-268) rather than an
  earlier variant) — act: call `AssetRegistry::verify(store, manifest)` per pair →
  assert: each returns the expected `Err` variant (match first, as a separate check
  from the Display assertion); each Display contains `SECRET_ASSET_LABEL`, contains
  the variant's failure wording ("no positional manifest counterpart" / "does not
  match manifest kind" / "declared length" / "BLAKE3 digest mismatch" / "duplicate
  asset logical path"), and does NOT contain `assets/tls/server.key`.
  expected: before Step 5 the Display renders the raw path, so the does-NOT-contain
  assertion fails (the label const from Step 1 already compiles).
- `public_entry_errors_keep_the_path`: same five arrangements with `secret: false` →
  assert: each `Err` variant matches AND each Display contains
  `assets/tls/server.key` and does NOT contain `SECRET_ASSET_LABEL` (only
  secret-class entries are withheld). expected: passes before and after (control).
- `verify_success_keeps_real_keys`: arrange one matching public + one matching secret
  pair → act: `verify` returns `Ok` → assert: the returned map keys are the real paths
  for BOTH entries (secret keys stay real; only diagnostics redact). expected: passes
  after Step 5.
- command: `cargo test -p camel-bundles asset_registry`

**Acceptance:**
- `cargo test -p camel-bundles` exits 0.
- `cargo test -p camel-bundles --features security` exits 0.
- `cargo clippy -p camel-bundles --all-targets -- -D warnings` exits 0.
- `rg -F '"<secret asset>"' crates/` finds exactly ONE hit (the const definition).
- `cargo fmt --check --all` exits 0.

- [x] 1.1

## camel-cli (prepare layer)

### Task 2.1: `is_secret_asset_class` predicate, lookup helper, prepare sites 1-6 + site 7, populate handoff + prepare-seam tests

**Files:**
- `crates/camel-cli/src/compile/policy.rs` (modified)
- `crates/camel-cli/src/compile/runtime.rs` (modified)
- `crates/camel-cli/src/compile/store.rs` (modified)

**Steps:**
1. In `policy.rs` beside `SECRET_ASSET_CLASS` (:122), add:
   `pub(crate) fn is_secret_asset_class(asset_class: Option<&str>) -> bool { asset_class == Some(SECRET_ASSET_CLASS) }`
   — the ONLY secretness predicate used by every site in this change. Do NOT touch
   manifest.rs's private `is_secret_class` (out of scope; decode/compile side).
2. In `runtime.rs`, add a `pub(crate)` helper (importable by `store.rs` and `trailer.rs`
   as `super::runtime::asset_diagnostic_path`):
   `pub(crate) fn asset_diagnostic_path(entries: &[StoreEntry], path: &str) -> String`
   — find the entry whose `path == path`; if found and
   `super::policy::is_secret_asset_class(entry.asset_class.as_deref())` return
   `camel_bundles::SECRET_ASSET_LABEL.to_string()`; otherwise return `path.to_string()`.
3. Site 1 (`runtime.rs:481-484`): render `entry.path` via
   `asset_diagnostic_path(std::slice::from_ref(entry), &entry.path)` in the
   `StoreInconsistent` format! — the entry is in hand.
4. Site 2 (`runtime.rs:605-608`, `rewrite_store_entries`): the loop at :601 iterates
   `&mut store.index.entries`, so borrowing the whole slice inside the loop is a
   double-borrow compile error — pass `asset_diagnostic_path(std::slice::from_ref(entry), &entry.path)`
   (from_ref takes the `&mut StoreEntry` reborrowed as `&StoreEntry`).
5. Sites 3-5 (`runtime.rs:735-738`, `:747-750`, `:782-785`): render `entry.asset` via
   `asset_diagnostic_path(&store.index.entries, &entry.asset)`.
6. Site 6 (`runtime.rs:845-848`, disk branch): same.
7. Populate handoff (`runtime.rs:486-490`): construct `RegistryAsset` with
   `secret: super::policy::is_secret_asset_class(entry.asset_class.as_deref())`.
8. Site 7 (`store.rs:50-95`, `validate_typed_references`): the `mismatch` closure
   (:62-67) currently takes a plain path string; keep its shape and render the `path`
   operand through the SHARED helper —
   `super::runtime::asset_diagnostic_path(&index.entries, path)` — so the lookup rule
   stays single-sourced (design.md:85-89). `MissingReference` (:60) stays raw — no
   entry, class unknowable.
9. Document in code comments at sites 3 (:735-738) and 5 (:782-785):
   - site 3 CAN receive a secret path: a hand-routed store index passes decode with a
     substitution whose `asset` field names the secret asset entry WITHOUT the
     `assets/` prefix (`StoreIndex::decode` checks path validity and reference kind but
     does not enforce the prefix, `embedded_store.rs:418-435`, `:626-639`) — the
     `strip_prefix` arm then prints that path, so the uniform lookup is load-bearing
     here, not decorative;
   - site 5 serves the in-memory partition only: `is_in_memory_class`
     (`policy.rs:162-166`) admits exactly the proto, xslt, xsd, and sql classes —
     never `SECRET_ASSET_CLASS` — so a secret target always partitions to the disk
     branch and site 6.
10. In the `runtime.rs` tests module (fixtures `build_in_memory_fixture` :2367,
    `missing_candidate` :2405, `PREPARE_LOCK` :2042) and the `store.rs` module-level
    tests, add the tests below. Prepare tests take `_serial = PREPARE_LOCK.lock()`,
    bind a REAL test-owned writable candidate
    `let writable = tempfile::tempdir().expect("test-owned writable candidate")`, and
    pass `&[writable.path().to_path_buf()]` (never an unmanaged ambient path, honoring
    the :715-719 seam doc — a nonexistent candidate would abort at :810 with
    `TempUnavailable` because `create_with_candidates` builds via `tempdir_in`, which
    requires the candidate to exist). Corrupted ranges use the BOUNDED out-of-bounds
    offset `entry.offset = store.content.len() as u64 + 1` (exercises `read`'s `None`
    arm, `embedded_store.rs:789-794`, without overflow). Fixtures that corrupt a
    range do so AFTER `manifest::derive_for_store` (the derive digests every entry
    range, `manifest.rs:886-893`, and would reject the corruption first).

**Tests:** (executable spec — name, arrange, act, assert)
- `site6_substitution_target_unreadable_seeded` (site 6, deterministic): arrange
  `build_in_memory_fixture` with `class: "private key"`, asset `tls/server.key`,
  fixture bytes `b"fixture-secret-material-763\n"` (plain ASCII, no key-like
  markers); SEED the registry: `let _ = camel_bundles::AssetRegistry::global().populate(vec![], &[]);`
  then assert `camel_bundles::AssetRegistry::global().is_populated()`; corrupt the
  secret entry's range post-derive (bounded offset) → act: prepare with the writable
  candidate → assert: `Err(PrepareError::StoreInconsistent(_))` (variant check,
  separate); Display contains `"substitution target"` (site 6's exact wording —
  populate early-returned at :727 so the disk branch reached the :844 read), contains
  `camel_bundles::SECRET_ASSET_LABEL`, does NOT contain `"tls/server.key"` nor the
  fixture bytes. expected: before the site fix the Display renders the raw path, so
  the does-NOT-contain assertion fails.
- `site1_store_entry_unreadable_fresh_process` (site 1, fresh-process check — BOTH
  the secret case and the public control run inside this one test so the isolated
  process verifies site 1 for both classes): arrange TWO fixtures WITHOUT seeding —
  (a) secret: `build_in_memory_fixture` with `class: "private key"`, asset
  `tls/server.key`, corrupt post-derive (bounded offset); (b) public control:
  identical arrangement with `class: "certificate"`, asset `grpc/svc763.crt`,
  corrupt post-derive → act: prepare each with the writable candidate → assert,
  branching on `is_populated()` read before each call: unpopulated →
  `Err(PrepareError::StoreInconsistent(_))` (variant check, separate) with Display
  containing `"store entry"` (site 1's exact wording); populated → the same
  assertions against site 6's wording (the seeded state may already hold in a
  full-suite run — the branch keeps the test honest in both); for (a) the Display
  contains `SECRET_ASSET_LABEL` and NOT the path; for (b) it contains
  `"grpc/svc763.crt"` and NOT the label. In the pinned fresh-process acceptance
  invocation this test runs ALONE in its own process, so both sub-cases take the
  unpopulated arm deterministically and site 1 is verified for secret AND public.
- `public_corrupted_entry_control_keeps_path`: identical arrangement with
  `class: "certificate"` and asset `grpc/svc763.crt`, same writable candidate, seed
  first → assert: `Err(PrepareError::StoreInconsistent(_))` (variant check,
  separate); Display contains `"grpc/svc763.crt"` and does NOT contain
  `SECRET_ASSET_LABEL`. expected: passes before and after (control).
- `site2_rewrite_rejects_out_of_bounds_secret_entry` (site 2, registry-free —
  deterministic): arrange a two-asset store built directly with
  `VirtualDocumentStore::build_with_assets` (secret-class asset `tls/server.key` +
  certificate-class asset `grpc/svc763.crt`; the substitution table targets ONLY the
  certificate, referenced via `serverCertPath`); derive the manifest; THEN corrupt the
  SECRET entry's range (bounded offset) → act: call
  `super::rewrite_store_entries(&mut store, &sites)` directly (no registry
  involvement) where `sites` is a `BTreeMap` carrying ONE valid document rewrite —
  key `"app.yaml"`, value `vec![(SubstitutionSpan { start: 0, end: 1 }, b"X".to_vec())]`
  — an EMPTY map returns `Ok(())` at :595-597 before the range check ever runs, so the
  rewrite must be non-empty to reach :601-608 → assert:
  `Err(CompileError::InvalidDocument(_))` (variant check, separate); the string
  contains `"has an out-of-bounds range"`, contains
  `SECRET_ASSET_LABEL`, does NOT contain `"tls/server.key"`. expected: fails on the
  does-NOT-contain assertion before the site-2 fix.
- `site2_rewrite_public_control`: identical two-asset arrangement with BOTH assets
  public (certificate `grpc/svc763.crt` targeted by the substitution + a second
  public asset `grpc/svc763.ca` UNTARGETED); corrupt the UNTARGETED public asset's
  range post-derive → act: direct `rewrite_store_entries(&mut store, &sites)` call
  with the same ONE-valid-rewrite map (empty map would early-return Ok at :595-597)
  → assert: `Err(CompileError::InvalidDocument(_))` (variant check, separate); the
  string contains `"has an out-of-bounds range"` AND `"grpc/svc763.ca"` (public
  diagnostics stay path-named; the targeted certificate is untouched so no site-6
  read intervenes); does NOT contain `SECRET_ASSET_LABEL`. expected: passes before
  and after (control).
- `non_store_substitution_target_renders_raw` (site 4): arrange `build_in_memory_fixture`
  with a certificate-class asset (build-time validation sees a valid substitution),
  THEN introduce the missing reference AFTER build: set
  `store.index.substitutions[0].asset = "assets/absent/x.crt"` → act: prepare (any
  candidate — the :747 site fires before materialization is created) → assert:
  `Err(PrepareError::StoreInconsistent(_))`; Display contains
  `"assets/absent/x.crt"` verbatim (no entry, class unknowable — no redaction).
  expected: passes before and after (raw control).
- `site3_non_prefixed_secret_target_renders_label` (site 3, hand-routed): arrange a
  hand-crafted store index JSON (the `index_json_v2` shape from `store.rs:122-132` —
  the SAME single `substitutions` field it already emits, filled with one entry
  `{asset, context, declared, document, spans}` in the `RawIndexV2` serde shape, not a
  second field) with
  a route entry `app.yaml` as entry point, asset entries `tls/server.key`
  (`"asset_class":"private key"`) and `grpc/svc763.crt`
  (`"asset_class":"certificate"`), and a substitution whose `asset` field is
  `"tls/server.key"` — NO `assets/` prefix, naming the secret entry (decode accepts:
  path valid, reference names an asset-kind entry); decode with
  `VirtualDocumentStore::decode(content, index_bytes)` — the type the runtime tests
  module already imports (`runtime.rs:2033-2037`; there is no `super::store` module
  path in scope) — and derive the
  manifest from the decoded store → act: prepare with the writable candidate →
  assert, branching on `is_populated()` (seed first for the populated arm): the
  `:735` diagnostic renders — `Err(PrepareError::StoreInconsistent(_))` containing
  `"is not an asset entry"`; Display contains `SECRET_ASSET_LABEL` (the operand names
  the secret-class store entry through the uniform lookup) and does NOT contain
  `"tls/server.key"`. expected: fails on the does-NOT-contain assertion before the
  fix.
- `site3_non_prefixed_public_target_renders_raw`: identical hand-crafted index with
  the substitution `asset` set to `"grpc/svc763.crt"` (no prefix, public entry) →
  assert: `Err(PrepareError::StoreInconsistent(_))` containing `"is not an asset
  entry"`; Display contains `"grpc/svc763.crt"` verbatim and does NOT contain
  `SECRET_ASSET_LABEL`. expected: passes before and after (raw control).
- `in_memory_unreadable_target_renders_raw` (site 5 raw control): arrange an
  xslt-class fixture (mirror `xslt_asset_boots_without_system_temp` :2415: doc
  referencing `xslt:styles/x763.xslt`, class `XSLT_ASSET_CLASS`), corrupt the xslt
  entry's range post-derive (bounded offset) → act: prepare with the writable
  candidate → assert (branch on `is_populated()`; seed for the populated arm):
  unpopulated → `StoreInconsistent` (site 1 wording); populated → `StoreInconsistent`
  containing `"substitution target"` (site 5); SHARED: the Display contains
  `"styles/x763.xslt"` (in-memory classes are never secret-class — raw rendering) and
  does NOT contain `SECRET_ASSET_LABEL`. expected: passes before and after (raw
  control).
- `typed_reference_kind_mismatch_redacts_secret_path` (site 7, in `store.rs`
  module-level tests): arrange a store-index JSON (extend the cfg(test)
  `entry_json` helper family with an `entry_json_with_class` that carries
  `asset_class`) with a route entry as entry point and an asset entry
  `assets/tls/server.key` with `"asset_class":"private key"`; set the source-plan
  reference to `assets/tls/server.key`; `StoreIndex::decode(json, CONTENT_LEN)` →
  act: `validate_typed_references(&index, TrailerKind::Route)` → assert:
  `Err(StoreError::KindMismatch { .. })` (variant check, separate); Display contains
  `camel_bundles::SECRET_ASSET_LABEL` and does NOT contain
  `"assets/tls/server.key"`. expected: fails on the does-NOT-contain assertion
  before the fix.
- `typed_reference_kind_mismatch_public_control`: identical index with the referenced
  asset entry carrying `"asset_class":"certificate"` and a distinct public path
  (`assets/grpc/svc763.crt`) → assert: `Err(StoreError::KindMismatch { .. })` AND
  Display contains `"assets/grpc/svc763.crt"` and does NOT contain
  `SECRET_ASSET_LABEL`. expected: passes before and after (control).
- command: `cargo test -p camel-cli --lib compile::runtime` and
  `cargo test -p camel-cli --lib compile::store`

**Acceptance:**
- `cargo test -p camel-cli --lib compile::` exits 0 (the `compile::runtime` and
  `compile::store` suites pass; any pre-existing `commands::job` environmental
  failures are recorded per mission order and are not blocking).
- Fresh-process site-1 check (deterministic): the single-test filtered invocation
  `cargo test -p camel-cli --lib compile::runtime::tests::site1_store_entry_unreadable_fresh_process -- --test-threads=1`
  runs EXACTLY ONE test (a zero-match filter also exits 0, so the check REQUIRES the
  output to report one executed passing test — e.g. `test result: ok. 1 passed`) —
  one test, one process, fresh registry, so the site-1 arm (`"store entry"` wording
  + label + no path for the secret case, and `"store entry"` + real path for the
  public control) is exercised deterministically for both classes.
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- Old predicate confinement (ALL occurrences, not just the definition — note
  `is_secret_class` is NOT a substring of `is_secret_asset_class`):
  `rg -n 'is_secret_class' crates/camel-cli/src/compile/` matches ONLY manifest.rs
  (its definition and its internal calls).
- New predicate usage: `rg -n 'is_secret_asset_class' crates/camel-cli/src/compile/`
  matches `policy.rs` (definition), `runtime.rs` (helper + populate handoff), and
  `trailer.rs` (after Task 3.1) — and NEVER `manifest.rs` NOR `store.rs` (site 7
  calls the SHARED helper, not the predicate).
- Shared helper at site 7: `rg -n 'asset_diagnostic_path' crates/camel-cli/src/compile/store.rs`
  matches the `validate_typed_references` mismatch rendering (design.md:85-89).
- `cargo fmt --check --all` exits 0.

- [x] 2.1

## camel-cli (decode layer)

### Task 3.1: trailer agreement redaction — D1/D2 via the paired entry, D4 both-operand index lookup + decode tests

**Files:**
- `crates/camel-cli/src/compile/trailer.rs` (modified)

**Steps:**
1. Authority (CONTEXT-MAP.md:241-247; design.md:68-89): the paired STORE entry decides
   for D1/D2, the full store index decides for BOTH D4 operands. In
   `validate_manifest_store_agreement` (`trailer.rs:466-535`):
2. D1 (`trailer.rs:487-491`, kind/length disagreement): the paired entry is the loop
   variable — render `entry.path` via
   `if super::policy::is_secret_asset_class(entry.asset_class.as_deref()) { camel_bundles::SECRET_ASSET_LABEL.to_string() } else { entry.path.clone() }`.
3. D2 (`trailer.rs:527-531`, digest mismatch): same paired-entry rule.
4. D4 (`trailer.rs:506-511`, public path-rule disagreement): render BOTH operands
   through the full-index lookup
   `super::runtime::asset_diagnostic_path(&index.entries, operand)` — the
   manifest-declared `path` AND the paired store `entry.path` (the manifest operand
   can name a different store entry whose private-key path is correctly withheld in
   its own row, AND the paired store entry can itself be secret-class while the row
   misclassifies it public). D3 (:495-501, secret entry carries a path) keeps today's
   rendering — contract-violation class, NO redaction (out of scope per spec). The
   public-missing-path arm (:512-517) also stays raw: it is unreachable defensive
   dead code — `manifest.rs:540-547` rejects public rows carrying a null path at
   parse time, before the agreement loop ever runs — so it can never render a secret
   store path.
5. In the `trailer.rs` tests module (`trailer.rs:1066+`), add the decode tests below,
   mirroring the module's existing image-builder patterns: build the store with
   `build_with_assets`, derive the manifest with `manifest::derive_for_store`, patch
   the manifest JSON as specified, assemble `TrailerV2`, encode with
   `encode_v2(&trailer)` (borrow; checksum recomputed at :292 — the image stays
   checksum-consistent), call `trailer::decode_artifact(&image)`. Patches must keep
   the manifest schema-valid: a row's `class` and `asset_class` must stay a valid
   pair (`manifest.rs:526-535`), non-asset kinds carry `asset_class: null`
   (`manifest.rs:499-518`), public rows carry a path (`manifest.rs:540-547`), and a
   patched row length requires the matching `total_embedded_bytes` update
   (`manifest.rs:669-681`).

**Tests:** (executable spec — name, arrange, act, assert)
- `decode_secret_digest_mismatch_withholds_path` (D2): arrange a store with a
  private-key-class asset `tls/server.key` (fixture bytes
  `b"fixture-secret-material-763\n"`), derive the manifest, patch the secret entry's
  `digest` field in the manifest JSON to a different fixed 64-char hex string, encode
  → act: `decode_artifact(&image)` → assert: `Err(TrailerError::InvalidManifestFields(_))`
  (variant check, separate); Display contains
  `"manifest does not satisfy its schema:"` and `"does not match the store content"`
  and `camel_bundles::SECRET_ASSET_LABEL`, does NOT contain `"tls/server.key"`, and
  does NOT contain the fixture bytes. expected: before Steps 2-4 the Display renders
  the raw path, so the does-NOT-contain assertion fails.
- `decode_public_digest_control_keeps_path`: identical arrangement with a
  certificate-class asset `grpc/svc763.crt` whose digest is patched → assert:
  `Err(TrailerError::InvalidManifestFields(_))` (variant check, separate); Display
  contains `"grpc/svc763.crt"` and does NOT contain `SECRET_ASSET_LABEL`. expected:
  passes before and after (control).
- `decode_disagreement_labels_manifest_operand` (D4, manifest operand names the
  secret): arrange a store embedding a private-key-class asset `tls/server.key` AND a
  certificate-class asset `grpc/svc763.crt`; craft the manifest so the public row for
  `grpc/svc763.crt` declares `path: "assets/tls/server.key"` (kind and length still
  agreeing so D4 is reached) → act: `decode_artifact(&encode_v2(&trailer))` → assert:
  `Err(TrailerError::InvalidManifestFields(_))` (variant check, separate); Display
  contains the D4 disagreement wording `"disagrees with the store entry path"`
  (spec.md:37-49), contains `SECRET_ASSET_LABEL` (the manifest operand resolves
  through the store-index lookup to the label), contains `"grpc/svc763.crt"` (the
  public store operand keeps its path), and does NOT contain `"tls/server.key"`.
  expected: fails on the does-NOT-contain assertion before the fix.
- `decode_disagreement_labels_paired_store_operand` (D4, the PAIRED entry is the
  secret): arrange the same two-asset store; craft the manifest so the row PAIRED
  with the secret store entry is schema-valid public: patch its `class` to `"public"`,
  its `asset_class` to `"certificate"` (keeping the class/asset_class pair valid,
  `manifest.rs:526-535`), and its `path` to the public certificate's store path
  (`"assets/grpc/svc763.crt"`, kind/length unpatched and agreeing) → act: decode →
  assert: `Err(TrailerError::InvalidManifestFields(_))` (variant check, separate);
  Display contains `"disagrees with the store entry path"`, contains
  `SECRET_ASSET_LABEL` (the paired store operand IS the secret entry — its path
  renders as the label), contains `"assets/grpc/svc763.crt"` (the declared operand
  names the public entry — raw), and does NOT contain `"tls/server.key"`. expected:
  fails on the does-NOT-contain assertion before the fix.
- `decode_length_disagreement_withholds_secret_path` (D1): arrange the secret-key
  fixture; patch the secret row's `length` to `length + 1` AND bump
  `total_embedded_bytes` by the same delta (keeping the manifest schema-valid,
  `manifest.rs:669-681`) so the kind/length disagreement fires with no other field
  patched → act: decode → assert: `Err(TrailerError::InvalidManifestFields(_))`
  (variant check, separate); Display contains
  `"disagrees with the store entry kind/length"` and `SECRET_ASSET_LABEL`, does NOT
  contain `"tls/server.key"`. expected: fails on the does-NOT-contain assertion
  before the fix.
- `decode_length_disagreement_public_control`: identical patch on the certificate
  row (length +1 with the matching `total_embedded_bytes` bump) → assert:
  `Err(TrailerError::InvalidManifestFields(_))` (variant check, separate); Display
  contains `"grpc/svc763.crt"` and does NOT contain `SECRET_ASSET_LABEL`. expected:
  passes before and after (control).
- command: `cargo test -p camel-cli --lib compile::trailer`

**Acceptance:**
- `cargo test -p camel-cli --lib compile::` exits 0 (the `compile::runtime` and
  `compile::trailer` suites pass; any pre-existing `commands::job` environmental
  failures are recorded per mission order and are not blocking).
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- `rg -F '"<secret asset>"' crates/` still finds exactly ONE hit (the camel-bundles
  const) — camel-cli tests and sites reference `camel_bundles::SECRET_ASSET_LABEL`.
- `cargo fmt --check --all` exits 0.
- camel-cli integration lane (AGENTS.md `## COMPONENT LANES`):
  `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast`
  exits 0 — run in the worktree only (`--lib` never compiles the feature-gated
  surface; rc-2co7z).
- `openspec validate asset-store-path-redaction --type change --json` stays valid.
- Change-closing sweep (conductor STAGE 4, worktree-only, transient unit polled
  in-turn): `bash scripts/gates-local.sh` exits 0.

- [x] 3.1
