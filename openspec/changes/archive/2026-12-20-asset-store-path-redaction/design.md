# Design: asset-store-path-redaction

## Approach

Mirror the manifest's secret-path withholding (bd `rc-p823t`, ADR-0075) in boot-failure
diagnostics. A secret-class asset is exactly the private-key family:
`asset_class == Some(policy::SECRET_ASSET_CLASS)` (`"private key"`). Store entries carry
`asset_class: Option<String>`; the manifest withholds `path` (null) for secrets; the
decode layer validates the pairing (`trailer.rs` :455-465). Redaction renders the opaque
label `<secret asset>` — the same identifier everywhere — in place of the logical store
path at error construction, wherever the entry is in hand or findable. **Redaction
authority is the store entry's `asset_class`** (the manifest's class mirrors it in
compiled artifacts; `manifest.rs` :528-535 validates only the manifest-internal pair and
the agreement loop never compares classes, so a hand-crafted public-manifest /
private-store pair passes decode — the store side wins, fail-safe). Failure classes and
exit codes stay unchanged.

### Audit — every boot-failure diagnostic that prints an asset store path

Render points: `eprintln!("compiled artifact integrity error: {e}")` + exit 2
(`runtime.rs` :901-907, decode layer) and `eprintln!("compiled artifact error: {e}")` +
exit 2 (`runtime.rs` ~:1448, prepare layer).

`crates/camel-cli/src/compile/trailer.rs` (decode-time manifest/store agreement, store
entry in hand at each site):

| # | Site | Prints | Disposition |
|---|------|--------|-------------|
| D1 | :487-491 kind/length disagreement | store `entry.path` | REDACT via store-side class |
| D2 | :527-531 digest mismatch | store `entry.path` | REDACT via store-side class |
| D3 | :495-501 secret entry carries a path | `entry.path` + violating `path` | exception class: the manifest itself failed to withhold; the printed value is the malformed manifest's own data |
| D4 | :506-517 public path-rule violations | BOTH operands: the manifest-declared path AND the paired store `entry.path` | REDACT both operands via store-index lookup — the manifest operand can name a different store entry whose private-key path is correctly withheld in its own manifest row |

`crates/camel-cli/src/compile/runtime.rs` (prepare layer):

| # | Site | Prints | Disposition |
|---|------|--------|-------------|
| 1 | :481-484 `StoreInconsistent("store entry {entry.path} is unreadable")` | store entry path | REDACT |
| 2 | :605-608 `InvalidDocument("store entry {entry.path} has an out-of-bounds range")` via `PrepareError::Rule` | store entry path | REDACT — found by audit |
| 3 | :735-738 `StoreInconsistent("substitution target {entry.asset} is not an asset entry")` | substitution asset path | REDACT via lookup; canonical secret paths are `assets/`-prefixed so this site renders raw for non-store paths |
| 4 | :747-750 `StoreInconsistent("substitution target {entry.asset} is not a store asset entry")` | substitution asset path | uniform lookup; fires for a missing entry OR an existing `asset_class: None` entry (audit correction) — neither secret-class, raw survives |
| 5 | :782-785 `StoreInconsistent("substitution target {entry.asset} is unreadable")` (in-memory branch) | substitution asset path | REDACT via lookup; in-memory classes are never secret-class |
| 6 | :845-848 `StoreInconsistent("substitution target {entry.asset} is unreadable")` (disk branch) | substitution asset path | REDACT; defensive (populate reads the same entry first at :480, or the populated-registry early return skips populate) |
| 7 | `validate_typed_references` (`store.rs` :50-95, forwarded at `trailer.rs` :388-389, re-run at `runtime.rs` :345-347) `KindMismatch { path, .. }` | referenced entry path | REDACT via lookup — the reference can name the secret asset in a hand-routed store; `MissingReference` renders raw (no entry → class unknowable) |

