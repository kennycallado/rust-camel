# Tasks: itest-namespace-error-polish

Single crate, single phase. Baseline (recorded 2026-12-22, worktree cut at
81cc6d545): `cargo test -p camel-integration-test` (default lane) = 328
passed / 0 failed / 0 ignored across 18 test binaries;
`cargo test -p camel-integration-test --features http` (http lane) = 447
passed / 0 failed (verified by plan review).

## camel-integration-test

### Task 1: NamespacesValidation variant + provenance-tagged Phase B + Phase A rerouting

**Files:**
- `crates/camel-integration-test/src/document/error.rs` (modified)
- `crates/camel-integration-test/src/namespace.rs` (modified)
- `crates/camel-integration-test/src/document.rs` (modified)
- `crates/camel-integration-test/src/lib.rs` (modified)
- `crates/camel-integration-test/src/namespace_test.rs` (modified)

**Steps:**
1. `error.rs`: add variant after `FinallyValidation`, mirroring its doc
   comment:
   ```rust
   /// A document-level `namespaces:` entry failed validation; `index`
   /// is the position in the `namespaces:` list. `Validation` hardcodes
   /// `scenario[{index}]`, so section errors carry their own variant to
   /// name `namespaces[index]` (the `finally:` precedent).
   #[error("doc-validation: namespaces[{index}]: {message}")]
   NamespacesValidation {
       /// Zero-based position of the entry in the `namespaces:` list.
       index: usize,
       /// What failed.
       message: String,
   },
   ```
   Add `NamespacesValidation` to the doc-validation class list in the
   enum doc comment (after `FinallyValidation`).
2. `namespace.rs`: add a pub enum `ReservedSource` (`EnvKey`,
   `EnvPassthrough`, `PartnerBindVar`, `InboundBindVar`), `Clone, Copy,
   Debug, PartialEq, Eq`, with `#[must_use] pub fn label(self) ->
   &'static str` returning `"env key"`, `"envPassthrough name"`,
   `"partner bindVar"`, `"inbound bindVar"` respectively; rustdoc every
   variant (missing-docs ratchet).
3. `namespace.rs`: add pub struct `NamespaceEntryError { pub index:
   usize, pub message: String }` deriving `Clone, Debug`; rustdoc both
   fields.
4. `namespace.rs`: change `validate_namespace_entries` to
   `pub fn validate_namespace_entries(raw: &[(String, String)],
   reserved: &[(String, ReservedSource)]) -> Result<Vec<NamespaceBinding>,
   NamespaceEntryError>`. Drop the inline `namespaces[{index}]: ` prefix
   from every message; return `NamespaceEntryError { index, message }`.
   Collision arm: iterate `reserved` in order; on first key match return
   message `bindVar {bind_var:?} collides with the reserved {label}
   {key:?}` where `label = source.label()`. Keep the other messages'
   wording otherwise identical (`bindVar must not be empty`; `base
   {base:?} for bindVar {bind_var:?} must match
   [A-Za-z0-9][A-Za-z0-9_-]{{0,31}}`; `duplicate bindVar {bind_var:?} in
   the document`; `duplicate base {base:?} in the document`). The three
   no-interpolation messages (`bindVar must not be empty`; `requires a
   `bindVar` key`; `requires a `base` key`) are emitted as string
   literals (`.to_string()`), not `format!` — a no-arg `format!` fails
   clippy's `useless_format`. Update the
   fn's `# Errors` doc comment.
5. `document.rs` `namespaces_from_raw` (Phase A): replace the
   `section_error` closure with one building
   `DocError::NamespacesValidation`; section-level non-list error keeps
   index 0; per-entry errors carry the entry index and LOSE their inline
   `namespaces[{index}]` prefixes. Exact messages:
   - non-list: `` `namespaces` must be a list of maps with `bindVar` and `base`, got {value:?} ``
   - non-map entry: `entry must be a map with `bindVar` and `base`, got {item:?}`
   - `` `bindVar` must be a string, got {value:?} ``
   - `` `base` must be a string, got {value:?} ``
   - `` unknown field `{other}`; expected `bindVar` and `base` ``
   - `requires a `bindVar` key` / `requires a `base` key`
   Update the function doc comment (prefix now rendered by the variant).
