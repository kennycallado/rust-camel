# Design: tokio-features-per-crate

## Approach

Manifest-only change. Three steps:

1. **Before-oracle (captured, done at dispatch).**
   `cargo tree -p camel-cli -e features,no-dev --locked --prefix none` and the
   same with `-e features` filtered to tokio lines are saved under
   `/home/shared/tmp/tokio-features-per-crate/before-*.txt`.
2. **Audit, then edit.** Enumerate the audited population from
   `cargo metadata --no-deps` at execution time (dispatch measurement: 184
   members = 108 examples + 3 benchmarks + 73 others; 63 non-example members
   declare tokio, 42 of them bare). For every member that declares tokio,
   derive the required feature set from that crate's source (API→feature
   mapping below), edit the manifest, and prove it (proof protocol below).
   Examples get the mechanical bulk edit: every tokio-declaring example
   ends up declaring `full` (bare lines gain it, explicit non-`full` lines
   gain it appended). Benchmarks are untouched.
3. **Closure proof.** Re-run the oracle invocations; compare the resolved
   record sets bilaterally (golden pipeline normalization). Then run the
   golden test unregenerated.

### Probe log (oracle semantics, probed 2026-12-06)

`crates/camel-cli/tests/feature_profiles.rs` compares the oracle output as a
sorted, deduplicated set of flat lines of two shapes: `<pkg> v<ver>` and
`<pkg> feature "<name>"` — no attribution edges. Consequence: attribution may
move (today `camel-api → tokio feature "full"` exists only through workspace
dependency inheritance; after the change `camel-cli` enables it explicitly).
The raw before/after captures will differ on attribution lines — an
**explained move**; the resolved record set is what must be, and will be
proven, identical. The golden test cannot substitute for the bilateral
comparison (it filters language-feature lines). Known harmless wrinkle: the
closure contains `tokio feature "test-util"` although dev edges are hidden —
the enabler is a non-dev edge (`genai v0.6.5` declares tokio `test-util`),
which this change does not touch; identical on both sides.

**Terminology.** *Workspace dependency inheritance*: `tokio.workspace = true`
inherits the root declaration's features verbatim, even in isolated builds.
*Feature unification*: graph-wide merging of features across the resolved
graph within one build — it hides missing per-crate declarations even under
`cargo check -p`, which is why declarations are derived from source grep and
checks only prove sufficiency.

### The one deliberate "full"

`camel-cli` declares `tokio = { workspace = true, features = ["full"] }`.
Justification: parent-epic prescription; the golden fixture contains
`tokio feature "full"`; shipped flavors must keep their exact tokio set
(flavors differ in camel features, not tokio — `full` is declared
unconditionally). The workspace root keeps NO tokio features unless the
audit proves a member needs one it cannot declare (none known; the audit
must state the conclusion explicitly). Pre-existing explicit `full` in
dev-dependencies (8 crates at dispatch: `camel-bean`,
`camel-component-exec`, `camel-component-llm`, `camel-component-mail`,
`camel-component-opensearch`, `camel-component-rabbitmq`,
`camel-component-sql`, `camel-component-surrealdb`; `camel-bean` declares
`full` alone, the other seven pair it with `test-util`) is verified and
left as-is; no non-example member has `full` in `[dependencies]`.

### Audit method (API → feature mapping)

Derive from the crate's own source; never copy another crate's list.
- `tokio::net`, `TcpListener/Stream`, `UdpSocket` → `net`
- `tokio::fs` (camel-core `src/cache/disk_offload.rs:80` is a known user; the
  module is not target-gated, `crates/camel-core/src/cache/mod.rs:6`) → `fs`,
  declared in `[dependencies]`. The ticket's "camel-core fs/DiskPayloadStore
  target gating" resolves to no gating: no member uses a target-specific
  tokio table today and wasm is a ticket non-goal.
- `tokio::process` → `process`
- `tokio::io::stdin/stdout/stderr` → `io-std`; `AsyncReadExt`/`AsyncWriteExt`/
  `AsyncBufReadExt` on tokio types → `io-util` (always declared when used —
  never "already pulled by something else")
- `#[tokio::test]` → `macros` + `rt` (plus `rt-multi-thread` with
  `flavor = "multi_thread"`); `#[tokio::main]` → `macros` +
  `rt-multi-thread` (default multi-thread flavor; `flavor = "current_thread"`
  needs only `rt`); `tokio::select!`/`join!`/`try_join!` → `macros`. Doctests
  and `#[cfg(test)]` code count as source (`camel-api/src/body.rs:53` is a
  plain `#[tokio::main]`; `camel-language-rhai/src/lib.rs:2647` is a
  `multi_thread` test).
