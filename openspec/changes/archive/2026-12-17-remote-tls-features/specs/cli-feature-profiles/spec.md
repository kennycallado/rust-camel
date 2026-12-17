## REMOVED Requirements

### Requirement: Default feature closure is unchanged

**Reason**: rewritten by the e_opus plan-cap ruling 2026-12-17 (release-binary bands cut; closure-only scenarios). The requirement is re-added below under an explicit gated name; the archive preserves scenarios of a MODIFIED requirement, so a same-name replace is expressed as remove + add.

## ADDED Requirements

### Requirement: Default feature closure is unchanged under remote/TLS gating

camel-cli's default build SHALL reproduce, feature-for-feature, the dependency
closure pinned by the committed golden snapshot. The snapshot baseline is the
post-`remote-tls-features` closure: identical to the pre-change default closure in
every package and crate version, with exactly two feature-edge substitutions —
`camel-auth feature "default"` is replaced by `camel-auth feature "remote"` and
`camel-component-api feature "default"` is replaced by `camel-component-api feature
"tls"` (bd rc-kbu4x.3, owner decision OD-1: the workspace entries for camel-auth and
camel-component-api carry `default-features = false`; camel-cli declares `remote`
and `tls` on its own dependency edges so every shipped flavor keeps the remote-auth
and TLS capability). Later changes MUST NOT alter which crates or forwarded
features resolve in the default graph (crate versions MAY move with dependency
bumps; the golden comparison canonicalizes versions bilaterally), and MUST NOT
change default-binary behavior. The re-aggregation (`default = ["flavor-regular"]`, which forwards `full`;
camel-core consumed without language features and re-enabled through `lang-*`
forwards) stays covered by the same snapshot.

#### Scenario: golden dependency snapshot matches

- **GIVEN** a committed golden snapshot of the default closure, generated with
  `cargo tree -p camel-cli -e features,no-dev --prefix none --locked | sed -E 's| \(/[^)]*\)||g; s| \(\*\)||g; s| \[\*\]||g' | LC_ALL=C sort -u`
  (package lines plus feature-edge lines), whose tracked file receives a
  MECHANICAL two-line edit — `camel-auth feature "default"` replaced by
  `camel-auth feature "remote"` and `camel-component-api feature "default"`
  replaced by `camel-component-api feature "tls"` — with NO regeneration (the
  test's bilateral version canonicalization to `v*` and the bilateral
  `lang-*` feature-edge filter stay unchanged)
- **WHEN** the profile test regenerates the closure on the changed tree with
  the same command, filtering BOTH sides (live and golden) of
  `camel-core feature "lang-*"` and `camel-core feature "camel-language-*"`
  lines and canonicalizing versions on both sides
- **THEN** the normalized sorted lists are identical; package-level
  presence of every `camel-language-*` crate in the default closure is
  still asserted by the surviving package lines; and `reqwest`, `rustls`
  remain present in the default closure (the shipped capability is preserved)

#### Scenario: default binary closure is unchanged

- **GIVEN** the pre-change flavor baselines for the default profile and
  the three flavor markers
- **WHEN** `cargo build --release -p camel-cli` runs on the changed tree
  and the four fresh flavor trees are compared against their baselines
- **THEN** the four fresh flavor trees differ from baseline only by the
  two swap lines and `cargo build --release -p camel-cli` exits 0

#### Scenario: fresh version-sensitive trees move only by the swap

- **GIVEN** before/after captures of
  `cargo tree -p camel-cli -e features,no-dev --locked --prefix none` for
  the default profile, `--no-default-features --features flavor-slim`,
  `--no-default-features --features flavor-regular,exec`, and
  `--no-default-features --features flavor-full`, each normalized with the
  SAME pipeline as the fixture generator —
  `sed -E 's| \(/[^)]*\)||g; s| \(\*\)||g; s| \[\*\]||g'` followed by
  `LC_ALL=C sort -u` (strips ` (/...)` path suffixes, ` (*)` duplicate markers
  and ` [*]` markers) — and WITHOUT version canonicalization
- **WHEN** each flavor's after-tree is diffed against its before-tree
- **THEN** each diff contains exactly two substitutions — `camel-auth feature
  "default"` to `camel-auth feature "remote"` and `camel-component-api feature
  "default"` to `camel-component-api feature "tls"` — with no version bumps
  and no package additions or removals (exact version parity is required for
  this migration only; it is not a permanent freeze)

#### Scenario: shipped flavors keep the remote and TLS edges

- **GIVEN** camel-cli resolved with `--no-default-features --features
  flavor-slim`, with `--no-default-features --features flavor-regular,exec`,
  and with `--no-default-features --features flavor-full`
- **WHEN** each flavor's `cargo tree -e features,no-dev` closure is compared
  against its pre-change baseline
- **THEN** each flavor keeps `reqwest` (with `form` and `json`) and `rustls`
  edges via `camel-auth feature "remote"` / `camel-component-api feature
  "tls"`, with no other closure difference from its baseline
