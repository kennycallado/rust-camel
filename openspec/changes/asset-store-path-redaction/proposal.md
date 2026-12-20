# Proposal: asset-store-path-redaction

## Why

Boot-failure diagnostics of a compiled artifact can name a **secret** asset's logical
store path while the manifest deliberately withholds that path (sealed ruling bd
`rc-p823t`: secret-class = private-key family, manifest `path: null`). The leak is
informational — no key bytes ever leave the artifact — but an operator-visible stderr
line such as `store entry assets/tls/server.key is unreadable` defeats the manifest's
withholding policy on exactly the surface an incident responder reads first. bd: `rc-aobp4`.

The manifest sets the policy: only secret-class entries are withheld; public entries
stay path-named. Boot-failure diagnostics must mirror it.

## What Changes

- `camel-cli` compile module: the boot-time diagnostics that render a store asset path —
  the decode-time manifest/store agreement checks (`trailer.rs` kind/length, digest, and
  public path-rule disagreement, with BOTH operands of the path-disagreement diagnostic
  redacted — redaction decided by the store entry's asset class, so a misclassifying
  manifest cannot defeat it), the six prepare-layer sites in
  `compile/runtime.rs` (five `StoreInconsistent` sites + one `PrepareError::Rule`
  out-of-bounds site), and the typed-reference kind mismatch in `compile/store.rs` —
  render the opaque `<secret asset>` label instead of the logical store path when the
  entry is secret-class; non-secret entries keep today's exact rendering.
- `camel-bundles` `asset_registry.rs`: registry verification errors (`AssetRegistryError`
  Display) render the opaque label for secret-class entries; the store→registry handoff
  gains a per-entry secretness flag sourced from the same `SECRET_ASSET_CLASS` constant.
- Failure classes, error variant names, and exit codes unchanged; boot still fails closed.
- Excluded: `MaterializeError` (per-boot confined absolute paths — different identifier
  class, recorded follow-up), manifest re-parse contract-violation diagnostics, and
  compile-time diagnostics (not boot surface).

## Acceptance criteria

- A secret-class asset forcing either diagnostic site renders `<secret asset>` in the
  exit-2 message; the logical store path and key bytes never appear.
- A public-class asset under the same failure still renders its logical store path.
- Failure-class wording (`substitution rewrite failed`, `asset registry population failed`)
  and exit code 2 unchanged.
- Executable tests cover both sites (secret + public control) in `camel-cli` unit tests
  and the registry Display in `camel-bundles` unit tests.

## Risk budget

Low: diagnostic-string shaping only, no control-flow change. Risk of over-redaction
(public paths becoming opaque) is fenced by control tests. Risk of under-redaction is
fenced by the audit table in `design.md` citing every path-bearing site. No ADR edits;
no spec canon rewrite — one ADDED requirement in the `cli-compile` domain.
