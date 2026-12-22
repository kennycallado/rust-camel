# Design: itest-namespace-error-polish

## Approach

Probe/audit conclusions (read once, recorded here — no runtime probes needed;
this is pure load-time error plumbing):

- `DocError::Validation` renders `doc-validation: scenario[{index}]:` with a
  hardcoded prefix (`error.rs:171`). The `finally:` section had the identical
  defect and fixed it with a dedicated variant, `FinallyValidation`
  (`error.rs:183`) — this change copies that pattern for `namespaces:`.
- Every `namespaces:`-section error is built in two places, both wrapped in
  `Validation { index: 0 }`:
  - Phase A `namespaces_from_raw` (`document.rs:987-1041`): seven error
    sites; messages embed inline `namespaces[{index}]` prefixes.
  - Phase B (`document.rs:866-867`): `validate_namespace_entries(...)` whose
    `String` error already carries `namespaces[i]: ` — so Phase B renders a
    double position under a bogus `scenario[0]:`.
- The h2 walk (`document.rs:830-845`, partner bindVar vs declared namespace)
  builds `Validation { index: action_index }` — the scenario prefix is
  legitimate there (an action failed). Unchanged.
- The reservation list is assembled at `document.rs:851-865` from four
  sources with no provenance: env keys, `envPassthrough` names, partner
  bindVars, inbound bindVar. `validate_namespace_entries`
  (`namespace.rs:178`) reports `collides with a reserved key`.
- Coverage: `namespace_rejects_env_collision` (`doc_parse_test.rs:4370`)
  pins env/passthrough/partner + the reverse partner walk; no inbound
  fixture exists. `inbound_bindvar_env_collision_is_load_error`
  (`#[cfg(feature = "http")]`) is the demand-gate precedent: without `http`
  the `inbound:` declaration itself is rejected first
  (`inbound_from_raw`, `document.rs:1082`), so an inbound-collision fixture
  must be http-gated and is covered by the `--features http` lane row.
- `DocError` is `#[non_exhaustive]` with zero consumers outside this crate;
  `validate_namespace_entries` has no external callers (workspace grep).
  The CLI does not parse scenario-tier `DocError` renderings (the
  `scenario[` strip in `camel-cli/declared.rs` reads evaluator
  `EndpointResult` row labels, not error text). Exit-code mapping
  (ADR-0069 §7) is by variant
  through the crate's own adapter: the new variant is a load-time
  doc-validation failure like every sibling.

### Changes

1. **New variant** (`error.rs`), mirroring `FinallyValidation`:
   `NamespacesValidation { index: usize, message: String }`, Display
   `doc-validation: namespaces[{index}]: {message}`. Added to the
   doc-validation class list in the enum doc comment.
2. **Phase B structured error** (`namespace.rs`): `validate_namespace_entries`
   returns `Result<Vec<NamespaceBinding>, NamespaceEntryError>` where
   `NamespaceEntryError { index: usize, message: String }` is a plain pub
   struct; messages lose their inline `namespaces[i]: ` prefix (the variant
   renders the position once). The `reserved` parameter becomes
   `&[(String, ReservedSource)]`; new pub enum `ReservedSource`
   (`EnvKey`, `EnvPassthrough`, `PartnerBindVar`, `InboundBindVar`) with a
   `label()` returning `env key` / `envPassthrough name` / `partner bindVar`
   / `inbound bindVar`. Collision message:
   `bindVar {bind_var:?} collides with the reserved {label} {key:?}`.
   `PartnerBindVar` remains a valid provenance tag (direct helper calls
   can pass it and the label renders), but through the document parser the
   partner collision always renders first via the action-indexed h2 walk,
   so `NamespacesValidation` + partner never co-occur in a document-level
   error.
   `document.rs` assembles provenance-tagged pairs and maps the helper
   error to `NamespacesValidation { index, message }`.
3. **Phase A** (`namespaces_from_raw`): the `section_error` closure builds
   `NamespacesValidation` (index 0 for the section-level non-list error,
   the entry index otherwise); messages drop their redundant inline
   `namespaces[{index}]` prefixes — exact strings:
   - non-list: `` `namespaces` must be a list of maps with `bindVar` and `base`, got {value:?} ``
   - non-map entry: `` entry must be a map with `bindVar` and `base`, got {item:?} ``
   - `` `bindVar` must be a string, got {value:?} `` / `` `base` must be a string, got {value:?} ``
   - `` unknown field `{other}`; expected `bindVar` and `base` ``
   - `` requires a `bindVar` key `` / `` requires a `base` key ``
   Rendered shape: `doc-validation: namespaces[2]: unknown field `extra`; ...`.
4. **Fixtures** (`doc_parse_test.rs`): extend the env arm of
   `namespace_rejects_env_collision` to pin variant, `namespaces[0]`
   position, absence of `scenario[`, and the `env key` source label; pin
   the partner arm and the reverse walk as `scenario[0]:` with the
   endpoint named (they exercise the h2 check, which runs before Phase B
   over the same bindings, so a Phase-B partner collision is unreachable
   through the parser); add
   `namespace_rejects_inbound_bindvar_collision`
   (`#[cfg(feature = "http")]`) asserting the `NamespacesValidation` shape,
   no `scenario[` prefix, and the `inbound bindVar` source label. Update
   `namespace_test.rs` unit tests to the structured error (field access)
   and add one collision unit case naming a reserved source.
5. **Export + hygiene**: root-export `ReservedSource` and
   `NamespaceEntryError` alongside `validate_namespace_entries`
   (`lib.rs`); rustdoc every new pub item (missing-docs ratchet); derive
   `Debug` on `NamespaceEntryError`; label lookup is first-match over the
   reservation pairs when one name carries several reserving sources;
   `lint-non-exhaustive` does not apply (contract crates only).

## Affected crates

- `camel-integration-test`: `src/document/error.rs` (variant),
  `src/namespace.rs` (structured error, `ReservedSource`), `src/document.rs`
  (routing + provenance list), `src/namespace_test.rs`,
  `src/doc_parse_test.rs` (pins + new fixture). No other crate; no docs
  (README/CONTEXT mention no namespace validation errors).

## Architecture boundaries

Load-time harness concern only (integration tier); no runtime, DSL,
component, or service surface changes. Exit-code classification stays
by-variant (ADR-0069 §7): `NamespacesValidation` is a doc-validation-class
load failure mapping to exit 2 like `Validation`/`FinallyValidation`.

## Alternatives considered

- **Reuse `Validation` with an index convention** — rejected: that is the
  defect (the prefix lies); `FinallyValidation` already established the
  dedicated-variant pattern.
- **Position-aware generic variant** (`SectionValidation { section, index }`)
  — rejected as speculative generalization: two sections with dedicated
  variants already exist; a third case does not justify the indirection,
  and the enum doc lists class members explicitly by name.
- **`skip_specs`** — rejected: the rendered error text and the reserved
  list (inbound bindVar) are spec-visible behavior; the canon
  ("Document namespaces", `integration-tier`) currently omits the inbound
  reservation and pins only "naming the colliding key", so a MODIFIED delta
  is the honest record.
- **Keep `String` helper errors and strip the prefix at the call site** —
  rejected: string surgery at the call site is fragile; the index is
  already known structurally.