6. `document.rs` Phase B (~:851-867): build
   `Vec<(String, ReservedSource)>` — env keys as
   `ReservedSource::EnvKey`, `envPassthrough` names as
   `ReservedSource::EnvPassthrough`, action `bindings()` as
   `ReservedSource::PartnerBindVar`, the inbound bindVar as
   `ReservedSource::InboundBindVar` (same assembly order); map
   `.map_err(|e| DocError::NamespacesValidation { index: e.index,
   message: e.message })`. Update the stale comment at ~:849-850
   ("helper's own `namespaces[i]:` prefix" → the variant renders the
   position).
7. `lib.rs`: extend the existing `pub use namespace::{ ... }` root
   export list (items: `MAX_DOCUMENTS, MAX_MINT_LEN, NamespaceBinding,
   RUN_ID_HEX_LEN, apply_namespaces, check_discovery_cap,
   generate_run_id, is_valid_namespace_value, mint_namespace,
   validate_namespace_entries`) with `NamespaceEntryError` and
   `ReservedSource` (rustfmt 2024 order: `NamespaceBinding,
   NamespaceEntryError, RUN_ID_HEX_LEN, ReservedSource`, then the
   snake-case items).
8. `namespace_test.rs`: update the two
   `validate_namespace_entries` call sites to the structured error —
   `namespace_rejects_duplicate_bindvar_or_base`: assert
   `err.index == 1` (duplicate detected on the second entry) and
   `err.message` contains the offending value (`ns` / `112`) and the
   field phrase (`duplicate bindVar` / `duplicate base`).
9. `namespace_test.rs`: add unit test `namespace_collision_error_names_reserved_source`
   (spec below). Write the Tests-block tests FIRST, confirm they fail to
   compile/pass (signature change), then implement steps 1-8 until green.

**Tests:** (executable spec — name, arrange, act, assert)
- `namespace_rejects_duplicate_bindvar_or_base` (updated): raw pairs
  `[("ns","112"),("ns","113")]`, reserved `[]` → `expect_err` → assert
  `err.index == 1`, `err.message.contains("duplicate bindVar")`,
  `err.message.contains("ns")`; raw pairs `[("a","112"),("b","112")]` →
  assert `err.index == 1`, `err.message.contains("duplicate base")`,
  `err.message.contains("112")`. Command:
  `cargo test -p camel-integration-test namespace_rejects_duplicate_bindvar_or_base`.
  Expected: fails before (compiles against old String signature),
  passes after.
- `namespace_collision_error_names_reserved_source` (new): raw pairs
  `[("ns","a")]`, reserved `[("ns", ReservedSource::InboundBindVar)]` →
  `expect_err` → assert `err.index == 0`,
  `err.message.contains("collides with the reserved inbound bindVar")`,
  `err.message.contains("\"ns\"")`; second case reserved
  `[("ns", ReservedSource::PartnerBindVar)]` (direct helper call — this
  provenance never renders through the document parser because the h2
  walk precedes Phase B) → assert message contains
  `"collides with the reserved partner bindVar"`; third: assert
  `ReservedSource::label()` for all four variants equals `"env key"`,
  "envPassthrough name", `"partner bindVar"`, `"inbound bindVar"`.
  Command: `cargo test -p camel-integration-test
  namespace_collision_error_names_reserved_source`. Expected: fails
  before, passes after.

**Acceptance:**
- `cargo test -p camel-integration-test` exits 0 with ≥329 passed / 0
  failed (baseline 328 + 1 new unit test).
- `cargo clippy -p camel-integration-test --all-targets -- -D warnings`
  exits 0.
- `cargo fmt --check --all` exits 0.
- No `unwrap()` introduced (crate style: `expect` with reason in tests
  only where already idiomatic).

- [x] 1

### Task 2: Document-level pins + inbound-collision fixture

**Files:**
- `crates/camel-integration-test/src/doc_parse_test.rs` (modified)

**Steps:**
1. Extend `namespace_rejects_env_collision` env arm (a): assert
   `matches!(err, DocError::NamespacesValidation { index: 0, .. })`,
   rendered string contains `doc-validation: namespaces[0]:` and `env
   key`, and contains no `scenario[` fragment. Passthrough arm (b):
   assert the same variant/position shape (`namespaces[0]:`, no
   `scenario[`) and that the rendered string contains `envPassthrough
   name`.
