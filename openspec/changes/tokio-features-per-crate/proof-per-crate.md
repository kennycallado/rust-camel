# Per-crate proof — Task 3.1

Worktree: `/home/shared/rust-camel-worktrees/tokio-features-per-crate`
(branch `feature/tokio-features-per-crate`, post-Task-2 manifests).
Target dir: `/home/shared/tmp/tokio-features-per-crate/target`, `TMPDIR=/tmp`,
toolchain `stable` (rust-toolchain.toml). Date: 2026-12-06.

Commands per crate (63 non-example tokio declarers, audit.md
§"Non-example tokio declarers"):

1. `cargo check -p <crate> --all-targets`
2. `cargo test -p <crate> --doc --locked`

Raw logs: `/home/shared/tmp/tokio-features-per-crate/logs/<crate>.{check,doc}.log`.
Raw exit-code TSV: `/home/shared/tmp/tokio-features-per-crate/proof-results.tsv`
(last run per crate wins; corrected crates were re-run).

## Table (63 rows)

| crate | check | doc | notes | ticket |
|---|---|---|---|---|
| `camel-api` | 0 | 0 | `--doc` ran the `body.rs` doctests (`StreamBody` ok; `Body::materialize` is `ignored` by design). | TICKET-AC3 (doctests) |
| `camel-auth` | 0 | 0 |  |  |
| `camel-bean` | 0 | 0 |  |  |
| `camel-bench` | 0 | 0 |  |  |
| `camel-bridge` | 0 | 0 |  |  |
| `camel-builder` | 0 | 0 |  |  |
| `camel-bundles` | 0 | 0 |  |  |
| `camel-cli` | 0 | 0 | Doctests green. `parking_lot` is proven by the Task 3.2 golden closure (oracle fixture), not by this sweep. | TICKET-AC3 (parking_lot, golden; Task 3.2) |
| `camel-component-api` | 0 | 0 | `--all-targets` compiles `tests/traced_log_capture.rs`, which imports `test_support`; `--features test-support` re-check is a no-op (already unified on via the path self dev-dep, `Cargo.toml:52`). | TICKET-AC3 (test-support) |
| `camel-component-container` | 0 | 0 |  |  |
| `camel-component-controlbus` | 0 | 0 |  |  |
| `camel-component-cron` | 0 | 0 |  |  |
| `camel-component-cxf` | 0 | 0 |  |  |
| `camel-component-direct` | 0 | 0 |  |  |
| `camel-component-exec` | 0 | 0 |  |  |
| `camel-component-file` | 0 | 0 |  |  |
| `camel-component-grpc` | 0 | 0 |  |  |
| `camel-component-http` | 0 | 0 | `--all-targets` compiles `tests/**`; the existing lane row `cargo test -p camel-component-http` ran green (see Lane coverage). | TICKET-AC3 (tests) |
| `camel-component-jms` | 0 | 0 |  |  |
| `camel-component-kafka` | 0 | 0 | Compiled locally (librdkafka built on this host); real exit codes, no CI-OWNED needed. |  |
| `camel-component-keycloak` | 0 | 0 |  |  |
| `camel-component-llm` | 0 | 0 |  |  |
| `camel-component-log` | 0 | 0 |  |  |
| `camel-component-mail` | 0 | 0 |  |  |
| `camel-component-mcp` | 0 | 0 |  |  |
| `camel-component-mock` | 0 | 0 | CORRECTION: `rt-multi-thread` added to `[dependencies]` (see below); re-run green. |  |
| `camel-component-mqtt` | 0 | 0 |  |  |
| `camel-component-opensearch` | 0 | 0 |  |  |
| `camel-component-rabbitmq` | 0 | 0 |  |  |
| `camel-component-redis` | 0 | 0 |  |  |
| `camel-component-seda` | 0 | 0 |  |  |
| `camel-component-sql` | 0 | 0 |  |  |
| `camel-component-stream` | 0 | 0 |  |  |
| `camel-component-surrealdb` | 0 | 0 |  |  |
| `camel-component-timer` | 0 | 0 |  |  |
| `camel-component-validator` | 0 | 0 |  |  |
| `camel-component-wasm` | 0 | 0 |  |  |
| `camel-component-ws` | 0 | 0 |  |  |
| `camel-config` | 0 | 0 |  |  |
| `camel-core` | 0 | 0 |  |  |
| `camel-dsl` | 0 | 0 | First run failed 101 via its dev-dep `camel-component-mock` (`block_in_place` needs `rt-multi-thread`); green after the mock correction. `camel-dsl` itself needed no change. |  |
| `camel-fake-bridge` | 0 | 101 | check green. `--doc` exits 101 structurally: bin-only package (`bin` + `custom-build` targets, no lib) — "no library targets found". Invariant to feature declarations; tracked as rc-kxl72 (pre-existing/not-applicable, does not block). |  |
| `camel-function` | 0 | 0 |  |  |
| `camel-health` | 0 | 0 |  |  |
| `camel-integration-test` | 0 | 0 |  |  |
| `camel-language-api` | 0 | 0 |  |  |
| `camel-language-js` | 0 | 0 |  |  |
| `camel-language-jsonpath` | 0 | 0 |  |  |
| `camel-language-minijinja` | 0 | 0 |  |  |
| `camel-language-rhai` | 0 | 0 |  |  |
| `camel-language-simple` | 0 | 0 |  |  |
| `camel-language-xpath` | 0 | 0 |  |  |
| `camel-lsp` | 0 | 0 |  |  |
| `camel-master` | 0 | 0 |  |  |
| `camel-otel` | 0 | 0 |  |  |
| `camel-platform-kubernetes` | 0 | 0 |  |  |
| `camel-processor` | 0 | 0 |  |  |
| `camel-prometheus` | 0 | 0 |  |  |
| `camel-redis-repo` | 0 | 0 |  |  |
| `camel-template` | 0 | 0 |  |  |
| `camel-test` | 0 | 0 |  |  |
| `camel-xj` | 0 | 0 |  |  |
| `camel-xslt` | 0 | 0 |  |  |

