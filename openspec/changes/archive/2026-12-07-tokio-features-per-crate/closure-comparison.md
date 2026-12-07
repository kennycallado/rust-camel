# Closure comparison — tokio-features-per-crate

Evidence for Task 3.2 (proposal AC 1, AC 2; mission-order deliverable 4 and 5).
Captures: `/home/shared/tmp/tokio-features-per-crate/` (before = dispatch-time
tree at `2b8f4a6ef`; after = this branch at `8422a03e6`, all manifests
committed).

## Verdict: the shipped closure did not move

| oracle | result |
|---|---|
| Normalized resolved-record set (`-e features,no-dev --locked --prefix none`, bilateral golden normalization: strip ANSI, ` (/path)`, ` (*)`/` [*]`, canonicalize ` vX.Y.Z`→` v*`, `LC_ALL=C sort -u`) | **identical** — 2628 == 2628 records, `diff` empty (`closure-set-diff.txt` is 0 lines) |
| `cargo test -p camel-cli --test feature_profiles default_closure_matches_golden` | **PASS** (`test result: ok. 1 passed`), fixture `crates/camel-cli/tests/fixtures/default-deptree.txt` **unmodified** (`git diff --quiet` clean) — never regenerated |
| `cargo check --workspace` | exit 0 (5m07s) |
| Example spot-checks (`cargo tree -p <p> -e features --locked`) | `rabbitmq-example`, `aggregator`, `showcase`: each resolves `tokio feature "full"` (1 edge each) from its **own** manifest declaration |

## The explained attribution move

The **only** difference between the raw before/after captures is attribution
(who declares the tokio features), not resolution (which features tokio
resolves):

- `tokio feature "full"` ownership: **before = 49 workspace members**, each
  showing the edge only through workspace dependency inheritance from the root
  `tokio = { version = "1", features = ["full"] }` (camel-api, camel-auth,
  camel-bean, camel-bundles, camel-core, camel-config, camel-processor, all
  camel-component-*, camel-lsp, camel-master, camel-otel, camel-template,
  camel-xj, camel-xslt, camel-integration-test, camel-health,
  camel-language-js/minijinja/rhai, camel-platform-kubernetes,
  camel-prometheus, camel-redis-repo);
  **after = exactly 1: `camel-cli`**, the deliberate explicit
  `tokio = { workspace = true, features = ["full"] }` prescribed by the parent
  epic and blessed design (`The one deliberate "full"`).
- Third-party tokio-feature edges (fs, io-util, net, mio, socket2, …) are
  unchanged — they were, and remain, implied by `full`; the normalized record
  set proves the resolved set (`tokio feature "bytes"|"default"|"fs"|
  "full"|"io-std"|"io-util"|"libc"|"macros"|"mio"|"net"|"parking_lot"|
  "process"|"rt"|"rt-multi-thread"|"signal"|"signal-hook-registry"|"socket2"|
  "sync"|"test-util"|"time"|"tokio-macros"`) is identical on both sides.

## Conclusion

Every tokio feature the shipped `camel-cli` closure resolves today is exactly
the set it resolved before the change. The inherited attribution (49 members
relying on the root declaration) became explicit ownership (each member
declares its own set; camel-cli declares `full`). This is the change working
as designed; an unexplained resolved-set move would have failed the mission.