- `Builder::new_multi_thread`, `Runtime::new()` (multi-thread scheduler is
  the tokio-1.x default) → `rt-multi-thread`; `Builder::new_current_thread`
  → `rt`; `tokio::spawn`, `tokio::task::*`, `block_on` → `rt`
- `tokio::time::*` → `time`; `tokio::sync::*` → `sync`; `tokio::signal` →
  `signal`; `tokio::sync::parking_lot` types → `parking_lot` (only where used)
- Dependencies and dev-dependencies are audited separately. A feature used
  only by test code (`#[cfg(test)]`, `tests/`, doctests, benches) goes to
  `[dev-dependencies]`, with `test-util` where pause/auto-advance is used.
  Every other usage, including code behind `#[cfg(feature = "...")]`, is
  declared unconditionally in `[dependencies]`. No new crate feature and no
  feature-forwarding entry is added.
- Kernel crates get an explicit source-grep proof:
  `grep -rE 'tokio::(spawn|time|sync|select|io|fs|net)'` over
  `camel-api`, `camel-core`, `camel-component-api`, `camel-processor`, with
  declared features required to cover every hit.
- Stale comments that reference the workspace `full` in touched manifests
  are corrected (known: `camel-cli/Cargo.toml:147`,
  `camel-integration-test/Cargo.toml:96-97`, `camel-rabbitmq/Cargo.toml:52-53`).

### Proof protocol (per non-example member that declares tokio — changed or not)

1. `cargo check -p <crate> --all-targets` (lib/bins/tests/benches/examples
   of that crate — catches dev-dependency gaps such as the known
   `camel-component-http` tests gap and the `camel-component-api`
   `test-support` surface).
2. `cargo test -p <crate> --doc --locked` (runs doctests; `--no-run` is
   invalid with `--doc`).
3. Touched crates with integration surfaces run their AGENTS.md lane
   entries; if a touched crate lacks a lane row and has an integration
   surface, add the row to AGENTS.md `## COMPONENT LANES` (AGENTS.md is not
   in the order's do-not-touch list; `.opencode/*` and CI workflows stay
   untouched).
4. Coverage record: for each member, the grep hits and the declared features
   covering them go into the park report (before/after table).

## Affected crates

- Workspace root `Cargo.toml`: drop `features = ["full"]`.
- 63 non-example tokio-declaring members (42 bare inheritors — incl.
  `camel-cli`, `camel-core`, `camel-bench`, `camel-component-kafka` — get
  derived sets; 21 explicit sets verified against source). Members left
  bare after audit are listed by name in the park report with one follow-up
  bd issue.
- 95 example manifests (feature-list addition only): 75 bare
  `tokio.workspace = true` lines gain `features = ["full"]`; the 20 explicit
  non-`full` examples gain `"full"` appended. Untouched: the 12 examples that
  already declare `full`, the 1 tokio-less example, the 3 benchmark members
  (they pin `tokio` directly). An explicit example is not self-sufficient
  today: 12 of the 20 call `tokio::signal::ctrl_c()` while declaring only
  `["rt-multi-thread", "macros"]` (for example
  `examples/rabbitmq-example/src/main.rs:97`, manifest line 16), and no
  third-party crate in their graphs enables tokio `signal`.
- AGENTS.md `## COMPONENT LANES`: only if a touched crate needs a row.
- Docs: none state a workspace tokio policy.

## Architecture boundaries

Build hygiene only. No `.rs` file changes, no runtime/DSL/component/service
boundary moves, no dependency graph change, no tokio version change. The
only code-visible surface is build configuration.

## Alternatives considered

- Keep workspace `full` and document it: rejected — hides feature ownership,
  the epic's premise.
- Scope the audit to the spike's 12-name list: rejected — the list is what
  `check -p` caught, not what the code uses; the ticket demands
  source-derived declarations for every tokio-declaring member.
- Derive camel-cli's exact set instead of explicit `full`: rejected — moves
  the shipped closure and forces fixture regeneration, both banned.
- Feature-name substitutions: banned by the mission order.
- Leave the explicit examples untouched: rejected — they lose the inherited
  `full` too; 12 call `tokio::signal::ctrl_c()` with only
  `["rt-multi-thread", "macros"]` declared and nothing else in their graphs
  enables `signal`, so `cargo run -p rabbitmq-example`
  (`docs/src/components/rabbitmq.md:250`) would stop compiling.
- Durable guard (xtask lint against featureless tokio inheritance): follow-up
  bd issue, not this change.