2. Partner arm (c) and the reverse-direction case: pin the h2 walk —
   assert `matches!(err, DocError::Validation { index: 0, .. })` and the
   rendered string starts with `doc-validation: scenario[0]:` and names
   the endpoint (`127.0.0.1:9999/hook`). This documents that the partner
   collision renders action-indexed (the walk precedes Phase B over the
   same bindings), never under `namespaces[i]:`.
3. `namespace_rejects_duplicate_bindvar_or_base` (document-level):
   add position pins — duplicate-bindVar case renders
   `doc-validation: namespaces[1]:` (second entry), duplicate-base case
   likewise `namespaces[1]:`, both without any `scenario[` fragment.
4. `namespace_raw_item_unknown_key_rejected`: add pin that the rendered
   string contains `doc-validation: namespaces[0]:` (Phase A position)
   and no `scenario[`.
5. Add `namespace_rejects_inbound_bindvar_collision` with
   `#[cfg(feature = "http")]` directly below
   `namespace_rejects_env_collision`, following the
   `inbound_bindvar_env_collision_is_load_error` doc-comment style
   (demand-gate note: without `http` the `inbound:` declaration itself
   is rejected first). YAML: `routeFiles: [routes.yaml]`, `inbound:
   {bindVar: ns}`, `namespaces: [{bindVar: ns, base: a}]`, `scenario:
   [{sleep: {duration: 1s}}]`. Assert `DocError::NamespacesValidation {
   index: 0, .. }`, rendered contains `doc-validation: namespaces[0]:`,
   contains `inbound bindVar` and `"ns"`, contains no `scenario[`.
6. Red evidence for this task is the Task-1 compile failure of
   `DocError::NamespacesValidation` against the pre-Task-1 baseline
   (already produced by Task 1 step 9's TDD); Task 2 contains no
   non-test code, so after Task 1 lands every assertion here is
   write-and-green — do NOT revert or stash to demonstrate a red state.

**Tests:** (executable spec — name, arrange, act, assert)
- `namespace_rejects_env_collision` (extended): existing four parse_case
  arms; env arm now asserts variant + `namespaces[0]:` + `env key` + no
  `scenario[`; passthrough arm asserts variant + `namespaces[0]:` + `envPassthrough name` + no
  `scenario[`; partner arm and reverse case assert
  `DocError::Validation { index: 0, .. }` + `scenario[0]:` + endpoint
  named. Command: `cargo test -p camel-integration-test
  namespace_rejects_env_collision`. Expected: fails before Task 1,
  passes after.
- `namespace_rejects_inbound_bindvar_collision` (new, http-gated):
  setup: the exact YAML document from step 5 written by `parse_case` →
  `expect_err` → asserts per step 5. Command: `cargo test -p
  camel-integration-test --features http
  namespace_rejects_inbound_bindvar_collision`. Expected: fails before
  (variant does not exist / collision message lacks the source kind and
  carries `scenario[0]:`), passes after.
- `namespace_rejects_duplicate_bindvar_or_base` and
  `namespace_raw_item_unknown_key_rejected` (extended position pins):
  Command: `cargo test -p camel-integration-test --
  namespace_rejects_duplicate_bindvar_or_base
  namespace_raw_item_unknown_key_rejected` (libtest ORs multiple
  filters after `--`; two bare positionals would be a clap error).
  Expected: pass after Task 1.

**Acceptance:**
- `cargo test -p camel-integration-test` exits 0 (≥329 passed / 0
  failed).
- `cargo test -p camel-integration-test --features http` exits 0 with
  ≥449 passed / 0 failed (447 baseline + the Task-1 unit test + the
  http-gated fixture); report the after-count.
- `cargo clippy -p camel-integration-test --all-targets -- -D warnings`
  and `cargo clippy -p camel-integration-test --all-targets --features
  http -- -D warnings` exit 0 (the new fixture is http-gated; the
  default-features clippy alone never compiles it).
- `cargo fmt --check --all` exits 0.

- [x] 2
