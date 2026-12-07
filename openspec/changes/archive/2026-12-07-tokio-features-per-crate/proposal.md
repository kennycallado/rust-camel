# Proposal: tokio-features-per-crate

## Why

The workspace declares `tokio = { version = "1", features = ["full"] }`
(`Cargo.toml:152`). Every member whose manifest says `tokio.workspace = true`
inherits those features verbatim through **workspace dependency inheritance**
(even in isolated `cargo check -p` builds), and *feature unification* inside
each package graph hides the rest: a crate can compile while its manifest
declares none of the features its code uses. Lean builds of kernel crates
cannot be proven and feature ownership is implicit. Removing the root
features forces every member to declare what its code requires.

Bd: rc-kbu4x.1 (child of rc-kbu4x).

## What Changes

- Workspace `tokio` dependency keeps `version = "1"` but drops
  `features = ["full"]`. The root keeps no features unless the audit proves a
  member needs one it cannot declare.
- **Every non-example member that declares tokio** (63 at dispatch; 42 bare
  inheritors + 21 with explicit sets) gets an audited declaration: features
  derived from that crate's own source via the API→feature mapping in
  design.md — not from the spike's 12-name list, and not from what compiles.
  Bare inheritors (incl. `camel-cli`, `camel-core`) get the derived set;
  existing explicit sets are verified against source and corrected if wrong.
  Kernel crates (`camel-api`, `camel-core`, `camel-component-api`,
  `camel-processor`) additionally get the ticket's source-grep proof
  (`tokio::{spawn,time,sync,select,io,fs,net}`).
- `camel-cli` opts into `full` explicitly — the one deliberate `full`,
  prescribed by the parent epic — so the shipped default flavor's resolved
  tokio set is unchanged; the golden fixture
  `crates/camel-cli/tests/fixtures/default-deptree.txt` must not move.
- **Examples**: 107 of 108 example members declare tokio, and all 107
  inherit the workspace `full` today. Each keeps its effective current set
  by declaring `full` in its own manifest: the 75 bare inheritors get
  `features = ["full"]` added on that same line; the 20 explicit non-`full`
  examples get `"full"` appended to their existing list (no feature-name
  substitution). The 12 examples that already declare `full` and the 1
  tokio-less example are untouched. The 3 `benchmarks/` members pin `tokio`
  directly, already declare explicit sets, and are untouched.
- No runtime behaviour change, no dependency add/remove, no tokio version
  change, no feature-name substitution.

Affected crates: workspace root manifest; the 63 tokio-declaring
non-example members; 95 example manifests (feature-list addition only);
AGENTS.md `## COMPONENT LANES` only if a touched crate lacks a required
lane row. Docs: none state a workspace tokio policy
(`docs/src/getting-started/installation.md:43` is downstream-user guidance
and stays accurate).

## Acceptance criteria

- The **resolved record set** of the shipped closure is identical before vs
  after: both sides run
  `CARGO_TERM_COLOR=never cargo tree -p camel-cli -e features,no-dev --locked --prefix none`
  with the same lockfile/toolchain, then compare after the golden pipeline's
  normalization (strip ANSI, ` (/path)`, ` (*)`/` [*]`; canonicalize
  ` vX.Y.Z` to ` v*`; `LC_ALL=C sort -u`). Attribution-only differences
  (which dependent enables a feature) are listed and explained separately;
  a resolved-record difference fails the change.
- `cargo test -p camel-cli --test feature_profiles default_closure_matches_golden`
  passes without regenerating the fixture.
- Ticket AC 7, explicit flavor checks: `cargo check -p camel-cli
  --no-default-features --features flavor-slim` passes; `--features
  flavor-full` likewise where the host can build it (otherwise CI-owned).
- Per-crate proof for **every non-example member that declares tokio** (the
  audited 63 at dispatch — changed or not; an unedited manifest still loses
  the inherited `full`; rc-kbu4x.1 AC 4): `cargo check -p <crate>
  --all-targets` plus `cargo test -p <crate> --doc --locked`. Where the host
  cannot build librdkafka, `camel-component-kafka` is CI-owned (CI's
  `cargo clippy -p camel-component-kafka --all-targets`). Per-crate checks
  alone cannot prove feature ownership (unification inside the package graph
  hides omissions) — the declarations are derived from source grep and the
  audit must show the grep coverage; per-crate checks then prove the
  declared sets are sufficient. The park report names the rc-kbu4x.1 AC 3
  items individually: `camel-api` doctests, `camel-component-http` tests,
  `camel-component-api` `test-support`, `camel-cli` `parking_lot` (golden).
- `cargo check --workspace` passes.
- No manifest leaves a bare workspace-inherited tokio declaration except
  members whose audit finds no feature usage beyond `default` (if any, each
  is listed by name in the park report and one follow-up bd issue records
  them). Every example member that declares tokio lists `full`.
- Touched crates with integration surfaces run their AGENTS.md lane entries
  (the ticket names `camel-bridge`, `camel-lsp`, `camel-template`).
- AGENTS.md quality gates and `bash scripts/gates-local.sh` exit 0.

## Risk budget

Acceptable: a member needs a feature beyond the spike's prediction (the
audit allows adding exactly what its source requires); example/benchmark
manifests get `features = ["full"]` where they currently inherit it; stale
comments in touched manifests are corrected.
Out of bounds: changing runtime behaviour, adding/removing dependencies,
switching feature names to alternatives, regenerating the golden fixture,
editing CI workflows or `.opencode/*`. If the shipped closure's resolved
record set moves unexplained, the change fails and stops.