## Mid-sweep declaration corrections

One correction. It was found by a *dependent* crate's check, which is why the
crate's own two commands were green before the fix (its `[dev-dependencies]`
unified `rt-multi-thread` in).

1. **`camel-component-mock`: `rt-multi-thread` added to `[dependencies]`.**
   - Trigger: `cargo check -p camel-dsl --all-targets` (and its `--doc` run)
     exited 101:
     `error[E0425]: cannot find function block_in_place in module tokio::task`
     at `crates/components/camel-mock/src/inner.rs:196`, with the note
     `the item is gated behind the rt-multi-thread feature`.
   - Diagnosis: the audit's API mapping treated `tokio::task::block_in_place`
     as `rt`; the function is actually cfg-gated on `rt-multi-thread`. It is
     non-test code in the mock lib, so `camel-dsl` (dev-dep on
     `camel-component-mock`) built it without `rt-multi-thread`.
   - Fix: `[dependencies]` of `camel-component-mock` now
     `features = ["macros", "rt", "rt-multi-thread", "sync", "time"]`.
     No other crate was affected (`camel-xj`, `camel-test`, and the mock's own
     `[dev-dependencies]` already declared `rt-multi-thread`).
   - `audit.md` row updated (non-test hits, derived `[dependencies]`,
     deviations) and a §"Mid-sweep declaration corrections" section added.
   - Re-runs: `camel-component-mock` 0/0, `camel-dsl` 0/0.

## Not-applicable and CI-owned outcomes

- **`camel-fake-bridge` doc command — pre-existing / not applicable.**
  `cargo test -p camel-fake-bridge --doc --locked` exits 101 with
  `error: no library targets found in package camel-fake-bridge`. The package
  declares only `bin` and `custom-build` targets (verified with
  `cargo metadata --no-deps`); a doctest target cannot exist. The outcome is
  invariant to tokio feature declarations and reproduces on any baseline.
  Recorded as the real exit code with this explanation; bd `rc-kxl72`
  (`discovered-from:rc-kbu4x.1`) tracks it. It is not a feature gap and does
  not block.
- **`camel-component-kafka` — real local exit codes (no `CI-OWNED`).**
  `librdkafka` built on this host; `check` and `--doc` both exited 0, so no
  CI-owned marking was needed.

## Lane coverage for touched declarers (step 4)

Touched set: `git diff --name-only $(git merge-base HEAD main)` yields 54
member manifests under `crates/**` (plus the root `Cargo.toml` and 95
`examples/**` manifests, which are not non-example declarers). Mapped to
`AGENTS.md ## COMPONENT LANES` rows the way `scripts/gates-local.sh` does
(metadata targets + `tests/**/*.rs` on disk):