`crates/camel-bundles/src/asset_registry.rs` (via `PrepareError::Registry` → "asset
registry population failed: {e}"): Display :125-131 MissingManifestCounterpart,
:136-144 KindMismatch, :145-153 LengthMismatch, :154-162 DigestMismatch,
:163-169 DuplicateLogicalPath — all print the store-side `logical_path`. The registry has
no secretness signal today (store entries keep paths; manifest entries are path-free).

Audited, deliberately out of scope — the printed path is the malformed input's own data,
not a legitimately-withheld artifact's path: `manifest.rs` :552 and `trailer.rs` D3
(contract violations); the store-decoder-internal structural rejections in
`camel-dsl/src/embedded_store.rs` — `DuplicatePath`/`UnexpectedAssetClass`/`InvalidPath`
(:425-431), decoder-internal `MissingReference` (:472-476), and the substitution
document-site `KindMismatch` (:619-624) that can print a secret asset's store path when
a hand-crafted substitution names it as a document site (its asset-side checks :630-637
cannot: `MissingReference` names an absent path, `KindMismatch` a non-asset entry).
Redacting these would pull the sealed `SECRET_ASSET_CLASS` constant into a third crate;
recorded follow-up. Also out of scope: `MaterializeError` `Io`/`NotConfined` (per-boot
confined absolute paths — distinct identifier class) and `InvalidRelativePath` :88-92
(the rejected relative path; defensive). The pre-review draft's "decode layer already
compliant" claim is retracted: D1/D2 print `entry.path` for a correctly-withheld secret.

### Fix

1. `camel-bundles/src/asset_registry.rs`: add `pub const SECRET_ASSET_LABEL: &str =
   "<secret asset>";`; `RegistryAsset` gains `pub secret: bool` (single source of truth:
   `SECRET_ASSET_CLASS` — camel-bundles cannot see camel-cli's policy module, so the
   caller passes the verdict). `verify()` renders error paths through a private helper:
   secret → `SECRET_ASSET_LABEL`, else the real path. Variant field `logical_path` keeps
   name/type (doc updated: rendered identifier — real path or label); map keys stay real
   paths (lookup unaffected; on error nothing is stored). Public-enum consumers match
   with `..` wildcards; the bundles test helper gains `secret: false`.
2. `camel-cli/src/compile/trailer.rs` D1/D2: render the store path operand through
   `is_secret_class(entry.asset_class.as_deref())` — the store entry is the loop
   variable, in hand. D4: render BOTH operands (the manifest-declared path and the
   paired store path) through a store-index lookup over `index.entries` (in scope at
   `validate_manifest_store_agreement`); an operand naming a secret-class store entry
   renders the label, an operand naming no store entry renders raw — the same rule as
   sites 3/4/7.
3. `camel-cli/src/compile/policy.rs`: add `pub(crate) fn is_secret_asset_class(Option<&str>)
   -> bool` beside `SECRET_ASSET_CLASS`.
4. `camel-cli/src/compile/runtime.rs` sites 1-6 + `store.rs::validate_typed_references`
   (site 7): private helper `asset_diagnostic_path(entries, path) -> String` (lookup by
   path; secret-class → label; else raw) applied at every site; populate loop sets
   `RegistryAsset::secret` from the same predicate. Failure classes, variant names, and
   exit-2 behavior unchanged; non-secret rendering unchanged.

## Affected crates

- `camel-bundles`: registry error redaction + `RegistryAsset.secret` (+ test helper).
- `camel-cli`: decode agreement sites D1/D2/D4, prepare sites 1-6, typed-reference site 7
  (+ policy predicate).

## Architecture boundaries

Diagnostic-string shaping inside each crate's existing error types; no trait, port, or
seam changes. `camel-bundles` gains no dependency (label defined there; camel-cli
already depends on it). Data/control plane untouched: only pre-boot failure rendering.

## Tests (formatter-level; exit-2 wiring is pre-existing unchanged code)

Post-decode-equivalent fixtures through the existing direct prepare seam
(`prepare_embedded_assets_with_candidates`); decode is bypassed by construction, and
fixtures must be registry-state-independent:

- CLI: secret (private-key-class) fixture with a corrupted store-entry range →
  `StoreInconsistent`-class message; asserts `<secret asset>` present, real path absent,
  no key bytes. Registry empty → :481 fires; populated → :845 fires; both redact, so the
  assertion holds in either order. Public (certificate) control on the SAME fixture
  shape: the real path still appears. Non-store substitution path control: raw preserved.
- CLI decode-layer test (trailer.rs tests): build a `TrailerV2` whose manifest digest for
  a secret store entry disagrees with the content and encode with `encode_v2` (checksum
  recomputed, :292) → checksum-consistent → decode reaches D2; assert the
  `TrailerError::InvalidManifestFields` Display ("manifest does not satisfy its schema:",
  :195-197) carries the digest-mismatch wording and the label, not the path. Public
  control renders the path. A second decode case covers D4's both-operand rule: a
  public-class manifest row that declares the withheld secret asset's store path as its
  own → the path-disagreement diagnostic renders the label for the manifest operand (it
  names the secret-class store entry) while the public store operand keeps its path; the
  secret path appears nowhere.
- `camel-bundles` (isolated — private `verify()`, never touches the global singleton):
  secret entry forcing each of KindMismatch, LengthMismatch, DigestMismatch,
  DuplicateLogicalPath, MissingManifestCounterpart → `AssetRegistryError` Display
  carries the `asset registry:` verification wording and the label, not the path (the
  "asset registry population failed" prefix belongs to the CLI `PrepareError::Registry`
  wrapper and is not asserted here); public control renders the path.

## Alternatives considered

- Redact in `Display` only, keep raw path in variants: rejected — Debug-derived output
  (logs, `{:?}`) would keep leaking; the manifest precedent withholds entirely.
- Redact in the runtime before handing errors up: impossible for registry errors (map
  keys need real paths) and leaves sites 2-5 unguarded.
- Redaction authority = manifest class: rejected — the manifest's class is
  manifest-internally validated only; on hand-crafted disagreement the store side wins.
- Extend redaction into `MaterializeError` and the `camel-dsl` store-decoder variants:
  distinct identifier class / third-crate expansion — recorded follow-up.
- Skip specs (`skip_specs: true`): rejected — canon does not cover boot-diagnostic
  redaction (manifest withholding scopes to manifest body + `--manifest` output); a new
  ADDED requirement in the `cli-compile` domain records it without touching existing
  scenario headers.

## Docs disposition

No doc states that boot diagnostics include asset paths (checked `docs/guide`,
ADR-0075 — ADR wording stays untouched and unbreached: no key bytes before or after).
No doc change.
