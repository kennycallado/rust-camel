# Design: validator-schema-refusals

## Approach

Two refusal arms in `crates/components/camel-validator/src/schema_set.rs`,
both on the existing endpoint-creation call path
(`CompiledValidator::compile_xsd` → `discover_schema_set` /
`discover_embedded_schema_set`, which runs before any bridge call — verified:
bridge startup/registration is deferred to first validate by design, so
discovery is the early seam).

### Probe results (Java bridge, `bridges/xml/.../SchemaSetCompiler.java`)

- `normalizeVirtual` (:346): refuses empty, `\` anywhere (`rejectBackslash`
  :373 — "reference contains a refused separator"), absolute, escape-root,
  does-not-name-a-file.
- Raw `?`/`#` refusal lives ONLY in the LSResourceResolver
  (`resolveResource` :542): a relative reference carrying a raw `?` or `#` is
  refused before percent-decoding ("Raw URI delimiters are refused;
  percent-escaped delimiters are filename data"). Java treats `?`/`#` as
  filename data in three positions: root names (:161 via `normalizeVirtual`),
  alias values (:135), and **decoded** relative references (:550 — only `\`
  is re-checked after the decode). The mission order attributes the refusal
  to `normalizeVirtual` "at schema-set root"; the code shows `normalizeVirtual`
  refuses `\` directly and `?`/`#` one frame earlier, relative references
  only. The Rust fix is therefore an **intentional fail-closed superset**: it
  refuses `\`, `?`, `#` in EVERY `normalize_virtual` position — refusing
  earlier (endpoint creation vs first validate) and position-uniform, while
  the bridge refuses late and position-dependent.
- Decoding boundary (what `normalize_virtual` receives): (a) the literal root
  basename (:229) — no decode applies; (b) alias values (:280-286) and
  resolved import/include targets (`resolve_ref` :562-586) — percent-decoded
  exactly once before normalization. Exact-match absolute alias URI **keys**
  (:270-273) never pass through `normalize_virtual`; only values do. A
  decoded delimiter (`child%23v1.xsd` → `child#v1.xsd`) is therefore refused
  by the new arm — two existing tests
  (`encoded_fragment_filename_is_discovered_once`,
  `encoded_query_filename_is_discovered_once`, :924-935) assert discovery of
  exactly these keys today and are REVERSED to expect refusal as part of this
  change.
- `preparseForDoctype` (:184, called from `XsdValidatorService.java:217`):
  parses every transmitted resource with the shared hardened reader and
  refuses any DOCTYPE-bearing (or malformed) resource as
  `SCHEMA_SET_RESOURCE_INVALID` at compile/validate time. Rust
  `parse_schema_refs` currently swallows `Event::DocType` in its catch-all
  `Ok(_) => {}` arm.

### Implementation

1. `normalize_virtual`: insert after the empty check, before the
   absolute check (mirrors the Java order: empty → backslash → absolute):
   ```rust
   if raw.contains(['\\', '?', '#']) {
       return Err(ValidatorError::endpoint(format!(
           "schema path '{raw}' contains a refused separator (backslash, '?', '#') and is refused"
       )));
   }
   ```
   (If the workspace MSRV does not allow `[char; N]` as a `Pattern`, fall back
   to `raw.chars().any(|c| matches!(c, '\\' | '?' | '#'))`.)
2. `parse_schema_refs`: add an explicit arm before the catch-all:
   ```rust
   Ok((_, Event::DocType(_))) => {
       return Err(ValidatorError::endpoint(
           "schema document declares a DOCTYPE; DTD-bearing schema resources are refused",
       ));
   }
   ```
   One arm covers both filesystem discovery (`Discoverer::offer` :451) and
   embedded discovery (:352) — both parse through `parse_schema_refs`.
3. Error classes: both use `ValidatorError::endpoint(...)`, matching the
   file's existing style ("... and is refused"); `compile_xsd` maps
   `ValidatorError` → endpoint error at endpoint creation (`to_endpoint_error`).
4. Tests (unit table style of `traversal_outside_root_is_rejected` :1406):
   - extend the table with backslash / `?` / `#` location rows at root and
     nested-importer positions (fixtures written with those filenames on
     disk; refusal must come from `normalize_virtual`, not a missing file);
   - alias-value rows for `\` / `?` / `#`;
   - decoded-delimiter rows: a root importing `nested/child%23v1.xsd` (and
     `nested/child%3Fv1.xsd`) must be REFUSED (decode → separator) —
     reversing the two existing
     `encoded_*_filename_is_discovered_once` tests (:924-935), which become
     `encoded_fragment_filename_is_refused` /
     `encoded_query_filename_is_refused` with the same fixture setup and an
     `expect_err` assertion;
   - a direct `normalize_virtual` table (empty/absolute/traversal rows kept,
     separator rows added) plus a direct `parse_schema_refs` DOCTYPE refusal
     test with a DOCTYPE-bearing XSD; a clean-schema DOCTYPE-free parse stays
     green via existing suite.
5. Spec delta: one new requirement in `validator-component` — canon is
   silent on the discovery refusal policy; recording it keeps the
   fail-closed posture auditable (governance: normative behavior →
   `openspec/specs/`).

### Known accepted asymmetry

The bridge re-checks only `\` after percent-decoding and treats decoded
`?`/`#` as filename data (root names, alias values, decoded relative
references); the Rust refusal is position-uniform and pre-segment-processing
on whatever `normalize_virtual` receives — including the once-decoded path.
So Rust refuses a decoded-delimiter key (`child%23v1.xsd` → `child#v1.xsd`)
that the bridge would accept post-decode. Direction: fail closed, earlier,
and wider. Two existing tests are reversed accordingly; recorded in the
proposal and the delta.

## Affected crates

- `camel-component-validator`: `normalize_virtual` refusal arm, table rows;
  `parse_schema_refs` DOCTYPE arm + tests; spec delta under
  `openspec/changes/validator-schema-refusals/specs/`.

## Architecture boundaries

Components layer only (`camel-component-validator`). No change to
`camel-api`/`camel-core`/`camel-component-api`; no new ports or adapters; no
bridge code (Java) touched — the bridge is the reference, not the target.
Error types and discovery seams unchanged.

## Alternatives considered

- Refuse in `component.rs`/`config.rs` URI parsing instead: rejected — the
  discovery seam is where the virtual-path namespace is owned, both embedded
  and filesystem paths flow through it, and aliases/child refs never reach
  URI parsing.
- Reject only raw `?`/`#` and decoded `\` (exact bridge mirror): rejected —
  `normalize_virtual` already owns the normalized key; refusing all three
  there is simpler and strictly fail-closed.
- `skip_specs: true`: rejected — canon silence would hide a normative
  refusal policy from `openspec/specs/`; a one-requirement delta is minimal.