- 38 touched crates already had at least one lane row.
- 16 touched crates had NO lane row:
  - **Integration surface (`tests/**/*.rs`) — 10 crates, rows added and run:**
    `camel-bridge`, `camel-component-keycloak`, `camel-component-log`,
    `camel-component-mqtt`, `camel-component-timer`, `camel-function`,
    `camel-language-minijinja`, `camel-lsp`, `camel-master`, `camel-template`.
  - **No integration surface — 6 crates**, NO LANE notice only, no row, no
    block: `camel-bench`, `camel-component-controlbus`, `camel-component-cron`,
    `camel-component-direct`, `camel-component-stream`, `camel-health`.
- Dispatch expected 12 NO-LANE crates with a surface; the difference is
  `camel-bean` and `camel-component-exec`, which this change did not modify
  (their declarations already matched the derived sets), so they are not
  touched and need no row from this mission.

Rows added to `AGENTS.md` (sibling style, appended, no reordering) and their
exit codes:

| lane row | mode | exit |
|---|---|---|
| `cargo test -p camel-bridge` | local | 0 |
| `cargo test -p camel-component-keycloak` | local | 0 |
| `cargo test -p camel-component-log` | local | 0 |
| `cargo test -p camel-component-mqtt` | local | 0 |
| `cargo test -p camel-component-timer` | local | 0 |
| `cargo test -p camel-language-minijinja` | local | 0 |
| `cargo test -p camel-lsp` | local | 0 |
| `cargo test -p camel-master` | local | 0 |
| `cargo test -p camel-template` | local | 0 |
| `cargo test -p camel-function --features runner-tests` | docker | 0 (protocol.rs 15 passed; ungated contracts/hot_reload/lifecycle suites also ran green; `deno` present) |
| `cargo test -p camel-function --features docker-tests` | docker | 0 (docker.rs 5 passed plus lifecycle.rs 12 ungated; docker present) |

`camel-function`'s two rows are `docker` mode per the Task 3.1 directive:
`protocol.rs` spawns `deno` (`runner-tests`) and `docker.rs` spawns `docker`
(`docker-tests`); those two suites are the gated ones, while the ungated
`contracts`/`hot_reload`/`lifecycle` suites (39 tests) run in every
invocation. A default-features `local` row would run the ungated suites but
skip both gated ones. Both rows were actually run on this host with Docker
and `deno` available, not skipped.
Every other new row runs its full default-features suite; none of those crates
gates its `tests/**` behind a feature.

Lane-table integrity: `bash scripts/gates-lanes-test.sh` → 56/56 cases green
(exit 0), so the appended rows parse under the real lane phase.

## TICKET-AC3 rows (rc-kbu4x.1 AC 3)

- **`camel-api` doctests — `TICKET-AC3 (doctests)`** — `cargo test -p
  camel-api --doc --locked` exit 0; the run compiled and executed the
  `body.rs` doctests (`body::StreamBody (line 46) ... ok`;
  `body::Body::materialize` is marked `ignored` in source). Log:
  `logs/camel-api.doc.log`.
- **`camel-component-http` tests — `TICKET-AC3 (tests)`** — `cargo check -p
  camel-component-http --all-targets` exit 0 compiles `tests/**`; the
  existing lane row `cargo test -p camel-component-http` was executed and
  exited 0. Log: `logs/lane-camel-component-http.log`.
- **`camel-component-api` `test-support` — `TICKET-AC3 (test-support)`** —
  `cargo check -p camel-component-api --all-targets` exit 0 compiles
  `tests/traced_log_capture.rs`, which imports
  `camel_component_api::test_support::log_capture::traced`, so the gated
  `test_support` module is built. Corroboration: an explicit
  `cargo check -p camel-component-api --features test-support --all-targets`
  exited 0 without recompiling (0.27 s), i.e. the feature was already
  unified on via the path self dev-dep (`Cargo.toml:52`). Log:
  `logs/ac3-component-api-test-support.log`.
- **`camel-cli` `parking_lot` (golden) — `TICKET-AC3 (parking_lot, golden;
  Task 3.2)`** — proven by the Task 3.2 golden closure (oracle fixture
  contains `tokio feature "parking_lot"`), not by a per-crate command. This
  row only tags the requirement.

## `per-crate-proof-complete` assertion

- Rows in the table above: **63** (one per non-example tokio declarer).
- Exit-code cells: 125 numeric + 1 explained non-zero
  (`camel-fake-bridge` doc 101, structural/not-applicable, bd `rc-kxl72`).
- Unexplained failures: **0**.
- `CI-OWNED` markers: **0** (kafka compiled locally).
- Mid-sweep corrections: **1** (`camel-component-mock` `rt-multi-thread`),
  documented here and in `audit.md`.
