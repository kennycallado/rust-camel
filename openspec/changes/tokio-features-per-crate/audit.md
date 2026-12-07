# Per-crate tokio feature audit

Task 1.1 evidence for the `tokio-features-per-crate` change. This document
records the source-derived target feature set for every workspace member that
declares `tokio`, the crate-local grep evidence behind each set, the kernel
grep proof, and the example-population classes. **No manifest or source file
was edited to produce it.**

Worktree: `/home/shared/rust-camel-worktrees/tokio-features-per-crate`
(branch `feature/tokio-features-per-crate`).

Raw evidence (outside the repo):

- `/home/shared/tmp/tokio-features-per-crate/raw-audit/metadata.json` — `cargo metadata --format-version 1 --no-deps`.
- `/home/shared/tmp/tokio-features-per-crate/raw-audit/enumeration.txt` — population enumeration.
- `/home/shared/tmp/tokio-features-per-crate/raw-audit/all-hits.txt` — every classified hit line (file:line, location class, features, text).
- `/home/shared/tmp/tokio-features-per-crate/raw-audit/api-hits.txt` — per-crate API-family hit listing.
- `/home/shared/tmp/tokio-features-per-crate/raw-audit/kernel-grep.txt` — byte-exact `kernel-grep` output.
- `/home/shared/tmp/tokio-features-per-crate/raw-audit/audit-data.json` — machine-readable form of this table.

## Method

1. Population from `cargo metadata --format-version 1 --no-deps`: 184 members
   (108 `examples/`, 3 `benchmarks/`, 73 others). 63 non-example members
   declare `tokio` in `[dependencies]` or `[dev-dependencies]`; 42 of them
   carry at least one featureless (`tokio.workspace = true` /
   `tokio = { workspace = true }`) declaration; 21 are fully explicit.
   The 3 `benchmarks/` members pin `tokio` directly and are outside the
   population.
2. Each crate directory was grepped for `tokio::(fs|process|net|signal|time|
   sync|spawn|task|io|runtime)`, `tokio::(select|join|try_join)!`,
   `#[tokio::(main|test)`, `tokio::sync::parking_lot` (`parking_lot`),
   `tokio::pin!`, and `tokio::task_local!`.
3. Hits are split by location: `src/` code outside a `#[cfg(test)]` region
   (non-test), `#[cfg(test)]` code inside `src/` (inline or crate-local
   `#[path]` test module; module-inclusion graph resolved transitively),
   `tests/`, `benches/`, and fenced doctest code in `///`/`//!` comments.
   Plain comments and prose mentions are **not** usage and do not count.
   One supplementary scan catches type-imported calls that do not repeat the
   `tokio::` prefix (`use tokio::runtime::Runtime;` then `Runtime::new()`;
   `JoinSet::new()`; `JoinHandle::abort_handle()`; `RuntimeFlavor::*`), but
   only when the file imports the type from tokio. These hits are listed in
   the per-crate evidence under the heading `Type-imported call hits:`.
4. API-to-feature mapping (design.md): `tokio::net`→`net`; `tokio::fs`→`fs`;
   `tokio::process`→`process`; `io::stdin/stdout/stderr`→`io-std`;
   `io::Async*Ext`/`BufReader`/`duplex`/`split`/...→`io-util`;
   `tokio::time`→`time`; `tokio::sync`→`sync`; `tokio::signal`→`signal`;
   `sync::parking_lot`→`parking_lot`+`sync`; `tokio::spawn`/`task`/`task_local!`
   /`block_on`→`rt`; `Runtime::new()`/`Builder::new_multi_thread`→`rt-multi-thread`;
   `Builder::new_current_thread`→`rt`; `select!`/`join!`/`try_join!`→`macros`;
   `#[tokio::main]`→`macros`+`rt-multi-thread` (default flavor) or `+rt`
   (`flavor = "current_thread"`); `#[tokio::test]`→`macros`+`rt`
   (+`rt-multi-thread` for `multi_thread`/`worker_threads`);
   `pause`/`advance`/`resume`/`start_paused`/`auto_advance`→`test-util`;
   `tokio::pin!`→no feature.
5. `[dependencies]` gets the features used by non-test code; `[dev-dependencies]`
   gets test-only features not already enabled by `[dependencies]` (the dev
   declaration is additive on top of the normal one). A crate that declares
   `tokio` only in `[dev-dependencies]` gets its whole set there.
6. Deviations against the current declaration are recorded per row; nothing
   was edited. Extra declared features are never removed by this change.

## Non-example tokio declarers

Exactly 63 rows. `non-test hits` are `src/` hits outside `#[cfg(test)]`;
`test-only hits` are `#[cfg(test)]`/`tests/`/`benches/`/doctest hits. Counts
are hit counts per required feature (a hit can require more than one feature).

| crate | manifest | current declaration | non-test hits | test-only hits | derived `[dependencies]` | derived `[dev-dependencies]` | deviations |
|---|---|---|---|---|---|---|---|
| camel-api | `crates/camel-api/Cargo.toml` | `[dependencies]` L26: `tokio = { workspace = true, features = ["sync"] }`<br>`[dev-dependencies]` L43: `tokio = { workspace = true, features = ["macros", "rt", "time"] }` | io-util×1, rt×2, sync×8, time×1 | io-util×7, macros×81, rt×81, rt-multi-thread×1, sync×2, time×8 | `io-util, rt, sync, time` | `macros, rt-multi-thread` | deps missing: io-util, rt, time; dev missing: rt-multi-thread; dev extra (covered by deps): rt, time |
| camel-auth | `crates/services/camel-auth/Cargo.toml` | `[dependencies]` L22: `tokio = { workspace = true, features = ["sync", "time", "net"] }`<br>`[dev-dependencies]` L37: `tokio = { workspace = true, features = ["macros", "rt"] }` | net×1, sync×4, time×1 | macros×121, rt×121, time×10 | `net, sync, time` | `macros, rt` | — |
| camel-bean | `crates/camel-bean/Cargo.toml` | `[dependencies]` L20: `tokio = { workspace = true, features = ["sync"] }`<br>`[dev-dependencies]` L26: `tokio = { workspace = true, features = ["full"] }` | — | macros×12, rt×12 | `—` | `macros, rt` | deps extra (no grep hit): sync; dev extra (no grep hit; pre-existing `full`, verified/left per design.md): full |
| camel-bench | `crates/camel-bench/Cargo.toml` | `[dependencies]` L15: `tokio.workspace = true` | — | rt×10, rt-multi-thread×13, sync×2, time×4 | `—` | `rt, rt-multi-thread, sync, time` | dev missing: rt, rt-multi-thread, sync, time |
| camel-bridge | `crates/services/camel-bridge/Cargo.toml` | `[dependencies]` L15: `tokio = { workspace = true }`<br>`[dev-dependencies]` L43: `tokio = { workspace = true, features = ["test-util"] }` | io-util×6, macros×2, process×15, rt×4, rt-multi-thread×1, time×13 | io-util×7, macros×40, process×10, rt×55, rt-multi-thread×3, time×15, test-util×1 | `io-util, macros, process, rt, rt-multi-thread, time` | `test-util` | deps missing: io-util, macros, process, rt, rt-multi-thread, time |
| camel-builder | `crates/camel-builder/Cargo.toml` | `[dev-dependencies]` L26: `tokio.workspace = true` | — | macros×24, rt×26, rt-multi-thread×4, time×14 | `—` | `macros, rt, rt-multi-thread, time` | dev missing: macros, rt, rt-multi-thread, time |
| camel-bundles | `crates/camel-bundles/Cargo.toml` | `[dependencies]` L24: `tokio.workspace = true` | time×3 | macros×42, rt×42 | `time` | `macros, rt` | deps missing: time; dev missing: macros, rt |
| camel-cli | `crates/camel-cli/Cargo.toml` | `[dependencies]` L47: `tokio.workspace = true`<br>`[dev-dependencies]` L149: `tokio = { workspace = true, features = ["test-util"] }` | io-std×2, macros×6, rt×5, rt-multi-thread×1, signal×9, sync×4, time×18 | macros×223, rt×229, rt-multi-thread×157, sync×5, time×18, test-util×1 | `io-std, macros, rt, rt-multi-thread, signal, sync, time` | `test-util` | deps: Task 2.2 sets explicit `full` (deliberate; design.md §The one deliberate "full") |
| camel-component-api | `crates/components/camel-component-api/Cargo.toml` | `[dependencies]` L22: `tokio.workspace = true` | io-util×1, macros×3, net×1, rt×4, sync×11, time×6 | io-util×2, macros×76, net×1, rt×93, rt-multi-thread×1, sync×9, time×21 | `io-util, macros, net, rt, sync, time` | `rt-multi-thread` | deps missing: io-util, macros, net, rt, sync, time; dev missing: rt-multi-thread |
| camel-component-container | `crates/components/camel-container/Cargo.toml` | `[dependencies]` L18: `tokio = { workspace = true }` | macros×4, time×3 | macros×13, rt×13, sync×4, time×3 | `macros, time` | `rt, sync` | deps missing: macros, time; dev missing: rt, sync |
| camel-component-controlbus | `crates/components/camel-controlbus/Cargo.toml` | `[dependencies]` L18: `tokio = { workspace = true, features = ["sync"] }`<br>`[dev-dependencies]` L25: `tokio = { workspace = true, features = ["macros", "rt"] }` | — | macros×15, rt×15, sync×1 | `—` | `macros, rt, sync` | deps extra (used only in tests): sync; dev missing: sync |
| camel-component-cron | `crates/components/camel-cron/Cargo.toml` | `[dependencies]` L25: `tokio = { workspace = true }` | macros×1, time×1 | macros×10, rt×14, sync×5, time×7 | `macros, time` | `rt, sync` | deps missing: macros, time; dev missing: rt, sync |
| camel-component-cxf | `crates/components/camel-cxf/Cargo.toml` | `[dependencies]` L25: `tokio           = { workspace = true }`<br>`[dev-dependencies]` L43: `tokio = { workspace = true, features = ["rt-multi-thread", "macros", "time", "net"] }` | macros×5, rt×7, sync×12, time×10 | macros×77, net×2, rt×92, rt-multi-thread×4, sync×20, time×54 | `macros, rt, sync, time` | `net, rt-multi-thread` | deps missing: macros, rt, sync, time; dev extra (covered by deps): macros, time |
| camel-component-direct | `crates/components/camel-direct/Cargo.toml` | `[dependencies]` L20: `tokio.workspace = true` | rt×1, time×1 | macros×24, rt×44, sync×6, time×31 | `rt, time` | `macros, sync` | deps missing: rt, time; dev missing: macros, sync |
| camel-component-exec | `crates/components/camel-component-exec/Cargo.toml` | `[dependencies]` L17: `tokio = { workspace = true, features = ["process", "rt", "macros", "time", "io-util", "sync"] }`<br>`[dev-dependencies]` L33: `tokio = { workspace = true, features = ["full", "test-util"] }` | io-util×2, macros×1, process×3, rt×3, sync×2, time×2 | io-util×1, macros×10, rt×10, sync×2, time×3 | `io-util, macros, process, rt, sync, time` | `—` | dev extra (no grep hit; pre-existing `full`, verified/left per design.md): full; dev extra (no grep hit): test-util |
| camel-component-file | `crates/components/camel-file/Cargo.toml` | `[dependencies]` L21: `tokio.workspace = true` | fs×11, io-util×3, macros×2, sync×9, time×18 | fs×12, macros×84, rt×90, sync×28, time×9 | `fs, io-util, macros, sync, time` | `rt` | deps missing: fs, io-util, macros, sync, time; dev missing: rt |
| camel-component-grpc | `crates/components/camel-component-grpc/Cargo.toml` | `[dependencies]` L20: `tokio.workspace = true`<br>`[dev-dependencies]` L47: `tokio.workspace = true` | macros×3, net×5, rt×10, sync×20, time×2 | macros×118, net×18, rt×200, sync×72, time×59 | `macros, net, rt, sync, time` | `—` | deps missing: macros, net, rt, sync, time |
| camel-component-http | `crates/components/camel-http/Cargo.toml` | `[dependencies]` L21: `tokio.workspace = true`<br>`[dev-dependencies]` L58: `tokio = { workspace = true, features = ["test-util"] }` | macros×6, net×9, rt×10, sync×17, time×10 | io-util×4, macros×286, net×51, rt×339, rt-multi-thread×13, sync×89, time×112, test-util×5 | `macros, net, rt, sync, time` | `io-util, rt-multi-thread, test-util` | deps missing: macros, net, rt, sync, time; dev missing: io-util, rt-multi-thread |
| camel-component-jms | `crates/components/camel-jms/Cargo.toml` | `[dependencies]` L21: `tokio           = { workspace = true }` | macros×10, rt×11, sync×11, time×14 | macros×132, net×14, process×2, rt×175, sync×184, time×136 | `macros, rt, sync, time` | `net, process` | deps missing: macros, rt, sync, time; dev missing: net, process |
| camel-component-kafka | `crates/components/camel-kafka/Cargo.toml` | `[dependencies]` L20: `tokio           = { workspace = true }` | macros×1, rt×4, sync×3, time×4 | macros×24, rt×35, sync×4, time×11 | `macros, rt, sync, time` | `—` | deps missing: macros, rt, sync, time |
| camel-component-keycloak | `crates/components/camel-component-keycloak/Cargo.toml` | `[dependencies]` L27: `tokio.workspace = true` | macros×1, time×1 | macros×37, rt×44, sync×9, time×16 | `macros, time` | `rt, sync` | deps missing: macros, time; dev missing: rt, sync |
| camel-component-llm | `crates/components/camel-component-llm/Cargo.toml` | `[dependencies]` L19: `tokio = { workspace = true }`<br>`[dev-dependencies]` L51: `tokio = { workspace = true, features = ["full", "test-util"] }` | rt×2, sync×9, time×10 | macros×223, net×2, rt×241, sync×14, time×44, test-util×19 | `rt, sync, time` | `macros, net, test-util` | deps missing: rt, sync, time; dev extra (no grep hit; pre-existing `full`, verified/left per design.md): full |
| camel-component-log | `crates/components/camel-log/Cargo.toml` | `[dev-dependencies]` L25: `tokio = { workspace = true, features = ["macros", "rt"] }` | — | macros×1, rt×1, sync×1 | `—` | `macros, rt, sync` | dev missing: sync |
| camel-component-mail | `crates/components/camel-mail/Cargo.toml` | `[dependencies]` L22: `tokio               = { workspace = true }`<br>`[dev-dependencies]` L41: `tokio               = { workspace = true, features = ["full", "test-util"] }` | io-util×1, macros×3, net×1, time×10 | io-util×6, macros×152, net×9, rt×168, sync×7, time×50, test-util×82 | `io-util, macros, net, time` | `rt, sync, test-util` | deps missing: io-util, macros, net, time; dev extra (no grep hit; pre-existing `full`, verified/left per design.md): full |
| camel-component-mcp | `crates/components/camel-component-mcp/Cargo.toml` | `[dependencies]` L24: `tokio = { workspace = true }`<br>`[dev-dependencies]` L49: `tokio = { workspace = true, features = ["test-util"] }` | macros×5, net×2, rt×8, sync×12, time×9 | io-util×4, macros×169, net×12, rt×204, sync×30, time×64, test-util×9 | `macros, net, rt, sync, time` | `io-util, test-util` | deps missing: macros, net, rt, sync, time; dev missing: io-util |
| camel-component-mock | `crates/components/camel-mock/Cargo.toml` | `[dependencies]` L22: `tokio.workspace = true`<br>`[dev-dependencies]` L31: `tokio = { workspace = true, features = ["macros", "rt"] }` | macros×1, rt×3, rt-multi-thread×1, sync×2, time×3 | macros×113, rt×114, rt-multi-thread×19, sync×2, time×3 | `macros, rt, rt-multi-thread, sync, time` | `rt-multi-thread` | deps missing: macros, rt, rt-multi-thread, sync, time; dev missing: rt-multi-thread; dev extra (covered by deps): macros, rt; sweep correction 2026-12-06: rt-multi-thread added to `[dependencies]` (`tokio::task::block_in_place` at `src/inner.rs:196`; the API named `rt` in the mapping but is cfg-gated on `rt-multi-thread`) |
| camel-component-mqtt | `crates/components/camel-mqtt/Cargo.toml` | `[dependencies]` L18: `tokio               = { workspace = true }`<br>`[dev-dependencies]` L33: `tokio               = { workspace = true, features = ["test-util", "macros"] }` | macros×4, rt×4, sync×1, time×3 | — | `macros, rt, sync, time` | `—` | deps missing: macros, rt, sync, time; dev extra (covered by deps): macros; dev extra (no grep hit): test-util |
| camel-component-opensearch | `crates/components/camel-opensearch/Cargo.toml` | `[dependencies]` L22: `tokio = { workspace = true, features = ["sync", "time"] }`<br>`[dev-dependencies]` L30: `tokio = { workspace = true, features = ["full", "test-util"] }` | sync×1, time×2 | macros×12, rt×12, sync×3, time×3 | `sync, time` | `macros, rt` | dev extra (no grep hit; pre-existing `full`, verified/left per design.md): full; dev extra (no grep hit): test-util |
| camel-component-rabbitmq | `crates/components/camel-rabbitmq/Cargo.toml` | `[dependencies]` L17: `tokio               = { workspace = true }`<br>`[dev-dependencies]` L54: `tokio = { workspace = true, features = ["full", "test-util"] }` | macros×10, rt×9, sync×4, time×24 | io-util×1, macros×78, net×1, rt×110, sync×19, time×41, test-util×8 | `macros, rt, sync, time` | `io-util, net, test-util` | deps missing: macros, rt, sync, time; dev extra (no grep hit; pre-existing `full`, verified/left per design.md): full |
| camel-component-redis | `crates/components/camel-redis/Cargo.toml` | `[dependencies]` L19: `tokio = { workspace = true }`<br>`[dev-dependencies]` L44: `tokio = { workspace = true, features = ["test-util"] }` | macros×11, rt×8, sync×5, time×18 | io-util×6, macros×313, net×10, rt×361, sync×23, time×131, test-util×18 | `macros, rt, sync, time` | `io-util, net, test-util` | deps missing: macros, rt, sync, time; dev missing: io-util, net |
| camel-component-seda | `crates/components/camel-component-seda/Cargo.toml` | `[dependencies]` L20: `tokio.workspace = true` | macros×3, rt×5, sync×1, time×4 | macros×47, rt×57, time×52 | `macros, rt, sync, time` | `—` | deps missing: macros, rt, sync, time |
| camel-component-sql | `crates/components/camel-sql/Cargo.toml` | `[dependencies]` L28: `tokio = { workspace = true }`<br>`[dev-dependencies]` L43: `tokio = { workspace = true, features = ["full", "test-util"] }` | fs×1, macros×5, rt×1, sync×12, time×20 | macros×108, rt×125, sync×4, time×29, test-util×14 | `fs, macros, rt, sync, time` | `test-util` | deps missing: fs, macros, rt, sync, time; dev extra (no grep hit; pre-existing `full`, verified/left per design.md): full |
| camel-component-stream | `crates/components/camel-stream/Cargo.toml` | `[dependencies]` L20: `tokio.workspace = true`<br>`[dev-dependencies]` L27: `tokio = { workspace = true, features = ["macros", "rt"] }` | io-std×7, io-util×1, macros×1, sync×7 | macros×24, rt×39, sync×23, time×4 | `io-std, io-util, macros, sync` | `rt, time` | deps missing: io-std, io-util, macros, sync; dev missing: time; dev extra (covered by deps): macros |
| camel-component-surrealdb | `crates/components/camel-component-surrealdb/Cargo.toml` | `[dependencies]` L19: `tokio = { workspace = true }`<br>`[dev-dependencies]` L37: `tokio = { workspace = true, features = ["full", "test-util"] }` | macros×1, rt×2, time×9 | macros×16, net×2, rt×18, sync×2, time×8, test-util×4 | `macros, rt, time` | `net, sync, test-util` | deps missing: macros, rt, time; dev extra (no grep hit; pre-existing `full`, verified/left per design.md): full |
| camel-component-timer | `crates/components/camel-timer/Cargo.toml` | `[dependencies]` L20: `tokio.workspace = true` | macros×2, time×3 | macros×10, rt×17, sync×10, time×10 | `macros, time` | `rt, sync` | deps missing: macros, time; dev missing: rt, sync |
| camel-component-validator | `crates/components/camel-validator/Cargo.toml` | `[dependencies]` L30: `tokio = { workspace = true }`<br>`[dev-dependencies]` L54: `tokio = { workspace = true, features = ["test-util"] }` | rt×2, sync×1 | io-util×3, macros×102, net×5, rt×105, rt-multi-thread×5, sync×2, time×23, test-util×2 | `rt, sync` | `io-util, macros, net, rt-multi-thread, test-util, time` | deps missing: rt, sync; dev missing: io-util, macros, net, rt-multi-thread, time |
| camel-component-wasm | `crates/components/camel-component-wasm/Cargo.toml` | `[dependencies]` L28: `tokio.workspace = true`<br>`[dev-dependencies]` L48: `tokio = { workspace = true, features = ["test-util"] }` | macros×10, net×3, rt×6, sync×19, time×4 | io-util×6, macros×122, net×6, rt×127, rt-multi-thread×1, sync×16, time×89, test-util×2 | `macros, net, rt, sync, time` | `io-util, rt-multi-thread, test-util` | deps missing: macros, net, rt, sync, time; dev missing: io-util, rt-multi-thread |
| camel-component-ws | `crates/components/camel-ws/Cargo.toml` | `[dependencies]` L20: `tokio.workspace = true`<br>`[dev-dependencies]` L48: `tokio = { workspace = true, features = ["test-util"] }` | macros×3, net×9, rt×10, sync×5, time×11 | macros×109, net×70, rt×152, rt-multi-thread×1, sync×16, time×107, test-util×10 | `macros, net, rt, sync, time` | `rt-multi-thread, test-util` | deps missing: macros, net, rt, sync, time; dev missing: rt-multi-thread |
| camel-config | `crates/camel-config/Cargo.toml` | `[dependencies]` L35: `tokio.workspace = true`<br>`[dev-dependencies]` L46: `tokio.workspace = true` | rt×1, sync×1 | macros×77, rt×78, time×5 | `rt, sync` | `macros, time` | deps missing: rt, sync; dev missing: macros, time |
| camel-core | `crates/camel-core/Cargo.toml` | `[dependencies]` L34: `tokio.workspace = true`<br>`[dev-dependencies]` L74: `tokio = { workspace = true, features = ["test-util"] }` | fs×15, io-util×1, macros×23, rt×54, sync×20, time×39 | macros×905, rt×997, rt-multi-thread×68, sync×81, time×219, test-util×28 | `fs, io-util, macros, rt, sync, time` | `rt-multi-thread, test-util` | deps missing: fs, io-util, macros, rt, sync, time; dev missing: rt-multi-thread |
| camel-dsl | `crates/camel-dsl/Cargo.toml` | `[dev-dependencies]` L54: `tokio = { workspace = true, features = ["macros", "rt", "net", "time", "io-util"] }` | — | io-util×3, macros×121, net×5, rt×93, sync×6, time×8 | `—` | `io-util, macros, net, rt, sync, time` | dev missing: sync |
| camel-fake-bridge | `crates/camel-fake-bridge/Cargo.toml` | `[dependencies]` L15: `tokio = { workspace = true, features = ["rt-multi-thread", "net", "macros", "signal"] }` | macros×2, net×1, rt-multi-thread×1, signal×4 | — | `macros, net, rt-multi-thread, signal` | `—` | — |
| camel-function | `crates/services/camel-function/Cargo.toml` | `[dependencies]` L17: `tokio = { workspace = true, features = ["sync", "time", "process", "macros", "rt"] }`<br>`[dev-dependencies]` L33: `tokio = { workspace = true, features = ["macros", "rt", "time", "process"] }` | macros×1, net×1, rt×4, sync×2, time×12 | macros×45, rt×47, sync×1, time×5 | `macros, net, rt, sync, time` | `—` | deps missing: net; deps extra (no grep hit): process; dev extra (covered by deps): macros, rt, time; dev extra (no grep hit): process |
| camel-health | `crates/camel-health/Cargo.toml` | `[dependencies]` L18: `tokio.workspace = true` | net×1, rt×2, sync×1, time×5 | macros×29, rt×30, time×1 | `net, rt, sync, time` | `macros` | deps missing: net, rt, sync, time; dev missing: macros |
| camel-integration-test | `crates/camel-integration-test/Cargo.toml` | `[dependencies]` L32: `tokio.workspace = true`<br>`[dev-dependencies]` L100: `tokio = { workspace = true, features = ["test-util"] }` | macros×1, net×3, rt×4, sync×6, time×16 | io-util×11, macros×244, net×10, rt×262, rt-multi-thread×6, sync×21, time×48, test-util×14 | `macros, net, rt, sync, time` | `io-util, rt-multi-thread, test-util` | deps missing: macros, net, rt, sync, time; dev missing: io-util, rt-multi-thread |
| camel-language-api | `crates/languages/camel-language-api/Cargo.toml` | `[dev-dependencies]` L22: `tokio = { workspace = true, features = ["rt", "macros"] }` | — | macros×5, rt×5 | `—` | `macros, rt` | — |
| camel-language-js | `crates/languages/camel-language-js/Cargo.toml` | `[dependencies]` L23: `tokio = { workspace = true, features = ["rt", "time", "macros"] }`<br>`[dev-dependencies]` L29: `tokio = { workspace = true, features = ["rt", "rt-multi-thread", "macros"] }` | rt×1, time×1 | macros×94, rt×93, sync×2 | `rt, time` | `macros, sync` | deps extra (used only in tests): macros; dev missing: sync; dev extra (covered by deps): rt; dev extra (no grep hit): rt-multi-thread |
| camel-language-jsonpath | `crates/languages/camel-language-jsonpath/Cargo.toml` | `[dev-dependencies]` L22: `tokio = { workspace = true, features = ["rt", "macros"] }` | — | macros×30, rt×30 | `—` | `macros, rt` | — |
| camel-language-minijinja | `crates/languages/camel-language-minijinja/Cargo.toml` | `[dependencies]` L22: `tokio = { workspace = true, features = ["rt", "time", "macros", "sync"] }`<br>`[dev-dependencies]` L29: `tokio = { workspace = true, features = ["macros", "rt-multi-thread"] }` | rt×2, time×2 | macros×52, rt×52, sync×2 | `rt, time` | `macros, sync` | deps extra (used only in tests): macros, sync; dev missing: sync; dev extra (no grep hit): rt-multi-thread |
| camel-language-rhai | `crates/languages/camel-language-rhai/Cargo.toml` | `[dependencies]` L20: `tokio = { workspace = true, features = ["rt", "time", "macros"] }` | rt×3, time×3 | macros×226, rt×237, rt-multi-thread×1, sync×3, time×1 | `rt, time` | `macros, rt-multi-thread, sync` | deps extra (used only in tests): macros; dev missing: macros, rt-multi-thread, sync |
| camel-language-simple | `crates/languages/camel-language-simple/Cargo.toml` | `[dev-dependencies]` L24: `tokio = { workspace = true, features = ["rt", "macros"] }` | — | macros×241, rt×242, rt-multi-thread×2, sync×2 | `—` | `macros, rt, rt-multi-thread, sync` | dev missing: rt-multi-thread, sync |
| camel-language-xpath | `crates/languages/camel-language-xpath/Cargo.toml` | `[dev-dependencies]` L25: `tokio = { workspace = true, features = ["rt", "macros"] }` | — | macros×40, rt×40 | `—` | `macros, rt` | — |
| camel-lsp | `crates/camel-lsp/Cargo.toml` | `[dependencies]` L18: `tokio = { workspace = true }`<br>`[dev-dependencies]` L22: `tokio = { workspace = true }` | rt×2, sync×2, time×1 | io-util×51, macros×34, rt×52, time×30 | `rt, sync, time` | `io-util, macros` | deps missing: rt, sync, time; dev missing: io-util, macros |
| camel-master | `crates/components/camel-master/Cargo.toml` | `[dependencies]` L16: `tokio = { workspace = true }` | macros×4, rt×8, sync×6, time×3 | macros×55, rt×65, sync×55, time×9 | `macros, rt, sync, time` | `—` | deps missing: macros, rt, sync, time |
| camel-otel | `crates/services/camel-otel/Cargo.toml` | `[dependencies]` L22: `tokio.workspace = true`<br>`[dev-dependencies]` L36: `tokio = { workspace = true }` | — | macros×20, net×1, rt×23, rt-multi-thread×1, sync×1, time×4 | `—` | `macros, net, rt, rt-multi-thread, sync, time` | dev missing: macros, net, rt, rt-multi-thread, sync, time |
| camel-platform-kubernetes | `crates/platforms/camel-platform-kubernetes/Cargo.toml` | `[dependencies]` L16: `tokio = { workspace = true }`<br>`[dev-dependencies]` L28: `tokio = { workspace = true, features = ["macros", "rt-multi-thread", "test-util"] }` | macros×2, rt×4, sync×1, time×3 | macros×11, rt×11, time×6, test-util×1 | `macros, rt, sync, time` | `test-util` | deps missing: macros, rt, sync, time; dev extra (covered by deps): macros; dev extra (no grep hit): rt-multi-thread |
| camel-processor | `crates/camel-processor/Cargo.toml` | `[dependencies]` L29: `tokio.workspace = true`<br>`[dev-dependencies]` L45: `tokio = { workspace = true, features = ["macros", "rt", "test-util"] }` | macros×5, rt×18, sync×18, time×12 | macros×737, rt×774, rt-multi-thread×27, sync×41, time×109, test-util×7 | `macros, rt, sync, time` | `rt-multi-thread, test-util` | deps missing: macros, rt, sync, time; dev missing: rt-multi-thread; dev extra (covered by deps): macros, rt |
| camel-prometheus | `crates/services/camel-prometheus/Cargo.toml` | `[dependencies]` L20: `tokio.workspace = true` | net×4, rt×2, sync×2, time×1 | macros×29, rt×32, sync×1, time×6 | `net, rt, sync, time` | `macros` | deps missing: net, rt, sync, time; dev missing: macros |
| camel-redis-repo | `crates/services/camel-redis-repo/Cargo.toml` | `[dependencies]` L21: `tokio.workspace = true`<br>`[dev-dependencies]` L28: `tokio = { workspace = true, features = ["test-util"] }` | time×1 | io-util×1, macros×53, net×1, rt×56, time×4, test-util×2 | `time` | `io-util, macros, net, rt, test-util` | deps missing: time; dev missing: io-util, macros, net, rt |
| camel-template | `crates/components/camel-template/Cargo.toml` | `[dependencies]` L17: `tokio = { workspace = true, features = ["rt", "time", "sync", "macros"] }`<br>`[dev-dependencies]` L41: `tokio = { workspace = true, features = ["test-util"] }` | rt×2, time×1 | macros×70, rt×70, rt-multi-thread×22, time×9, test-util×2 | `rt, time` | `macros, rt-multi-thread, test-util` | deps extra (used only in tests): macros; deps extra (no grep hit): sync; dev missing: macros, rt-multi-thread |
| camel-test | `crates/camel-test/Cargo.toml` | `[dependencies]` L30: `tokio = { workspace = true, features = ["test-util"] }` | macros×1, rt×4, rt-multi-thread×1, sync×1, time×6, test-util×3 | fs×5, io-util×6, macros×721, net×23, process×8, rt×806, rt-multi-thread×647, sync×35, time×560, test-util×21 | `macros, rt, rt-multi-thread, sync, test-util, time` | `fs, io-util, net, process` | deps missing: macros, rt, rt-multi-thread, sync, time; dev missing: fs, io-util, net, process |
| camel-xj | `crates/components/camel-xj/Cargo.toml` | `[dependencies]` L15: `tokio = { workspace = true, features = ["sync", "rt", "time", "rt-multi-thread"] }`<br>`[dev-dependencies]` L25: `tokio = { workspace = true, features = ["macros"] }` | rt×5, rt-multi-thread×1, sync×2, time×2 | macros×27, rt×28, rt-multi-thread×13, sync×10, time×5 | `rt, rt-multi-thread, sync, time` | `macros` | — |
| camel-xslt | `crates/components/camel-xslt/Cargo.toml` | `[dependencies]` L27: `tokio = { workspace = true, features = ["sync", "rt"] }` | rt×3, sync×5, time×2 | macros×36, net×1, rt×35, sync×5, time×6 | `rt, sync, time` | `macros, net` | deps missing: time; dev missing: macros, net |

Cross-check against the dispatch measurements: 42 declarers carry at least
one bare declaration and 21 are fully explicit (both match). 33 distinct
crates have non-test `select!`/`join!`/`try_join!` hits: 29
non-kernel, non-`camel-cli` derivers + 3 kernel derivers (`camel-core`,
`camel-component-api`, `camel-processor`) + `camel-cli` (for example
`camel-component-mqtt` `src/consumer.rs:251`). 3 of the 29 already declare
`macros` in `[dependencies]` (`camel-component-exec`, `camel-fake-bridge`,
`camel-function`), so 26 require an addition — that is the dispatch figure.
34 crates carry `macros` in the derived `[dependencies]` column: the 33
derivers plus `camel-test`, which derives `macros` from `#[tokio::main]` at
`src/bin/jms_crash_probe.rs:69`. Kernel note: `camel-api`'s 81 `macros` hits
are all test-only, so its `macros` sits in derived `[dev-dependencies]`, not
deps.

### Declared-but-unused features (reported, not removed)

Features present in a current declaration with no grep hit anywhere, or only
used from test code while declared in `[dependencies]`:

- **camel-bean** — `[dependencies]` no hit: sync; `[dev-dependencies]` no hit: full. Left unchanged.
- **camel-component-controlbus** — `[dependencies]` used only in tests: sync. Left unchanged.
- **camel-component-exec** — `[dev-dependencies]` no hit: full, test-util. Left unchanged.
- **camel-component-llm** — `[dev-dependencies]` no hit: full. Left unchanged.
- **camel-component-mail** — `[dev-dependencies]` no hit: full. Left unchanged.
- **camel-component-mqtt** — `[dev-dependencies]` no hit: test-util. Left unchanged.
- **camel-component-opensearch** — `[dev-dependencies]` no hit: full, test-util. Left unchanged.
- **camel-component-rabbitmq** — `[dev-dependencies]` no hit: full. Left unchanged.
- **camel-component-sql** — `[dev-dependencies]` no hit: full. Left unchanged.
- **camel-component-surrealdb** — `[dev-dependencies]` no hit: full. Left unchanged.
- **camel-function** — `[dependencies]` no hit: process; `[dev-dependencies]` no hit: process. Left unchanged.
- **camel-language-js** — `[dependencies]` used only in tests: macros; `[dev-dependencies]` no hit: rt-multi-thread. Left unchanged.
- **camel-language-minijinja** — `[dependencies]` used only in tests: macros, sync; `[dev-dependencies]` no hit: rt-multi-thread. Left unchanged.
- **camel-language-rhai** — `[dependencies]` used only in tests: macros. Left unchanged.
- **camel-platform-kubernetes** — `[dev-dependencies]` no hit: rt-multi-thread. Left unchanged.
- **camel-template** — `[dependencies]` no hit: sync; `[dependencies]` used only in tests: macros. Left unchanged.

`full` is a meta-feature: it has no single API grep trigger, but the eight
pre-existing `[dev-dependencies]` `full` declarations listed above
(`camel-bean`, `camel-component-exec`, `camel-component-llm`,
`camel-component-mail`, `camel-component-opensearch`,
`camel-component-rabbitmq`, `camel-component-sql`,
`camel-component-surrealdb`) are verified and left as-is per design.md
§"The one deliberate `full`" — `full` covers every derived dev feature for
those crates, so they have no `dev missing`.

## Per-crate hit evidence

Location classes: `cfg-test` = inline `#[cfg(test)]` code or a crate-local
test module included under `#[cfg(test)]`; `tests` = `tests/`; `benches` =
`benches/`; `doctest` = fenced code in `///`/`//!` comments. Non-test hits
drive `[dependencies]`; the test-only summary drives `[dev-dependencies]`.

### camel-api

Manifest: `crates/camel-api/Cargo.toml`. Derived: `[dependencies]` = io-util, rt, sync, time; `[dev-dependencies]` = macros, rt-multi-thread.

Current declaration: `[dependencies]` L26: `tokio = { workspace = true, features = ["sync"] }`<br>`[dev-dependencies]` L43: `tokio = { workspace = true, features = ["macros", "rt", "time"] }`

Non-test source hits (every hit location; features in brackets):

- `src/body.rs`: 289 [io-util]; 15 [no feature (core io trait)]; 16 [sync]
- `src/in_flight.rs`: 31, 39, 68 [sync]
- `src/platform.rs`: 190 [rt]; 7, 68, 79, 179 [sync]; 115 [time]
- `src/transaction/join.rs`: 33 [rt]

Test-only locations: cfg-test-src=91, tests=0, benches=0, doctest=8.
Test-only feature hit counts: io-util×7, macros×81, rt×81, rt-multi-thread×1, sync×2, time×8.
tokio attributes (all locations): `#[tokio::test]`: 76 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 5.

### camel-auth

Manifest: `crates/services/camel-auth/Cargo.toml`. Derived: `[dependencies]` = net, sync, time; `[dev-dependencies]` = macros, rt.

Current declaration: `[dependencies]` L22: `tokio = { workspace = true, features = ["sync", "time", "net"] }`<br>`[dev-dependencies]` L37: `tokio = { workspace = true, features = ["macros", "rt"] }`

Non-test source hits (every hit location; features in brackets):

- `src/http_client.rs`: 66 [net]; 64 [time]
- `src/introspection.rs`: 9 [sync]
- `src/jwks.rs`: 4 [sync]
- `src/oauth2.rs`: 6 [sync]
- `src/permission_cache.rs`: 14 [sync]

Test-only locations: cfg-test-src=135, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×121, rt×121, time×10.
tokio attributes (all locations): `#[tokio::test]`: 117 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-bean

Manifest: `crates/camel-bean/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = macros, rt.

Current declaration: `[dependencies]` L20: `tokio = { workspace = true, features = ["sync"] }`<br>`[dev-dependencies]` L26: `tokio = { workspace = true, features = ["full"] }`

Non-test source hits: none.

Test-only locations: cfg-test-src=6, tests=6, benches=0, doctest=0.
Test-only feature hit counts: macros×12, rt×12.
tokio attributes (all locations): `#[tokio::test]`: 12 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-bench

Manifest: `crates/camel-bench/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = rt, rt-multi-thread, sync, time.

Current declaration: `[dependencies]` L15: `tokio.workspace = true`

Non-test source hits: none.

Test-only locations: cfg-test-src=0, tests=0, benches=29, doctest=0.
Test-only feature hit counts: rt×10, rt-multi-thread×13, sync×2, time×4.
tokio attributes (all locations): `#[tokio::test]`: 0 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-bridge

Manifest: `crates/services/camel-bridge/Cargo.toml`. Derived: `[dependencies]` = io-util, macros, process, rt, rt-multi-thread, time; `[dev-dependencies]` = test-util.

Current declaration: `[dependencies]` L15: `tokio = { workspace = true }`<br>`[dev-dependencies]` L43: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/channel.rs`: 37 [time]
- `src/group.rs`: 178, 210, 211, 329, 457, 464, 473, 588, 598, 636, 640, 647 [process]; 667 [rt]
- `src/health.rs`: 24, 26, 35, 41 [time]
- `src/process.rs`: 546, 673, 722, 959, 964, 979 [io-util]; 560, 1070 [macros]; 541, 669, 721 [no feature (core io trait)]; 758, 793, 856 [process]; 16, 520, 522 [rt]; 524 [rt-multi-thread]; 547, 727, 759, 778, 1040, 1044, 1052, 1067 [time]

Test-only locations: cfg-test-src=72, tests=18, benches=0, doctest=0.
Test-only feature hit counts: io-util×7, macros×40, process×10, rt×55, rt-multi-thread×3, time×15, test-util×1.
tokio attributes (all locations): `#[tokio::test]`: 40 (multi_thread: 1, current_thread: 0, start_paused: 1); `#[tokio::main]`: 0.

### camel-builder

Manifest: `crates/camel-builder/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = macros, rt, rt-multi-thread, time.

Current declaration: `[dev-dependencies]` L26: `tokio.workspace = true`

Non-test source hits: none.

Test-only locations: cfg-test-src=10, tests=30, benches=0, doctest=0.
Test-only feature hit counts: macros×24, rt×26, rt-multi-thread×4, time×14.
tokio attributes (all locations): `#[tokio::test]`: 24 (multi_thread: 4, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.
Type-imported call hits: `tests/layer_middleware_probe.rs:83` [tests; rt].

### camel-bundles

Manifest: `crates/camel-bundles/Cargo.toml`. Derived: `[dependencies]` = time; `[dev-dependencies]` = macros, rt.

Current declaration: `[dependencies]` L24: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/lib.rs`: 151, 166, 184 [time]

Test-only locations: cfg-test-src=39, tests=3, benches=0, doctest=0.
Test-only feature hit counts: macros×42, rt×42.
tokio attributes (all locations): `#[tokio::test]`: 42 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-cli

Manifest: `crates/camel-cli/Cargo.toml`. Derived: `[dependencies]` = io-std, macros, rt, rt-multi-thread, signal, sync, time; `[dev-dependencies]` = test-util.

Current declaration: `[dependencies]` L47: `tokio.workspace = true`<br>`[dev-dependencies]` L149: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/allocator_metrics.rs`: 131 [rt]; 132 [time]
- `src/commands/job/batch.rs`: 33, 39, 46 [time]
- `src/commands/job/mod.rs`: 1651 [rt]; 1509, 1554, 1985, 1998, 2127 [time]
- `src/commands/job/signal.rs`: 65, 111 [macros]; 36, 38, 46, 48, 70 [signal]
- `src/commands/lsp.rs`: 19, 20 [io-std]
- `src/commands/run.rs`: 669, 712 [macros]; 614, 711, 723 [rt]; 297, 305, 684, 724 [signal]
- `src/commands/test/runner.rs`: 351, 422 [macros]; 25, 383 [sync]; 252, 283, 284, 334, 356, 428, 695, 700, 703 [time]
- `src/commands/test/scenario.rs`: 554, 632 [sync]
- `src/main.rs`: 174 [rt-multi-thread]

Test-only locations: cfg-test-src=148, tests=107, benches=0, doctest=0.
Test-only feature hit counts: macros×223, rt×229, rt-multi-thread×157, sync×5, time×18, test-util×1.
tokio attributes (all locations): `#[tokio::test]`: 223 (multi_thread: 154, current_thread: 0, start_paused: 1); `#[tokio::main]`: 0.

### camel-component-api

Manifest: `crates/components/camel-component-api/Cargo.toml`. Derived: `[dependencies]` = io-util, macros, net, rt, sync, time; `[dev-dependencies]` = rt-multi-thread.

Current declaration: `[dependencies]` L22: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/consumer.rs`: 5 [rt]; 4 [sync]
- `src/network_retry.rs`: 311 [macros]; 41 [time]
- `src/template_reload.rs`: 90, 177, 184 [sync]; 225 [time]
- `src/test_support.rs`: 285, 288 [sync]; 291, 313 [time]
- `src/test_support/http.rs`: 23 [io-util]; 504, 513 [macros]; 24 [net]; 25, 414 [rt]; 371 [rt, sync]; 113, 184, 188, 364 [sync]; 463, 477 [time]

Test-only locations: cfg-test-src=125, tests=2, benches=0, doctest=0.
Test-only feature hit counts: io-util×2, macros×76, net×1, rt×93, rt-multi-thread×1, sync×9, time×21.
tokio attributes (all locations): `#[tokio::test]`: 75 (multi_thread: 1, current_thread: 2, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-container

Manifest: `crates/components/camel-container/Cargo.toml`. Derived: `[dependencies]` = macros, time; `[dev-dependencies]` = rt, sync.

Current declaration: `[dependencies]` L18: `tokio = { workspace = true }`

Non-test source hits (every hit location; features in brackets):

- `src/health.rs`: 74 [time]
- `src/lib.rs`: 1573, 1607, 1677, 1752 [macros]; 1612, 1757 [time]

Test-only locations: cfg-test-src=20, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×13, rt×13, sync×4, time×3.
tokio attributes (all locations): `#[tokio::test]`: 13 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-controlbus

Manifest: `crates/components/camel-controlbus/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = macros, rt, sync.

Current declaration: `[dependencies]` L18: `tokio = { workspace = true, features = ["sync"] }`<br>`[dev-dependencies]` L25: `tokio = { workspace = true, features = ["macros", "rt"] }`

Non-test source hits: none.

Test-only locations: cfg-test-src=16, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×15, rt×15, sync×1.
tokio attributes (all locations): `#[tokio::test]`: 15 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-cron

Manifest: `crates/components/camel-cron/Cargo.toml`. Derived: `[dependencies]` = macros, time; `[dev-dependencies]` = rt, sync.

Current declaration: `[dependencies]` L25: `tokio = { workspace = true }`

Non-test source hits (every hit location; features in brackets):

- `src/tokio_impl.rs`: 48 [macros]; 53 [time]

Test-only locations: cfg-test-src=27, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×10, rt×14, sync×5, time×7.
tokio attributes (all locations): `#[tokio::test]`: 9 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-cxf

Manifest: `crates/components/camel-cxf/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = net, rt-multi-thread.

Current declaration: `[dependencies]` L25: `tokio           = { workspace = true }`<br>`[dev-dependencies]` L43: `tokio = { workspace = true, features = ["rt-multi-thread", "macros", "time", "net"] }`

Non-test source hits (every hit location; features in brackets):

- `src/consumer.rs`: 282, 299, 365, 378, 508 [macros]; 10, 269, 564 [rt]; 9 [sync]; 302, 368, 511, 543 [time]
- `src/pool.rs`: 14, 570, 830 [rt]; 13, 201, 202, 216, 217, 471, 472 [sync]; 382, 518, 582, 585, 661, 840 [time]
- `src/producer.rs`: 225 [rt]; 10, 156, 182, 183 [sync]

Test-only locations: cfg-test-src=38, tests=135, benches=0, doctest=0.
Test-only feature hit counts: macros×77, net×2, rt×92, rt-multi-thread×4, sync×20, time×54.
tokio attributes (all locations): `#[tokio::test]`: 76 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-direct

Manifest: `crates/components/camel-direct/Cargo.toml`. Derived: `[dependencies]` = rt, time; `[dev-dependencies]` = macros, sync.

Current declaration: `[dependencies]` L20: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/inline_guard.rs`: 21 [rt]
- `src/lib.rs`: 473 [time]

Test-only locations: cfg-test-src=81, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×24, rt×44, sync×6, time×31.
tokio attributes (all locations): `#[tokio::test]`: 24 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-exec

Manifest: `crates/components/camel-component-exec/Cargo.toml`. Derived: `[dependencies]` = io-util, macros, process, rt, sync, time; `[dev-dependencies]` = —.

Current declaration: `[dependencies]` L17: `tokio = { workspace = true, features = ["process", "rt", "macros", "time", "io-util", "sync"] }`<br>`[dev-dependencies]` L33: `tokio = { workspace = true, features = ["full", "test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/endpoint.rs`: 11 [sync]
- `src/process.rs`: 5 [io-util]; 20 [no feature (core io trait)]; 6, 58, 82 [process]
- `src/producer.rs`: 247 [io-util]; 257 [macros]; 344 [no feature (core io trait)]; 243, 244, 245 [rt]; 14 [sync]; 263, 271 [time]

Test-only locations: cfg-test-src=8, tests=8, benches=0, doctest=0.
Test-only feature hit counts: io-util×1, macros×10, rt×10, sync×2, time×3.
tokio attributes (all locations): `#[tokio::test]`: 10 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-file

Manifest: `crates/components/camel-file/Cargo.toml`. Derived: `[dependencies]` = fs, io-util, macros, sync, time; `[dev-dependencies]` = rt.

Current declaration: `[dependencies]` L21: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/atomic_write.rs`: 70, 182, 206 [fs]; 107, 154 [fs, time]; 12 [io-util]; 77, 96, 158 [time]
- `src/health.rs`: 30 [fs, time]; 83 [time]
- `src/lib.rs`: 35 [fs]; 37, 1396 [io-util]; 1099, 1111 [macros]; 36 [no feature (core io trait)]; 988, 1002, 1052, 1061 [sync]; 38, 1223, 1239, 1267, 1335, 1385, 1404 [time]
- `src/path_guard.rs`: 8 [fs]
- `src/poll_logic.rs`: 17, 630, 664 [fs]; 254, 415, 576 [sync]; 319 [time]
- `src/polling_consumer.rs`: 34, 42 [sync]; 58, 85, 91 [time]

Test-only locations: cfg-test-src=134, tests=5, benches=0, doctest=0.
Test-only feature hit counts: fs×12, macros×84, rt×90, sync×28, time×9.
tokio attributes (all locations): `#[tokio::test]`: 84 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-grpc

Manifest: `crates/components/camel-component-grpc/Cargo.toml`. Derived: `[dependencies]` = macros, net, rt, sync, time; `[dev-dependencies]` = —.

Current declaration: `[dependencies]` L20: `tokio.workspace = true`<br>`[dev-dependencies]` L47: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/consumer.rs`: 270, 756 [macros]; 659 [net]; 388, 753, 1290, 1363 [rt]; 22, 101, 104, 229, 241, 257, 267, 311, 411, 752, 989, 1091, 1136, 1177, 1216, 1346 [sync]
- `src/health.rs`: 32 [net]; 73 [time]
- `src/producer/mod.rs`: 12 [sync]
- `src/server.rs`: 806 [macros]; 158, 204, 390 [net]; 362 [no feature (core io trait)]; 86, 165, 248, 430, 731, 803 [rt]; 16, 639, 718 [sync]; 420 [time]

Test-only locations: cfg-test-src=146, tests=202, benches=0, doctest=0.
Test-only feature hit counts: macros×118, net×18, rt×200, sync×72, time×59.
tokio attributes (all locations): `#[tokio::test]`: 118 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-http

Manifest: `crates/components/camel-http/Cargo.toml`. Derived: `[dependencies]` = macros, net, rt, sync, time; `[dev-dependencies]` = io-util, rt-multi-thread, test-util.

Current declaration: `[dependencies]` L21: `tokio.workspace = true`<br>`[dev-dependencies]` L58: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/health.rs`: 39 [net]; 117 [time]
- `src/lib.rs`: 2182 [macros]; 994, 1048, 1081, 1125, 1368, 1398, 1538 [net]; 967, 974, 1439, 1454, 1468, 1620, 1648, 2305 [rt]; 82, 914, 986, 1414, 1416, 1525, 1542, 1546, 1582, 1586, 1836, 1844, 2048, 2051, 2124, 2387 [sync]; 1325, 1328, 1329, 3632 [time]
- `src/registry.rs`: 9 [sync]
- `src/sse.rs`: 958, 1012, 1032, 1057, 1094 [macros]; 28, 1185 [rt]; 860, 961, 1097, 1197 [time]
- `src/ssrf.rs`: 140 [net]; 138 [time]

Test-only locations: cfg-test-src=605, tests=19, benches=8, doctest=0.
Test-only feature hit counts: io-util×4, macros×286, net×51, rt×339, rt-multi-thread×13, sync×89, time×112, test-util×5.
tokio attributes (all locations): `#[tokio::test]`: 257 (multi_thread: 5, current_thread: 0, start_paused: 5); `#[tokio::main]`: 0.
Type-imported call hits: `benches/registry.rs:107` [benches; rt-multi-thread]; `benches/registry.rs:127` [benches; rt-multi-thread]; `benches/registry.rs:147` [benches; rt-multi-thread]; `benches/registry.rs:177` [benches; rt-multi-thread]; `benches/registry.rs:184` [benches; rt-multi-thread]; `benches/registry.rs:214` [benches; rt-multi-thread].

### camel-component-jms

Manifest: `crates/components/camel-jms/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = net, process.

Current declaration: `[dependencies]` L21: `tokio           = { workspace = true }`

Non-test source hits (every hit location; features in brackets):

- `src/component.rs`: 1226 [macros]; 1211, 1836, 2068 [rt]; 401 [rt, sync]; 20, 398, 403, 815, 816, 817 [sync]; 904, 976, 1151, 1227, 1240, 1431, 1735, 1861 [time]
- `src/consumer.rs`: 146, 496, 564, 587, 715, 725, 757, 806, 986 [macros]; 10, 376, 418, 423, 1093, 1111, 1166 [rt]; 442, 567, 718, 989, 1142 [time]
- `src/health.rs`: 10, 345, 353 [sync]; 385 [time]
- `src/producer.rs`: 9 [sync]

Test-only locations: cfg-test-src=509, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×132, net×14, process×2, rt×175, sync×184, time×136.
tokio attributes (all locations): `#[tokio::test]`: 132 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.
Type-imported call hits: `src/consumer.rs:418` [src; rt]; `src/consumer.rs:1111` [src; rt].

### camel-component-kafka

Manifest: `crates/components/camel-kafka/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = —.

Current declaration: `[dependencies]` L20: `tokio           = { workspace = true }`

Non-test source hits (every hit location; features in brackets):

- `src/consumer.rs`: 575 [macros]; 19, 82, 160, 503 [rt]; 18 [sync]; 108, 586, 631 [time]
- `src/health.rs`: 63 [time]
- `src/manual_commit.rs`: 9 [sync]
- `src/producer.rs`: 13 [sync]

Test-only locations: cfg-test-src=50, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×24, rt×35, sync×4, time×11.
tokio attributes (all locations): `#[tokio::test]`: 24 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-keycloak

Manifest: `crates/components/camel-component-keycloak/Cargo.toml`. Derived: `[dependencies]` = macros, time; `[dev-dependencies]` = rt, sync.

Current declaration: `[dependencies]` L27: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/keycloak_consumer.rs`: 247 [macros]; 252 [time]

Test-only locations: cfg-test-src=6, tests=63, benches=0, doctest=0.
Test-only feature hit counts: macros×37, rt×44, sync×9, time×16.
tokio attributes (all locations): `#[tokio::test]`: 37 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-llm

Manifest: `crates/components/camel-component-llm/Cargo.toml`. Derived: `[dependencies]` = rt, sync, time; `[dev-dependencies]` = macros, net, test-util.

Current declaration: `[dependencies]` L19: `tokio = { workspace = true }`<br>`[dev-dependencies]` L51: `tokio = { workspace = true, features = ["full", "test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/decision/endpoint.rs`: 6 [sync]
- `src/decision/http.rs`: 154 [rt]; 14 [sync]
- `src/decision/producer.rs`: 16 [sync]
- `src/endpoint.rs`: 8 [sync]
- `src/producer.rs`: 13, 14, 1077 [sync]; 123, 135, 145, 210, 293, 597, 628, 777 [time]
- `src/producer_cache.rs`: 24 [sync]
- `src/provider/genai_adapter.rs`: 772 [rt]; 416 [sync]
- `src/provider/mock.rs`: 316, 413 [time]

Test-only locations: cfg-test-src=218, tests=83, benches=0, doctest=0.
Test-only feature hit counts: macros×223, net×2, rt×241, sync×14, time×44, test-util×19.
tokio attributes (all locations): `#[tokio::test]`: 223 (multi_thread: 0, current_thread: 0, start_paused: 19); `#[tokio::main]`: 0.

### camel-component-log

Manifest: `crates/components/camel-log/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = macros, rt, sync.

Current declaration: `[dev-dependencies]` L25: `tokio = { workspace = true, features = ["macros", "rt"] }`

Non-test source hits: none.

Test-only locations: cfg-test-src=2, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×1, rt×1, sync×1.
tokio attributes (all locations): `#[tokio::test]`: 1 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-mail

Manifest: `crates/components/camel-mail/Cargo.toml`. Derived: `[dependencies]` = io-util, macros, net, time; `[dev-dependencies]` = rt, sync, test-util.

Current declaration: `[dependencies]` L22: `tokio               = { workspace = true }`<br>`[dev-dependencies]` L41: `tokio               = { workspace = true, features = ["full", "test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/adapter/imap.rs`: 14 [io-util]; 15 [net]; 263, 362 [time]
- `src/adapter/smtp.rs`: 200 [time]
- `src/consumer.rs`: 76, 123, 149 [macros]; 77 [time]
- `src/health.rs`: 15, 138 [time]
- `src/poll.rs`: 115 [time]
- `src/polling.rs`: 34, 172, 189 [time]

Test-only locations: cfg-test-src=145, tests=95, benches=0, doctest=0.
Test-only feature hit counts: io-util×6, macros×152, net×9, rt×168, sync×7, time×50, test-util×82.
tokio attributes (all locations): `#[tokio::test]`: 152 (multi_thread: 0, current_thread: 80, start_paused: 80); `#[tokio::main]`: 0.

### camel-component-mcp

Manifest: `crates/components/camel-component-mcp/Cargo.toml`. Derived: `[dependencies]` = macros, net, rt, sync, time; `[dev-dependencies]` = io-util, test-util.

Current declaration: `[dependencies]` L24: `tokio = { workspace = true }`<br>`[dev-dependencies]` L49: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/adapter/client.rs`: 89, 223, 246 [time]
- `src/adapter/dns_pin.rs`: 175 [net]; 176 [time]
- `src/adapter/server.rs`: 70 [sync]; 816, 817, 849, 1086 [time]
- `src/adapter/tasks.rs`: 276 [macros]; 37 [sync]; 280 [time]
- `src/consumer.rs`: 545, 580, 647, 676 [macros]; 38, 543, 550, 645, 652 [rt]; 37 [sync]
- `src/registry.rs`: 11 [net]; 735 [no feature (core io trait)]; 585, 621, 931 [rt]; 12, 13, 975, 1083, 1119, 1295, 1390, 1412 [sync]
- `src/types.rs`: 10 [sync]

Test-only locations: cfg-test-src=36, tests=275, benches=0, doctest=0.
Test-only feature hit counts: io-util×4, macros×169, net×12, rt×204, sync×30, time×64, test-util×9.
tokio attributes (all locations): `#[tokio::test]`: 169 (multi_thread: 0, current_thread: 1, start_paused: 8); `#[tokio::main]`: 0.

### camel-component-mock

Manifest: `crates/components/camel-mock/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = rt-multi-thread.

Current declaration: `[dependencies]` L22: `tokio.workspace = true`<br>`[dev-dependencies]` L31: `tokio = { workspace = true, features = ["macros", "rt"] }`

Non-test source hits (every hit location; features in brackets):

- `src/inner.rs`: 155 [macros]; 188, 189, 196 [rt]; 15 [sync]; 134, 142, 157 [time]
- `src/lib.rs`: 41 [sync]

Test-only locations: cfg-test-src=120, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×113, rt×114, rt-multi-thread×19, sync×2, time×3.
tokio attributes (all locations): `#[tokio::test]`: 113 (multi_thread: 18, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-mqtt

Manifest: `crates/components/camel-mqtt/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = —.

Current declaration: `[dependencies]` L18: `tokio               = { workspace = true }`<br>`[dev-dependencies]` L33: `tokio               = { workspace = true, features = ["test-util", "macros"] }`

Non-test source hits (every hit location; features in brackets):

- `src/consumer.rs`: 251, 304 [macros]; 7, 137 [rt]; 158, 307 [time]
- `src/producer.rs`: 139, 150 [macros]; 9, 136 [rt]; 8 [sync]; 153 [time]

Test-only locations: cfg-test-src=0, tests=0, benches=0, doctest=0.
Test-only feature hit counts: —.
tokio attributes (all locations): `#[tokio::test]`: 0 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-opensearch

Manifest: `crates/components/camel-opensearch/Cargo.toml`. Derived: `[dependencies]` = sync, time; `[dev-dependencies]` = macros, rt.

Current declaration: `[dependencies]` L22: `tokio = { workspace = true, features = ["sync", "time"] }`<br>`[dev-dependencies]` L30: `tokio = { workspace = true, features = ["full", "test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/health.rs`: 67 [time]
- `src/producer/mod.rs`: 16 [sync]; 35 [time]

Test-only locations: cfg-test-src=18, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×12, rt×12, sync×3, time×3.
tokio attributes (all locations): `#[tokio::test]`: 12 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-rabbitmq

Manifest: `crates/components/camel-rabbitmq/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = io-util, net, test-util.

Current declaration: `[dependencies]` L17: `tokio               = { workspace = true }`<br>`[dev-dependencies]` L54: `tokio = { workspace = true, features = ["full", "test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/connection.rs`: 665, 763 [macros]; 27, 328, 547, 760 [rt]; 26 [sync]; 376, 412 [time]
- `src/consumer.rs`: 345, 364, 390, 488, 500, 515, 994 [macros]; 60, 969, 993 [rt]; 59 [sync]; 469, 503, 518, 770, 787 [time]
- `src/consumer/reply.rs`: 169, 179, 205 [time]
- `src/health.rs`: 72 [time]
- `src/producer.rs`: 16 [sync]; 269, 308, 361, 378, 523, 729 [time]
- `src/reply.rs`: 440 [macros]; 26, 231 [rt]; 25 [sync]; 122, 180, 350, 361 [time]
- `src/topology.rs`: 86, 196, 273 [time]

Test-only locations: cfg-test-src=70, tests=103, benches=0, doctest=0.
Test-only feature hit counts: io-util×1, macros×78, net×1, rt×110, sync×19, time×41, test-util×8.
tokio attributes (all locations): `#[tokio::test]`: 78 (multi_thread: 0, current_thread: 0, start_paused: 8); `#[tokio::main]`: 0.

### camel-component-redis

Manifest: `crates/components/camel-redis/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = io-util, net, test-util.

Current declaration: `[dependencies]` L19: `tokio = { workspace = true }`<br>`[dev-dependencies]` L44: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/consumer.rs`: 406, 515, 645 [macros]; 9, 249, 262, 274, 337 [rt]
- `src/executor.rs`: 14, 589, 604 [sync]; 763, 1010 [time]
- `src/health.rs`: 40, 118 [time]
- `src/producer.rs`: 264, 310 [time]
- `src/pubsub.rs`: 279 [macros]; 63, 260, 314 [time]
- `src/queue.rs`: 188 [macros]; 72 [time]
- `src/retry.rs`: 89 [time]
- `src/script.rs`: 81 [sync]
- `src/streams.rs`: 1012, 1237, 1271, 1527, 1628, 1652 [macros]; 1526 [no feature (core io trait)]; 34, 1404 [rt]; 33 [sync]; 312, 1501, 1505, 1612, 1631, 1682, 1812 [time]
- `src/topology.rs`: 513 [rt]

Test-only locations: cfg-test-src=506, tests=33, benches=0, doctest=0.
Test-only feature hit counts: io-util×6, macros×313, net×10, rt×361, sync×23, time×131, test-util×18.
tokio attributes (all locations): `#[tokio::test]`: 308 (multi_thread: 0, current_thread: 5, start_paused: 8); `#[tokio::main]`: 0.

### camel-component-seda

Manifest: `crates/components/camel-component-seda/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = —.

Current declaration: `[dependencies]` L20: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/lib.rs`: 536, 1057, 1116 [macros]; 40, 533, 1049, 1108, 1241 [rt]; 39 [sync]; 534, 1398, 1452, 1529 [time]

Test-only locations: cfg-test-src=110, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×47, rt×57, time×52.
tokio attributes (all locations): `#[tokio::test]`: 46 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-sql

Manifest: `crates/components/camel-sql/Cargo.toml`. Derived: `[dependencies]` = fs, macros, rt, sync, time; `[dev-dependencies]` = test-util.

Current declaration: `[dependencies]` L28: `tokio = { workspace = true }`<br>`[dev-dependencies]` L43: `tokio = { workspace = true, features = ["full", "test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/config.rs`: 774 [fs]
- `src/consumer.rs`: 672, 709 [macros]; 13, 361 [sync]; 677, 714 [time]
- `src/endpoint.rs`: 2 [sync]
- `src/health.rs`: 10 [sync]; 118 [time]
- `src/lib.rs`: 23 [sync]
- `src/manager.rs`: 29 [time]
- `src/pool_factory.rs`: 165 [time]
- `src/producer.rs`: 128 [rt]; 65, 697 [sync]; 129 [time]
- `src/session.rs`: 415, 513, 1032 [macros]; 45, 681, 709, 968, 986 [sync]; 367, 372, 380, 381, 386, 388, 412, 426, 504, 578, 579, 615, 1028, 1029 [time]

Test-only locations: cfg-test-src=163, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×108, rt×125, sync×4, time×29, test-util×14.
tokio attributes (all locations): `#[tokio::test]`: 103 (multi_thread: 0, current_thread: 0, start_paused: 12); `#[tokio::main]`: 0.

### camel-component-stream

Manifest: `crates/components/camel-stream/Cargo.toml`. Derived: `[dependencies]` = io-std, io-util, macros, sync; `[dev-dependencies]` = rt, time.

Current declaration: `[dependencies]` L20: `tokio.workspace = true`<br>`[dev-dependencies]` L27: `tokio = { workspace = true, features = ["macros", "rt"] }`

Non-test source hits (every hit location; features in brackets):

- `src/lib.rs`: 329, 342, 511, 697 [io-std]; 385, 386, 390 [io-std, sync]; 25 [io-util]; 741 [macros]; 363, 364, 378, 384 [sync]

Test-only locations: cfg-test-src=66, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×24, rt×39, sync×23, time×4.
tokio attributes (all locations): `#[tokio::test]`: 24 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-surrealdb

Manifest: `crates/components/camel-component-surrealdb/Cargo.toml`. Derived: `[dependencies]` = macros, rt, time; `[dev-dependencies]` = net, sync, test-util.

Current declaration: `[dependencies]` L19: `tokio = { workspace = true }`<br>`[dev-dependencies]` L37: `tokio = { workspace = true, features = ["full", "test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/consumer.rs`: 191 [macros]; 30, 188 [rt]; 285 [time]
- `src/error.rs`: 105 [time]
- `src/polling.rs`: 101 [time]
- `src/pool_factory.rs`: 175, 204, 301, 328, 338, 341 [time]

Test-only locations: cfg-test-src=30, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×16, net×2, rt×18, sync×2, time×8, test-util×4.
tokio attributes (all locations): `#[tokio::test]`: 16 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-timer

Manifest: `crates/components/camel-timer/Cargo.toml`. Derived: `[dependencies]` = macros, time; `[dev-dependencies]` = rt, sync.

Current declaration: `[dependencies]` L20: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/lib.rs`: 225, 254 [macros]; 17, 246, 248 [time]

Test-only locations: cfg-test-src=37, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×10, rt×17, sync×10, time×10.
tokio attributes (all locations): `#[tokio::test]`: 10 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-component-validator

Manifest: `crates/components/camel-validator/Cargo.toml`. Derived: `[dependencies]` = rt, sync; `[dev-dependencies]` = io-util, macros, net, rt-multi-thread, test-util, time.

Current declaration: `[dependencies]` L30: `tokio = { workspace = true }`<br>`[dev-dependencies]` L54: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/compiled.rs`: 147 [rt]
- `src/xsd_bridge.rs`: 618 [rt]; 16 [sync]

Test-only locations: cfg-test-src=131, tests=9, benches=0, doctest=0.
Test-only feature hit counts: io-util×3, macros×102, net×5, rt×105, rt-multi-thread×5, sync×2, time×23, test-util×2.
tokio attributes (all locations): `#[tokio::test]`: 100 (multi_thread: 5, current_thread: 0, start_paused: 1); `#[tokio::main]`: 0.

### camel-component-wasm

Manifest: `crates/components/camel-component-wasm/Cargo.toml`. Derived: `[dependencies]` = macros, net, rt, sync, time; `[dev-dependencies]` = io-util, rt-multi-thread, test-util.

Current declaration: `[dependencies]` L28: `tokio.workspace = true`<br>`[dev-dependencies]` L48: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/bean.rs`: 237 [macros]; 29, 75, 302 [sync]
- `src/health.rs`: 118 [time]
- `src/producer.rs`: 10, 277 [sync]
- `src/return_stream.rs`: 505 [macros]; 489 [rt]; 18, 19, 20, 312, 368, 461 [sync]
- `src/runtime.rs`: 449, 524, 529, 544 [macros]; 14, 315 [sync]; 533, 547 [time]
- `src/source_consumer.rs`: 482 [macros]; 301 [net]; 481 [no feature (core io trait)]; 17, 319, 337, 366 [rt]; 488 [time]
- `src/source_host.rs`: 318, 491, 732 [macros]; 645 [net]; 729 [rt]; 14, 134, 146, 181, 477 [sync]
- `src/staged_listener.rs`: 17 [net]
- `src/stream_bridge.rs`: 15 [sync]

Test-only locations: cfg-test-src=81, tests=167, benches=0, doctest=0.
Test-only feature hit counts: io-util×6, macros×122, net×6, rt×127, rt-multi-thread×1, sync×16, time×89, test-util×2.
tokio attributes (all locations): `#[tokio::test]`: 120 (multi_thread: 0, current_thread: 1, start_paused: 2); `#[tokio::main]`: 0.

### camel-component-ws

Manifest: `crates/components/camel-ws/Cargo.toml`. Derived: `[dependencies]` = macros, net, rt, sync, time; `[dev-dependencies]` = rt-multi-thread, test-util.

Current declaration: `[dependencies]` L20: `tokio.workspace = true`<br>`[dev-dependencies]` L48: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/client_consumer.rs`: 284, 421 [macros]; 41 [net]; 17, 206 [rt]; 15, 16 [sync]; 298 [time]
- `src/health.rs`: 40 [net]; 7 [sync]; 79 [time]
- `src/lib.rs`: 1678 [macros]; 146, 202, 306, 381, 567, 1566, 2382 [net]; 47, 114, 627, 660, 693, 1101, 1148, 1676 [rt]; 46, 1522 [sync]; 1149, 1165, 1769, 1871, 1873, 2181, 2223, 2312, 2397 [time]

Test-only locations: cfg-test-src=314, tests=30, benches=0, doctest=0.
Test-only feature hit counts: macros×109, net×70, rt×152, rt-multi-thread×1, sync×16, time×107, test-util×10.
tokio attributes (all locations): `#[tokio::test]`: 109 (multi_thread: 1, current_thread: 0, start_paused: 4); `#[tokio::main]`: 0.

### camel-config

Manifest: `crates/camel-config/Cargo.toml`. Derived: `[dependencies]` = rt, sync; `[dev-dependencies]` = macros, time.

Current declaration: `[dependencies]` L35: `tokio.workspace = true`<br>`[dev-dependencies]` L46: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/config.rs`: 2051 [rt]
- `src/context_ext.rs`: 31 [sync]

Test-only locations: cfg-test-src=52, tests=31, benches=0, doctest=0.
Test-only feature hit counts: macros×77, rt×78, time×5.
tokio attributes (all locations): `#[tokio::test]`: 77 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-core

Manifest: `crates/camel-core/Cargo.toml`. Derived: `[dependencies]` = fs, io-util, macros, rt, sync, time; `[dev-dependencies]` = rt-multi-thread, test-util.

Current declaration: `[dependencies]` L34: `tokio.workspace = true`<br>`[dev-dependencies]` L74: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/cache/disk_offload.rs`: 80, 87, 91, 94, 95, 110, 123, 144, 164, 191, 243, 267, 333, 345, 376 [fs]; 37 [io-util]; 448 [macros]; 58, 444, 445 [rt]; 446 [time]
- `src/cache/redb.rs`: 159 [macros]; 36, 99, 156, 162, 373, 429, 487, 517, 552, 614, 651 [rt]; 157 [time]
- `src/context.rs`: 45, 46, 108, 109 [rt]
- `src/context_builder.rs`: 71 [macros]; 65 [rt]; 348 [sync]; 68 [time]
- `src/datasource.rs`: 22 [sync]
- `src/health_registry.rs`: 167 [time]
- `src/hot_reload/adapters/reload_watcher.rs`: 375, 467, 528, 661, 690 [macros]; 25 [sync]; 525, 687, 696, 699 [time]
- `src/hot_reload/application/drain.rs`: 62 [time]
- `src/idempotent/redb_repository.rs`: 53, 128, 148, 177, 204 [rt]
- `src/lifecycle/adapters/consumer_management.rs`: 151, 514, 669 [macros]; 7, 264, 321, 334, 453, 611 [rt]; 6 [sync]; 155, 202, 355, 384, 789, 803, 804, 829, 830, 832, 858, 859 [time]
- `src/lifecycle/adapters/controller_actor.rs`: 12, 22, 32, 117, 313, 400 [rt]; 11 [sync]; 118, 439 [time]
- `src/lifecycle/adapters/controller_actor_commands.rs`: 12 [sync]
- `src/lifecycle/adapters/exchange_uow.rs`: 133 [time]
- `src/lifecycle/adapters/in_memory.rs`: 6 [sync]
- `src/lifecycle/adapters/inline_dispatcher.rs`: 184 [macros]; 201 [rt]; 46, 96 [sync]
- `src/lifecycle/adapters/redb_journal.rs`: 117, 182, 386, 423, 442, 470, 498, 524 [rt]
- `src/lifecycle/adapters/route_compiler.rs`: 52, 59 [rt]
- `src/lifecycle/adapters/route_controller.rs`: 1169, 1226 [macros]; 1167, 1462 [rt]; 10, 1162 [sync]
- `src/lifecycle/adapters/route_controller_trait.rs`: 472, 481, 509, 636, 666 [macros]; 466, 542, 631 [rt]; 9, 147, 463 [sync]; 859, 899 [time]
- `src/lifecycle/adapters/route_helpers.rs`: 269 [macros]; 17 [rt]; 16, 139, 362 [sync]; 270 [time]
- `src/lifecycle/adapters/step_compilers/splitting.rs`: 11 [sync]
- `src/lifecycle/application/context_lifecycle.rs`: 16 [rt]; 17, 361 [time]
- `src/lifecycle/application/runtime_bus.rs`: 4 [sync]
- `src/lifecycle/cohort_activation.rs`: 4 [sync]
- `src/step/function_step.rs`: 56 [time]
- `src/transacted_segment.rs`: 270, 302, 477 [macros]; 228, 269, 275, 288, 304, 330, 331, 359, 439 [time]

Test-only locations: cfg-test-src=1123, tests=179, benches=7, doctest=0.
Test-only feature hit counts: macros×905, rt×997, rt-multi-thread×68, sync×81, time×219, test-util×28.
tokio attributes (all locations): `#[tokio::test]`: 901 (multi_thread: 60, current_thread: 6, start_paused: 18); `#[tokio::main]`: 0.

### camel-dsl

Manifest: `crates/camel-dsl/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = io-util, macros, net, rt, sync, time.

Current declaration: `[dev-dependencies]` L54: `tokio = { workspace = true, features = ["macros", "rt", "net", "time", "io-util"] }`

Non-test source hits: none.

Test-only locations: cfg-test-src=7, tests=141, benches=0, doctest=0.
Test-only feature hit counts: io-util×3, macros×121, net×5, rt×93, sync×6, time×8.
tokio attributes (all locations): `#[tokio::test]`: 88 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-fake-bridge

Manifest: `crates/camel-fake-bridge/Cargo.toml`. Derived: `[dependencies]` = macros, net, rt-multi-thread, signal; `[dev-dependencies]` = —.

Current declaration: `[dependencies]` L15: `tokio = { workspace = true, features = ["rt-multi-thread", "net", "macros", "signal"] }`

Non-test source hits (every hit location; features in brackets):

- `src/main.rs`: 114 [macros]; 175 [macros, rt-multi-thread]; 149 [net]; 88, 96, 115, 122 [signal]

Test-only locations: cfg-test-src=0, tests=0, benches=0, doctest=0.
Test-only feature hit counts: —.
tokio attributes (all locations): `#[tokio::test]`: 0 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 1.

### camel-function

Manifest: `crates/services/camel-function/Cargo.toml`. Derived: `[dependencies]` = macros, net, rt, sync, time; `[dev-dependencies]` = —.

Current declaration: `[dependencies]` L17: `tokio = { workspace = true, features = ["sync", "time", "process", "macros", "rt"] }`<br>`[dev-dependencies]` L33: `tokio = { workspace = true, features = ["macros", "rt", "time", "process"] }`

Non-test source hits (every hit location; features in brackets):

- `src/invoker.rs`: 23, 44 [sync]; 52, 54, 70, 297 [time]
- `src/provider/container.rs`: 201 [net]; 7, 401, 649 [rt]; 511, 513 [time]
- `src/provider/mod.rs`: 243 [time]
- `src/service.rs`: 137 [macros]; 133 [rt]; 105, 107, 121, 124, 134 [time]

Test-only locations: cfg-test-src=4, tests=49, benches=0, doctest=0.
Test-only feature hit counts: macros×45, rt×47, sync×1, time×5.
tokio attributes (all locations): `#[tokio::test]`: 45 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-health

Manifest: `crates/camel-health/Cargo.toml`. Derived: `[dependencies]` = net, rt, sync, time; `[dev-dependencies]` = macros.

Current declaration: `[dependencies]` L18: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/lib.rs`: 62, 80, 98, 116 [time]
- `src/server.rs`: 90 [net]; 138 [no feature (core io trait)]; 9, 110 [rt]; 8 [sync]; 139 [time]

Test-only locations: cfg-test-src=31, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×29, rt×30, time×1.
tokio attributes (all locations): `#[tokio::test]`: 29 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-integration-test

Manifest: `crates/camel-integration-test/Cargo.toml`. Derived: `[dependencies]` = macros, net, rt, sync, time; `[dev-dependencies]` = io-util, rt-multi-thread, test-util.

Current declaration: `[dependencies]` L32: `tokio.workspace = true`<br>`[dev-dependencies]` L100: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/adapters.rs`: 31, 32 [sync]; 740, 741, 856, 889, 890 [time]
- `src/adapters/http.rs`: 309 [macros]; 80, 81 [net]; 307, 316, 657, 846 [rt]; 82, 83, 84, 85 [sync]; 401, 402, 731, 732, 1044 [time]
- `src/inbound.rs`: 28 [net]
- `src/redis_action.rs`: 437 [time]
- `src/runner.rs`: 853, 1147 [time]
- `src/runner/poll.rs`: 53, 59, 63 [time]

Test-only locations: cfg-test-src=222, tests=134, benches=0, doctest=0.
Test-only feature hit counts: io-util×11, macros×244, net×10, rt×262, rt-multi-thread×6, sync×21, time×48, test-util×14.
tokio attributes (all locations): `#[tokio::test]`: 242 (multi_thread: 4, current_thread: 0, start_paused: 13); `#[tokio::main]`: 0.

### camel-language-api

Manifest: `crates/languages/camel-language-api/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = macros, rt.

Current declaration: `[dev-dependencies]` L22: `tokio = { workspace = true, features = ["rt", "macros"] }`

Non-test source hits: none.

Test-only locations: cfg-test-src=5, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×5, rt×5.
tokio attributes (all locations): `#[tokio::test]`: 5 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-language-js

Manifest: `crates/languages/camel-language-js/Cargo.toml`. Derived: `[dependencies]` = rt, time; `[dev-dependencies]` = macros, sync.

Current declaration: `[dependencies]` L23: `tokio = { workspace = true, features = ["rt", "time", "macros"] }`<br>`[dev-dependencies]` L29: `tokio = { workspace = true, features = ["rt", "rt-multi-thread", "macros"] }`

Non-test source hits (every hit location; features in brackets):

- `src/expression.rs`: 633 [rt]; 632 [time]

Test-only locations: cfg-test-src=93, tests=3, benches=0, doctest=0.
Test-only feature hit counts: macros×94, rt×93, sync×2.
tokio attributes (all locations): `#[tokio::test]`: 93 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-language-jsonpath

Manifest: `crates/languages/camel-language-jsonpath/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = macros, rt.

Current declaration: `[dev-dependencies]` L22: `tokio = { workspace = true, features = ["rt", "macros"] }`

Non-test source hits: none.

Test-only locations: cfg-test-src=30, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×30, rt×30.
tokio attributes (all locations): `#[tokio::test]`: 30 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-language-minijinja

Manifest: `crates/languages/camel-language-minijinja/Cargo.toml`. Derived: `[dependencies]` = rt, time; `[dev-dependencies]` = macros, sync.

Current declaration: `[dependencies]` L22: `tokio = { workspace = true, features = ["rt", "time", "macros", "sync"] }`<br>`[dev-dependencies]` L29: `tokio = { workspace = true, features = ["macros", "rt-multi-thread"] }`

Non-test source hits (every hit location; features in brackets):

- `src/engine.rs`: 329, 588 [rt]; 344, 602 [time]

Test-only locations: cfg-test-src=42, tests=12, benches=0, doctest=0.
Test-only feature hit counts: macros×52, rt×52, sync×2.
tokio attributes (all locations): `#[tokio::test]`: 52 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-language-rhai

Manifest: `crates/languages/camel-language-rhai/Cargo.toml`. Derived: `[dependencies]` = rt, time; `[dev-dependencies]` = macros, rt-multi-thread, sync.

Current declaration: `[dependencies]` L20: `tokio = { workspace = true, features = ["rt", "time", "macros"] }`

Non-test source hits (every hit location; features in brackets):

- `src/lib.rs`: 1489, 1601, 1923 [rt]; 1488, 1600, 1931 [time]

Test-only locations: cfg-test-src=195, tests=41, benches=4, doctest=0.
Test-only feature hit counts: macros×226, rt×237, rt-multi-thread×1, sync×3, time×1.
tokio attributes (all locations): `#[tokio::test]`: 226 (multi_thread: 1, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-language-simple

Manifest: `crates/languages/camel-language-simple/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = macros, rt, rt-multi-thread, sync.

Current declaration: `[dev-dependencies]` L24: `tokio = { workspace = true, features = ["rt", "macros"] }`

Non-test source hits: none.

Test-only locations: cfg-test-src=190, tests=53, benches=3, doctest=0.
Test-only feature hit counts: macros×241, rt×242, rt-multi-thread×2, sync×2.
tokio attributes (all locations): `#[tokio::test]`: 241 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.
Type-imported call hits: `benches/expression_eval.rs:182` [benches; rt-multi-thread]; `benches/expression_eval.rs:249` [benches; rt-multi-thread].

### camel-language-xpath

Manifest: `crates/languages/camel-language-xpath/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = macros, rt.

Current declaration: `[dev-dependencies]` L25: `tokio = { workspace = true, features = ["rt", "macros"] }`

Non-test source hits: none.

Test-only locations: cfg-test-src=40, tests=0, benches=0, doctest=0.
Test-only feature hit counts: macros×40, rt×40.
tokio attributes (all locations): `#[tokio::test]`: 40 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-lsp

Manifest: `crates/camel-lsp/Cargo.toml`. Derived: `[dependencies]` = rt, sync, time; `[dev-dependencies]` = io-util, macros.

Current declaration: `[dependencies]` L18: `tokio = { workspace = true }`<br>`[dev-dependencies]` L22: `tokio = { workspace = true }`

Non-test source hits (every hit location; features in brackets):

- `src/debounce.rs`: 16, 70 [rt]; 15 [sync]; 71 [time]
- `src/lib.rs`: 10 [sync]

Test-only locations: cfg-test-src=95, tests=38, benches=0, doctest=0.
Test-only feature hit counts: io-util×51, macros×34, rt×52, time×30.
tokio attributes (all locations): `#[tokio::test]`: 34 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-master

Manifest: `crates/components/camel-master/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = —.

Current declaration: `[dependencies]` L16: `tokio = { workspace = true }`

Non-test source hits (every hit location; features in brackets):

- `src/consumer.rs`: 6 [rt]; 18 [sync]
- `src/leadership.rs`: 50, 161 [macros]; 44, 48, 155, 421 [rt]; 38, 43, 46, 253 [sync]; 10 [time]
- `src/supervision.rs`: 137, 321 [macros]; 90, 414, 418 [rt]; 88 [sync]; 8, 323 [time]

Test-only locations: cfg-test-src=118, tests=13, benches=0, doctest=0.
Test-only feature hit counts: macros×55, rt×65, sync×55, time×9.
tokio attributes (all locations): `#[tokio::test]`: 53 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-otel

Manifest: `crates/services/camel-otel/Cargo.toml`. Derived: `[dependencies]` = —; `[dev-dependencies]` = macros, net, rt, rt-multi-thread, sync, time.

Current declaration: `[dependencies]` L22: `tokio.workspace = true`<br>`[dev-dependencies]` L36: `tokio = { workspace = true }`

Non-test source hits: none.

Test-only locations: cfg-test-src=19, tests=10, benches=0, doctest=1.
Test-only feature hit counts: macros×20, net×1, rt×23, rt-multi-thread×1, sync×1, time×4.
tokio attributes (all locations): `#[tokio::test]`: 20 (multi_thread: 1, current_thread: 0, start_paused: 0); `#[tokio::main]`: 1.

### camel-platform-kubernetes

Manifest: `crates/platforms/camel-platform-kubernetes/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = test-util.

Current declaration: `[dependencies]` L16: `tokio = { workspace = true }`<br>`[dev-dependencies]` L28: `tokio = { workspace = true, features = ["macros", "rt-multi-thread", "test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/leadership_fsm.rs`: 215 [time]
- `src/platform_service.rs`: 389, 540 [macros]; 24, 185, 255, 523 [rt]; 23 [sync]; 394, 541 [time]

Test-only locations: cfg-test-src=13, tests=4, benches=0, doctest=0.
Test-only feature hit counts: macros×11, rt×11, time×6, test-util×1.
tokio attributes (all locations): `#[tokio::test]`: 11 (multi_thread: 0, current_thread: 0, start_paused: 1); `#[tokio::main]`: 0.

### camel-processor

Manifest: `crates/camel-processor/Cargo.toml`. Derived: `[dependencies]` = macros, rt, sync, time; `[dev-dependencies]` = rt-multi-thread, test-util.

Current declaration: `[dependencies]` L29: `tokio.workspace = true`<br>`[dev-dependencies]` L45: `tokio = { workspace = true, features = ["macros", "rt", "test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/aggregator.rs`: 555, 1042 [macros]; 9, 553, 1041 [rt]; 8 [sync]; 453, 557, 1043 [time]
- `src/cache_eip.rs`: 62, 69 [sync]
- `src/content_enricher.rs`: 58, 70 [sync]
- `src/delayer.rs`: 51 [time]
- `src/error_handler.rs`: 446, 890 [time]
- `src/multicast_segment.rs`: 13, 143 [rt]; 131, 159 [sync]; 219 [time]
- `src/recipient_list.rs`: 5, 83 [rt]
- `src/resequencer/batch.rs`: 14, 481 [sync]
- `src/resequencer/mod.rs`: 16, 209, 236 [rt]; 15, 90, 354 [sync]; 426, 460 [time]
- `src/resequencer/stream.rs`: 205 [macros]; 14, 204 [rt]; 13 [sync]; 206 [time]
- `src/split_segment.rs`: 9, 248 [rt]; 239, 264 [sync]
- `src/tar_splitter.rs`: 298, 364 [rt]; 21 [sync]
- `src/throttler.rs`: 151 [rt]; 142 [time]
- `src/wire_tap.rs`: 357, 372 [macros]; 356, 371 [no feature (core io trait)]; 9 [sync]; 239 [time]
- `src/zip_splitter.rs`: 130 [rt]; 8 [sync]

Test-only locations: cfg-test-src=893, tests=32, benches=15, doctest=0.
Test-only feature hit counts: macros×737, rt×774, rt-multi-thread×27, sync×41, time×109, test-util×7.
tokio attributes (all locations): `#[tokio::test]`: 734 (multi_thread: 18, current_thread: 1, start_paused: 7); `#[tokio::main]`: 0.
Type-imported call hits: `src/multicast_segment.rs:143` [src; rt]; `src/recipient_list.rs:83` [src; rt]; `src/split_segment.rs:248` [src; rt].

### camel-prometheus

Manifest: `crates/services/camel-prometheus/Cargo.toml`. Derived: `[dependencies]` = net, rt, sync, time; `[dev-dependencies]` = macros.

Current declaration: `[dependencies]` L20: `tokio.workspace = true`

Non-test source hits (every hit location; features in brackets):

- `src/server.rs`: 5, 34 [net]; 6 [sync]
- `src/service.rs`: 89 [net]; 9, 137 [rt]; 8 [sync]; 10 [time]
- `src/staged_listener.rs`: 16 [net]

Test-only locations: cfg-test-src=24, tests=15, benches=0, doctest=0.
Test-only feature hit counts: macros×29, rt×32, sync×1, time×6.
tokio attributes (all locations): `#[tokio::test]`: 29 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-redis-repo

Manifest: `crates/services/camel-redis-repo/Cargo.toml`. Derived: `[dependencies]` = time; `[dev-dependencies]` = io-util, macros, net, rt, test-util.

Current declaration: `[dependencies]` L21: `tokio.workspace = true`<br>`[dev-dependencies]` L28: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/executor.rs`: 194 [time]

Test-only locations: cfg-test-src=62, tests=0, benches=0, doctest=0.
Test-only feature hit counts: io-util×1, macros×53, net×1, rt×56, time×4, test-util×2.
tokio attributes (all locations): `#[tokio::test]`: 53 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

### camel-template

Manifest: `crates/components/camel-template/Cargo.toml`. Derived: `[dependencies]` = rt, time; `[dev-dependencies]` = macros, rt-multi-thread, test-util.

Current declaration: `[dependencies]` L17: `tokio = { workspace = true, features = ["rt", "time", "sync", "macros"] }`<br>`[dev-dependencies]` L41: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/reload.rs`: 157 [rt]
- `src/template_set.rs`: 260 [rt]; 272 [time]

Test-only locations: cfg-test-src=50, tests=30, benches=0, doctest=0.
Test-only feature hit counts: macros×70, rt×70, rt-multi-thread×22, time×9, test-util×2.
tokio attributes (all locations): `#[tokio::test]`: 69 (multi_thread: 22, current_thread: 0, start_paused: 1); `#[tokio::main]`: 0.

### camel-test

Manifest: `crates/camel-test/Cargo.toml`. Derived: `[dependencies]` = macros, rt, rt-multi-thread, sync, test-util, time; `[dev-dependencies]` = fs, io-util, net, process.

Current declaration: `[dependencies]` L30: `tokio = { workspace = true, features = ["test-util"] }`

Non-test source hits (every hit location; features in brackets):

- `src/bin/jms_crash_probe.rs`: 69 [macros, rt-multi-thread]; 169, 217, 323 [time]
- `src/harness.rs`: 196, 198, 200, 207 [rt]; 15 [sync]; 72 [time + test-util]
- `src/time.rs`: 22, 27 [time + test-util]

Test-only locations: cfg-test-src=19, tests=1429, benches=0, doctest=2.
Test-only feature hit counts: fs×5, io-util×6, macros×721, net×23, process×8, rt×806, rt-multi-thread×647, sync×35, time×560, test-util×21.
tokio attributes (all locations): `#[tokio::test]`: 716 (multi_thread: 646, current_thread: 0, start_paused: 0); `#[tokio::main]`: 1.

### camel-xj

Manifest: `crates/components/camel-xj/Cargo.toml`. Derived: `[dependencies]` = rt, rt-multi-thread, sync, time; `[dev-dependencies]` = macros.

Current declaration: `[dependencies]` L15: `tokio = { workspace = true, features = ["sync", "rt", "time", "rt-multi-thread"] }`<br>`[dev-dependencies]` L25: `tokio = { workspace = true, features = ["macros"] }`

Non-test source hits (every hit location; features in brackets):

- `src/component.rs`: 18, 34, 464, 465, 467 [rt]; 39 [rt-multi-thread]; 19 [sync]; 255 [time]
- `src/health.rs`: 10 [sync]; 84 [time]

Test-only locations: cfg-test-src=24, tests=19, benches=0, doctest=0.
Test-only feature hit counts: macros×27, rt×28, rt-multi-thread×13, sync×10, time×5.
tokio attributes (all locations): `#[tokio::test]`: 27 (multi_thread: 13, current_thread: 1, start_paused: 0); `#[tokio::main]`: 0.
Type-imported call hits: `src/component.rs:465` [src; rt].

### camel-xslt

Manifest: `crates/components/camel-xslt/Cargo.toml`. Derived: `[dependencies]` = rt, sync, time; `[dev-dependencies]` = macros, net.

Current declaration: `[dependencies]` L27: `tokio = { workspace = true, features = ["sync", "rt"] }`

Non-test source hits (every hit location; features in brackets):

- `src/client.rs`: 338 [rt]; 12 [sync]
- `src/component.rs`: 14 [sync]; 226 [time]
- `src/endpoint.rs`: 9 [sync]
- `src/health.rs`: 10 [sync]; 98 [time]
- `src/producer.rs`: 196, 211 [rt]; 10 [sync]

Test-only locations: cfg-test-src=44, tests=5, benches=0, doctest=0.
Test-only feature hit counts: macros×36, net×1, rt×35, sync×5, time×6.
tokio attributes (all locations): `#[tokio::test]`: 34 (multi_thread: 0, current_thread: 0, start_paused: 0); `#[tokio::main]`: 0.

## Kernel default-feature proof

Command (byte-exact, run from the worktree root):

```text
grep -rEn 'tokio::(spawn|time|sync|select|io|fs|net)' \
  crates/camel-api crates/camel-core \
  crates/components/camel-component-api crates/camel-processor
```

Output: 827 hits (raw: `raw-audit/kernel-grep.txt`). Every
hit names its covering feature and the declaration (`deps` or `dev`) that
carries it. Comment/prose lines and the two Markdown documentation lines are
raw-grep matches only (not usage); they require no feature. No hit is
uncovered; see the `UNCOVERED` marker legend — the table contains zero of them.

| # | hit (file:line) | matched | location | covering feature → declared set |
|---|---|---|---|---|
| 1 | `crates/camel-api/src/platform.rs:7` | `tokio::sync` | src | sync→deps |
| 2 | `crates/camel-api/src/platform.rs:68` | `tokio::sync` | src | sync→deps |
| 3 | `crates/camel-api/src/platform.rs:79` | `tokio::sync` | src | sync→deps |
| 4 | `crates/camel-api/src/platform.rs:115` | `tokio::time` | src | time→deps |
| 5 | `crates/camel-api/src/platform.rs:179` | `tokio::sync` | src | sync→deps |
| 6 | `crates/camel-api/src/platform.rs:190` | `tokio::spawn` | src | rt→deps |
| 7 | `crates/camel-api/src/transaction/join.rs:245` | `tokio::spawn` | cfg-test | rt→deps |
| 8 | `crates/camel-api/src/body.rs:15` | `tokio::io` | src | no feature (core io trait) |
| 9 | `crates/camel-api/src/body.rs:16` | `tokio::sync` | src | sync→deps |
| 10 | `crates/camel-api/src/body.rs:51` | `tokio::sync` | doctest | sync→deps |
| 11 | `crates/camel-api/src/body.rs:289` | `tokio::io` | src | io-util→deps |
| 12 | `crates/camel-api/src/body.rs:650` | `tokio::io` | cfg-test | io-util→deps |
| 13 | `crates/camel-api/src/body.rs:660` | `tokio::io` | cfg-test | io-util→deps |
| 14 | `crates/camel-api/src/body.rs:670` | `tokio::io` | cfg-test | io-util→deps |
| 15 | `crates/camel-api/src/body.rs:680` | `tokio::io` | cfg-test | io-util→deps |
| 16 | `crates/camel-api/src/body.rs:691` | `tokio::io` | cfg-test | io-util→deps |
| 17 | `crates/camel-api/src/body.rs:701` | `tokio::io` | cfg-test | io-util→deps |
| 18 | `crates/camel-api/src/body.rs:724` | `tokio::io` | cfg-test | io-util→deps |
| 19 | `crates/camel-api/src/body_converter.rs:287` | `tokio::sync` | cfg-test | sync→deps |
| 20 | `crates/camel-api/src/in_flight.rs:31` | `tokio::sync` | src | sync→deps |
| 21 | `crates/camel-api/src/in_flight.rs:39` | `tokio::sync` | src | sync→deps |
| 22 | `crates/camel-api/src/in_flight.rs:68` | `tokio::sync` | src | sync→deps |
| 23 | `crates/camel-api/src/in_flight.rs:189` | `tokio::time` | cfg-test | time→deps |
| 24 | `crates/camel-api/src/in_flight.rs:196` | `tokio::time` | cfg-test | time→deps |
| 25 | `crates/camel-api/src/in_flight.rs:212` | `tokio::time` | cfg-test | time→deps |
| 26 | `crates/camel-api/src/in_flight.rs:215` | `tokio::time` | cfg-test | time→deps |
| 27 | `crates/camel-api/src/layer.rs:197` | `tokio::time` | doctest | time→deps |
| 28 | `crates/camel-api/src/layer.rs:205` | `tokio::time` | doctest | time→deps |
| 29 | `crates/camel-api/src/layer.rs:369` | `tokio::time` | cfg-test | time→deps |
| 30 | `crates/camel-api/src/layer.rs:462` | `tokio::time` | cfg-test | time→deps |
| 31 | `crates/camel-core/benches/lock_contention.rs:37` | `tokio::spawn` | benches | rt→deps |
| 32 | `crates/camel-core/src/cache/disk_offload.rs:37` | `tokio::io` | src | io-util→deps |
| 33 | `crates/camel-core/src/cache/disk_offload.rs:77` | `tokio::fs` | comment | — (no feature; prose/comment) |
| 34 | `crates/camel-core/src/cache/disk_offload.rs:80` | `tokio::fs` | src | fs→deps |
| 35 | `crates/camel-core/src/cache/disk_offload.rs:87` | `tokio::fs` | src | fs→deps |
| 36 | `crates/camel-core/src/cache/disk_offload.rs:91` | `tokio::fs` | src | fs→deps |
| 37 | `crates/camel-core/src/cache/disk_offload.rs:94` | `tokio::fs` | src | fs→deps |
| 38 | `crates/camel-core/src/cache/disk_offload.rs:95` | `tokio::fs` | src | fs→deps |
| 39 | `crates/camel-core/src/cache/disk_offload.rs:110` | `tokio::fs` | src | fs→deps |
| 40 | `crates/camel-core/src/cache/disk_offload.rs:123` | `tokio::fs` | src | fs→deps |
| 41 | `crates/camel-core/src/cache/disk_offload.rs:144` | `tokio::fs` | src | fs→deps |
| 42 | `crates/camel-core/src/cache/disk_offload.rs:164` | `tokio::fs` | src | fs→deps |
| 43 | `crates/camel-core/src/cache/disk_offload.rs:191` | `tokio::fs` | src | fs→deps |
| 44 | `crates/camel-core/src/cache/disk_offload.rs:243` | `tokio::fs` | src | fs→deps |
| 45 | `crates/camel-core/src/cache/disk_offload.rs:267` | `tokio::fs` | src | fs→deps |
| 46 | `crates/camel-core/src/cache/disk_offload.rs:314` | `tokio::fs` | comment | — (no feature; prose/comment) |
| 47 | `crates/camel-core/src/cache/disk_offload.rs:333` | `tokio::fs` | src | fs→deps |
| 48 | `crates/camel-core/src/cache/disk_offload.rs:345` | `tokio::fs` | src | fs→deps |
| 49 | `crates/camel-core/src/cache/disk_offload.rs:376` | `tokio::fs` | src | fs→deps |
| 50 | `crates/camel-core/src/cache/disk_offload.rs:445` | `tokio::spawn` | src | rt→deps |
| 51 | `crates/camel-core/src/cache/disk_offload.rs:446` | `tokio::time` | src | time→deps |
| 52 | `crates/camel-core/src/cache/disk_offload.rs:448` | `tokio::select` | src | macros→deps |
| 53 | `crates/camel-core/src/cache/disk_offload_reclaim_tests.rs:335` | `tokio::time` | cfg-test | time→deps |
| 54 | `crates/camel-core/src/cache/disk_offload_tests.rs:475` | `tokio::time` | cfg-test | time→deps |
| 55 | `crates/camel-core/src/cache/disk_offload_tests.rs:844` | `tokio::time` | cfg-test | time→deps |
| 56 | `crates/camel-core/src/cache/disk_offload_tests.rs:855` | `tokio::time` | comment | — (no feature; prose/comment) |
| 57 | `crates/camel-core/src/cache/disk_offload_tests.rs:880` | `tokio::time` | cfg-test | time→deps |
| 58 | `crates/camel-core/src/cache/memory.rs:195` | `tokio::time` | cfg-test | time→deps |
| 59 | `crates/camel-core/src/cache/memory.rs:280` | `tokio::time` | cfg-test | time→deps |
| 60 | `crates/camel-core/src/cache/redb.rs:156` | `tokio::spawn` | src | rt→deps |
| 61 | `crates/camel-core/src/cache/redb.rs:157` | `tokio::time` | src | time→deps |
| 62 | `crates/camel-core/src/cache/redb.rs:159` | `tokio::select` | src | macros→deps |
| 63 | `crates/camel-core/src/cache/redb.rs:908` | `tokio::time` | cfg-test | time→deps |
| 64 | `crates/camel-core/src/cache/redb.rs:944` | `tokio::time` | cfg-test | time→deps |
| 65 | `crates/camel-core/src/cache/redb.rs:981` | `tokio::time` | cfg-test | time→deps |
| 66 | `crates/camel-core/src/context_builder.rs:65` | `tokio::spawn` | src | rt→deps |
| 67 | `crates/camel-core/src/context_builder.rs:68` | `tokio::time` | src | time→deps |
| 68 | `crates/camel-core/src/context_builder.rs:71` | `tokio::select` | src | macros→deps |
| 69 | `crates/camel-core/src/context_builder.rs:348` | `tokio::sync` | src | sync→deps |
| 70 | `crates/camel-core/src/context_tests.rs:1559` | `tokio::time` | cfg-test | time→deps |
| 71 | `crates/camel-core/src/context_tests.rs:1695` | `tokio::time` | cfg-test | time→deps |
| 72 | `crates/camel-core/src/context_tests.rs:1723` | `tokio::time` | cfg-test | time→deps |
| 73 | `crates/camel-core/src/datasource.rs:9` | `tokio::sync` | comment | — (no feature; prose/comment) |
| 74 | `crates/camel-core/src/datasource.rs:22` | `tokio::sync` | src | sync→deps |
| 75 | `crates/camel-core/src/health_registry.rs:9` | `tokio::time` | comment | — (no feature; prose/comment) |
| 76 | `crates/camel-core/src/health_registry.rs:10` | `tokio::time` | comment | — (no feature; prose/comment) |
| 77 | `crates/camel-core/src/health_registry.rs:167` | `tokio::time` | src | time→deps |
| 78 | `crates/camel-core/src/health_registry.rs:558` | `tokio::time` | cfg-test | time→deps |
| 79 | `crates/camel-core/src/health_registry.rs:608` | `tokio::spawn` | cfg-test | rt→deps |
| 80 | `crates/camel-core/src/health_registry.rs:609` | `tokio::time` | cfg-test | time→deps |
| 81 | `crates/camel-core/src/health_registry.rs:822` | `tokio::spawn` | cfg-test | rt→deps |
| 82 | `crates/camel-core/src/health_registry.rs:832` | `tokio::spawn` | cfg-test | rt→deps |
| 83 | `crates/camel-core/src/health_registry.rs:886` | `tokio::time` | cfg-test | time→deps |
| 84 | `crates/camel-core/src/health_registry.rs:901` | `tokio::time` | cfg-test | time→deps |
| 85 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:25` | `tokio::sync` | src | sync→deps |
| 86 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:467` | `tokio::select` | src | macros→deps |
| 87 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:525` | `tokio::time` | src | time→deps |
| 88 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:528` | `tokio::select` | src | macros→deps |
| 89 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:661` | `tokio::select` | src | macros→deps |
| 90 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:687` | `tokio::time` | src | time→deps |
| 91 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:690` | `tokio::select` | src | macros→deps |
| 92 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:696` | `tokio::time` | src | time→deps |
| 93 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:699` | `tokio::time` | src | time→deps |
| 94 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1064` | `tokio::sync` | cfg-test | sync→deps |
| 95 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1176` | `tokio::time` | cfg-test | rt→deps, time→deps |
| 96 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1181` | `tokio::time` | cfg-test | time→deps |
| 97 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1188` | `tokio::time` | cfg-test | time→deps |
| 98 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1224` | `tokio::spawn` | cfg-test | rt→deps |
| 99 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1244` | `tokio::time` | cfg-test | time→deps |
| 100 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1768` | `tokio::time` | cfg-test | time→deps, test-util→dev |
| 101 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1824` | `tokio::time` | cfg-test | time→deps, test-util→dev |
| 102 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1880` | `tokio::time` | cfg-test | time→deps, test-util→dev |
| 103 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1962` | `tokio::time` | cfg-test | time→deps, test-util→dev |
| 104 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1965` | `tokio::time` | cfg-test | time→deps, test-util→dev |
| 105 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1972` | `tokio::time` | cfg-test | time→deps, test-util→dev |
| 106 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:2047` | `tokio::time` | cfg-test | time→deps, test-util→dev |
| 107 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:2054` | `tokio::time` | cfg-test | time→deps |
| 108 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:2058` | `tokio::time` | cfg-test | time→deps |
| 109 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:2131` | `tokio::time` | cfg-test | time→deps, test-util→dev |
| 110 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:2569` | `tokio::time` | cfg-test | time→deps, test-util→dev |
| 111 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:2701` | `tokio::spawn` | cfg-test | rt→deps |
| 112 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:2721` | `tokio::time` | cfg-test | time→deps |
| 113 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:2736` | `tokio::time` | cfg-test | time→deps |
| 114 | `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:2834` | `tokio::time` | cfg-test | time→deps, test-util→dev |
| 115 | `crates/camel-core/src/hot_reload/application/drain.rs:62` | `tokio::time` | src | time→deps |
| 116 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:18` | `tokio::sync` | cfg-test | sync→deps |
| 117 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:19` | `tokio::time` | cfg-test | time→deps |
| 118 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:76` | `tokio::sync` | cfg-test | sync→deps |
| 119 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:105` | `tokio::sync` | cfg-test | sync→deps |
| 120 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:252` | `tokio::spawn` | cfg-test | rt→deps |
| 121 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:331` | `tokio::spawn` | cfg-test | rt→deps |
| 122 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:336` | `tokio::spawn` | cfg-test | rt→deps |
| 123 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:337` | `tokio::time` | cfg-test | time→deps |
| 124 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:384` | `tokio::spawn` | cfg-test | rt→deps |
| 125 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:385` | `tokio::time` | cfg-test | time→deps |
| 126 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:435` | `tokio::spawn` | cfg-test | rt→deps |
| 127 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:436` | `tokio::time` | cfg-test | time→deps |
| 128 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:467` | `tokio::spawn` | cfg-test | rt→deps |
| 129 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:579` | `tokio::time` | cfg-test | time→deps |
| 130 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:580` | `tokio::time` | cfg-test | time→deps |
| 131 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:584` | `tokio::time` | cfg-test | time→deps |
| 132 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:631` | `tokio::time` | cfg-test | time→deps |
| 133 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:634` | `tokio::time` | cfg-test | time→deps |
| 134 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:637` | `tokio::time` | cfg-test | time→deps |
| 135 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:802` | `tokio::spawn` | cfg-test | rt→deps |
| 136 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:814` | `tokio::time` | cfg-test | time→deps |
| 137 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:853` | `tokio::spawn` | cfg-test | rt→deps |
| 138 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:869` | `tokio::spawn` | cfg-test | rt→deps |
| 139 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:1334` | `tokio::time` | cfg-test | time→deps |
| 140 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:1337` | `tokio::time` | cfg-test | time→deps |
| 141 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:1341` | `tokio::time` | cfg-test | time→deps |
| 142 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:1360` | `tokio::spawn` | cfg-test | rt→deps |
| 143 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher_tests.rs:1374` | `tokio::spawn` | cfg-test | rt→deps |
| 144 | `crates/camel-core/src/lifecycle/adapters/in_memory.rs:6` | `tokio::sync` | src | sync→deps |
| 145 | `crates/camel-core/src/lifecycle/adapters/pipeline_runtime.rs:120` | `tokio::spawn` | cfg-test | rt→deps |
| 146 | `crates/camel-core/src/lifecycle/adapters/redb_journal.rs:1203` | `tokio::spawn` | cfg-test | rt→deps |
| 147 | `crates/camel-core/src/lifecycle/adapters/redb_journal.rs:1208` | `tokio::time` | cfg-test | time→deps |
| 148 | `crates/camel-core/src/lifecycle/adapters/route_controller.rs:10` | `tokio::sync` | src | sync→deps |
| 149 | `crates/camel-core/src/lifecycle/adapters/route_controller.rs:1162` | `tokio::sync` | src | sync→deps |
| 150 | `crates/camel-core/src/lifecycle/adapters/route_controller.rs:1167` | `tokio::spawn` | src | rt→deps |
| 151 | `crates/camel-core/src/lifecycle/adapters/route_controller.rs:1169` | `tokio::select` | src | macros→deps |
| 152 | `crates/camel-core/src/lifecycle/adapters/route_controller.rs:1226` | `tokio::select` | src | macros→deps |
| 153 | `crates/camel-core/src/lifecycle/adapters/route_controller.rs:1462` | `tokio::spawn` | src | rt→deps |
| 154 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:15` | `tokio::sync` | cfg-test | sync→deps |
| 155 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:16` | `tokio::time` | cfg-test | time→deps |
| 156 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:107` | `tokio::sync` | cfg-test | sync→deps |
| 157 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:115` | `tokio::sync` | cfg-test | sync→deps |
| 158 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:193` | `tokio::time` | cfg-test | time→deps |
| 159 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:194` | `tokio::time` | cfg-test | time→deps |
| 160 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:198` | `tokio::time` | cfg-test | time→deps |
| 161 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:206` | `tokio::time` | cfg-test | time→deps |
| 162 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:209` | `tokio::time` | cfg-test | time→deps |
| 163 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:213` | `tokio::time` | cfg-test | time→deps |
| 164 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:281` | `tokio::spawn` | cfg-test | rt→deps |
| 165 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:310` | `tokio::sync` | cfg-test | sync→deps |
| 166 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:480` | `tokio::spawn` | cfg-test | rt→deps |
| 167 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:493` | `tokio::time` | cfg-test | time→deps |
| 168 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:530` | `tokio::spawn` | cfg-test | rt→deps |
| 169 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:599` | `tokio::spawn` | cfg-test | rt→deps |
| 170 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:614` | `tokio::spawn` | cfg-test | rt→deps |
| 171 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:670` | `tokio::spawn` | cfg-test | rt→deps |
| 172 | `crates/camel-core/src/lifecycle/adapters/route_controller_dispatch_cancel_tests.rs:681` | `tokio::spawn` | cfg-test | rt→deps |
| 173 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:12` | `tokio::sync` | cfg-test | sync→deps |
| 174 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:13` | `tokio::time` | cfg-test | time→deps |
| 175 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:101` | `tokio::sync` | cfg-test | sync→deps |
| 176 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:108` | `tokio::sync` | cfg-test | sync→deps |
| 177 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:168` | `tokio::time` | cfg-test | time→deps |
| 178 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:169` | `tokio::time` | cfg-test | time→deps |
| 179 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:173` | `tokio::time` | cfg-test | time→deps |
| 180 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:181` | `tokio::time` | cfg-test | time→deps |
| 181 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:184` | `tokio::time` | cfg-test | time→deps |
| 182 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:188` | `tokio::time` | cfg-test | time→deps |
| 183 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:196` | `tokio::time` | cfg-test | time→deps |
| 184 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:199` | `tokio::time` | cfg-test | time→deps |
| 185 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:203` | `tokio::time` | cfg-test | time→deps |
| 186 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:260` | `tokio::sync` | cfg-test | sync→deps |
| 187 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:261` | `tokio::spawn` | cfg-test | rt→deps |
| 188 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:835` | `tokio::sync` | cfg-test | sync→deps |
| 189 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:836` | `tokio::spawn` | cfg-test | rt→deps |
| 190 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:889` | `tokio::sync` | cfg-test | sync→deps |
| 191 | `crates/camel-core/src/lifecycle/adapters/route_controller_drainclaim_tests.rs:891` | `tokio::spawn` | cfg-test | rt→deps |
| 192 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:501` | `tokio::time` | cfg-test | time→deps |
| 193 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:597` | `tokio::time` | cfg-test | time→deps |
| 194 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:758` | `tokio::time` | cfg-test | time→deps |
| 195 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:788` | `tokio::sync` | cfg-test | sync→deps |
| 196 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:789` | `tokio::sync` | cfg-test | sync→deps |
| 197 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:829` | `tokio::time` | cfg-test | time→deps |
| 198 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:850` | `tokio::time` | cfg-test | time→deps |
| 199 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:869` | `tokio::time` | cfg-test | time→deps |
| 200 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:880` | `tokio::time` | cfg-test | time→deps |
| 201 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:1367` | `tokio::spawn` | cfg-test | rt→deps |
| 202 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:1368` | `tokio::time` | cfg-test | time→deps |
| 203 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:1525` | `tokio::time` | cfg-test | time→deps |
| 204 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:1816` | `tokio::time` | cfg-test | time→deps |
| 205 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:1820` | `tokio::time` | cfg-test | time→deps |
| 206 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:1851` | `tokio::spawn` | cfg-test | rt→deps |
| 207 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:1922` | `tokio::spawn` | cfg-test | rt→deps |
| 208 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:1980` | `tokio::spawn` | cfg-test | rt→deps |
| 209 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2013` | `tokio::spawn` | cfg-test | rt→deps |
| 210 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2164` | `tokio::sync` | cfg-test | sync→deps |
| 211 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2165` | `tokio::sync` | cfg-test | sync→deps |
| 212 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2203` | `tokio::time` | cfg-test | time→deps |
| 213 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2235` | `tokio::sync` | cfg-test | sync→deps |
| 214 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2236` | `tokio::sync` | cfg-test | sync→deps |
| 215 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2264` | `tokio::sync` | cfg-test | sync→deps |
| 216 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2265` | `tokio::sync` | cfg-test | sync→deps |
| 217 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2293` | `tokio::sync` | cfg-test | sync→deps |
| 218 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2294` | `tokio::sync` | cfg-test | sync→deps |
| 219 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2371` | `tokio::time` | cfg-test | time→deps |
| 220 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2470` | `tokio::sync` | cfg-test | sync→deps |
| 221 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2689` | `tokio::sync` | cfg-test | sync→deps |
| 222 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2694` | `tokio::sync` | cfg-test | sync→deps |
| 223 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2790` | `tokio::time` | cfg-test | time→deps |
| 224 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2854` | `tokio::sync` | cfg-test | sync→deps |
| 225 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2858` | `tokio::sync` | cfg-test | sync→deps |
| 226 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2931` | `tokio::time` | cfg-test | time→deps |
| 227 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:2977` | `tokio::sync` | cfg-test | sync→deps |
| 228 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3003` | `tokio::sync` | cfg-test | sync→deps |
| 229 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3029` | `tokio::sync` | cfg-test | sync→deps |
| 230 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3066` | `tokio::time` | cfg-test | time→deps |
| 231 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3072` | `tokio::time` | cfg-test | time→deps |
| 232 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3096` | `tokio::time` | cfg-test | time→deps |
| 233 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3597` | `tokio::spawn` | cfg-test | rt→deps |
| 234 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3599` | `tokio::select` | cfg-test | macros→deps |
| 235 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3602` | `tokio::time` | cfg-test | time→deps |
| 236 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3815` | `tokio::spawn` | cfg-test | rt→deps |
| 237 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3817` | `tokio::select` | cfg-test | macros→deps |
| 238 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3820` | `tokio::time` | cfg-test | time→deps |
| 239 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:3928` | `tokio::time` | cfg-test | time→deps |
| 240 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4019` | `tokio::time` | cfg-test | time→deps |
| 241 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4198` | `tokio::time` | cfg-test | time→deps |
| 242 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4200` | `tokio::time` | cfg-test | time→deps |
| 243 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4314` | `tokio::time` | cfg-test | time→deps |
| 244 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4316` | `tokio::time` | cfg-test | time→deps |
| 245 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4412` | `tokio::time` | cfg-test | time→deps |
| 246 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4442` | `tokio::time` | cfg-test | time→deps |
| 247 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4491` | `tokio::sync` | cfg-test | sync→deps |
| 248 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4561` | `tokio::sync` | cfg-test | sync→deps |
| 249 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4562` | `tokio::sync` | cfg-test | sync→deps |
| 250 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4589` | `tokio::sync` | cfg-test | sync→deps |
| 251 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4590` | `tokio::sync` | cfg-test | sync→deps |
| 252 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4618` | `tokio::sync` | cfg-test | sync→deps |
| 253 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4619` | `tokio::sync` | cfg-test | sync→deps |
| 254 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4647` | `tokio::sync` | cfg-test | sync→deps |
| 255 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4648` | `tokio::sync` | cfg-test | sync→deps |
| 256 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4686` | `tokio::sync` | cfg-test | sync→deps |
| 257 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4687` | `tokio::sync` | cfg-test | sync→deps |
| 258 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4719` | `tokio::sync` | cfg-test | sync→deps |
| 259 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4720` | `tokio::sync` | cfg-test | sync→deps |
| 260 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4751` | `tokio::sync` | cfg-test | sync→deps |
| 261 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4760` | `tokio::sync` | cfg-test | sync→deps |
| 262 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4761` | `tokio::sync` | cfg-test | sync→deps |
| 263 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4764` | `tokio::sync` | cfg-test | sync→deps |
| 264 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4765` | `tokio::sync` | cfg-test | sync→deps |
| 265 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4796` | `tokio::time` | cfg-test | time→deps |
| 266 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4797` | `tokio::time` | cfg-test | time→deps |
| 267 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4807` | `tokio::time` | cfg-test | time→deps |
| 268 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4817` | `tokio::spawn` | cfg-test | rt→deps |
| 269 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4826` | `tokio::time` | cfg-test | time→deps |
| 270 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4836` | `tokio::time` | cfg-test | time→deps |
| 271 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4852` | `tokio::time` | cfg-test | time→deps |
| 272 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:4870` | `tokio::time` | cfg-test | time→deps |
| 273 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:5634` | `tokio::time` | cfg-test | time→deps |
| 274 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:5895` | `tokio::sync` | cfg-test | sync→deps |
| 275 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:5904` | `tokio::time` | cfg-test | time→deps |
| 276 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:5916` | `tokio::time` | cfg-test | time→deps |
| 277 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6056` | `tokio::sync` | cfg-test | sync→deps |
| 278 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6090` | `tokio::time` | cfg-test | time→deps |
| 279 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6098` | `tokio::time` | cfg-test | time→deps |
| 280 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6328` | `tokio::time` | cfg-test | time→deps |
| 281 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6398` | `tokio::time` | cfg-test | time→deps |
| 282 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6451` | `tokio::time` | cfg-test | time→deps |
| 283 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6508` | `tokio::sync` | cfg-test | sync→deps |
| 284 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6509` | `tokio::sync` | cfg-test | sync→deps |
| 285 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6763` | `tokio::sync` | cfg-test | sync→deps |
| 286 | `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs:6781` | `tokio::time` | cfg-test | time→deps |
| 287 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:9` | `tokio::sync` | src | sync→deps |
| 288 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:147` | `tokio::sync` | src | sync→deps |
| 289 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:463` | `tokio::sync` | src | sync→deps |
| 290 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:466` | `tokio::spawn` | src | rt→deps |
| 291 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:472` | `tokio::select` | src | macros→deps |
| 292 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:481` | `tokio::select` | src | macros→deps |
| 293 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:509` | `tokio::select` | src | macros→deps |
| 294 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:542` | `tokio::spawn` | src | rt→deps |
| 295 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:631` | `tokio::spawn` | src | rt→deps |
| 296 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:636` | `tokio::select` | src | macros→deps |
| 297 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:666` | `tokio::select` | src | macros→deps |
| 298 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:859` | `tokio::time` | src | time→deps |
| 299 | `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:899` | `tokio::time` | src | time→deps |
| 300 | `crates/camel-core/src/lifecycle/adapters/route_helpers.rs:16` | `tokio::sync` | src | sync→deps |
| 301 | `crates/camel-core/src/lifecycle/adapters/route_helpers.rs:139` | `tokio::sync` | src | sync→deps |
| 302 | `crates/camel-core/src/lifecycle/adapters/route_helpers.rs:269` | `tokio::select` | src | macros→deps |
| 303 | `crates/camel-core/src/lifecycle/adapters/route_helpers.rs:270` | `tokio::time` | src | time→deps |
| 304 | `crates/camel-core/src/lifecycle/adapters/route_helpers.rs:362` | `tokio::sync` | src | sync→deps |
| 305 | `crates/camel-core/src/lifecycle/adapters/route_registry.rs:466` | `tokio::sync` | cfg-test | sync→deps |
| 306 | `crates/camel-core/src/lifecycle/adapters/route_registry.rs:470` | `tokio::spawn` | cfg-test | rt→deps |
| 307 | `crates/camel-core/src/lifecycle/adapters/route_registry.rs:473` | `tokio::sync` | cfg-test | sync→deps |
| 308 | `crates/camel-core/src/lifecycle/adapters/step_compilers/endpoints.rs:571` | `tokio::time` | cfg-test | time→deps |
| 309 | `crates/camel-core/src/lifecycle/adapters/step_compilers/middleware.rs:240` | `tokio::time` | cfg-test | time→deps |
| 310 | `crates/camel-core/src/lifecycle/adapters/step_compilers/middleware.rs:415` | `tokio::time` | cfg-test | time→deps |
| 311 | `crates/camel-core/src/lifecycle/adapters/step_compilers/splitting.rs:11` | `tokio::sync` | src | sync→deps |
| 312 | `crates/camel-core/src/lifecycle/adapters/step_compilers/splitting.rs:1259` | `tokio::sync` | cfg-test | sync→deps |
| 313 | `crates/camel-core/src/lifecycle/adapters/step_compilers/splitting.rs:1662` | `tokio::sync` | cfg-test | sync→deps |
| 314 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:51` | `tokio::sync` | cfg-test | sync→deps |
| 315 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:293` | `tokio::spawn` | cfg-test | rt→deps |
| 316 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:380` | `tokio::time` | cfg-test | time→deps |
| 317 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:382` | `tokio::time` | cfg-test | time→deps |
| 318 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:391` | `tokio::time` | cfg-test | time→deps |
| 319 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:398` | `tokio::time` | cfg-test | time→deps |
| 320 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:401` | `tokio::time` | cfg-test | time→deps |
| 321 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:406` | `tokio::time` | cfg-test | time→deps |
| 322 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:416` | `tokio::time` | cfg-test | time→deps |
| 323 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:419` | `tokio::time` | cfg-test | time→deps |
| 324 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:454` | `tokio::time` | cfg-test | time→deps |
| 325 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:465` | `tokio::time` | cfg-test | time→deps |
| 326 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:473` | `tokio::time` | cfg-test | time→deps |
| 327 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:476` | `tokio::time` | cfg-test | time→deps |
| 328 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:479` | `tokio::time` | cfg-test | time→deps |
| 329 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:491` | `tokio::time` | cfg-test | time→deps |
| 330 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:539` | `tokio::time` | cfg-test | time→deps |
| 331 | `crates/camel-core/src/lifecycle/adapters/cohort_activation_regression.rs:545` | `tokio::time` | cfg-test | time→deps |
| 332 | `crates/camel-core/src/lifecycle/adapters/consumer_exit_tests.rs:11` | `tokio::sync` | cfg-test | sync→deps |
| 333 | `crates/camel-core/src/lifecycle/adapters/consumer_exit_tests.rs:100` | `tokio::spawn` | cfg-test | rt→deps |
| 334 | `crates/camel-core/src/lifecycle/adapters/consumer_exit_tests.rs:156` | `tokio::time` | cfg-test | time→deps |
| 335 | `crates/camel-core/src/lifecycle/adapters/consumer_exit_tests.rs:160` | `tokio::time` | cfg-test | time→deps |
| 336 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:6` | `tokio::sync` | src | sync→deps |
| 337 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:89` | `tokio::sync` | comment | — (no feature; prose/comment) |
| 338 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:151` | `tokio::select` | src | macros→deps |
| 339 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:155` | `tokio::time` | src | time→deps |
| 340 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:202` | `tokio::time` | src | time→deps |
| 341 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:264` | `tokio::spawn` | src | rt→deps |
| 342 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:334` | `tokio::spawn` | src | rt→deps |
| 343 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:355` | `tokio::time` | src | time→deps |
| 344 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:384` | `tokio::time` | src | time→deps |
| 345 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:453` | `tokio::spawn` | src | rt→deps |
| 346 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:514` | `tokio::select` | src | macros→deps |
| 347 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:611` | `tokio::spawn` | src | rt→deps |
| 348 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:669` | `tokio::select` | src | macros→deps |
| 349 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:789` | `tokio::time` | src | time→deps |
| 350 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:803` | `tokio::time` | src | time→deps |
| 351 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:804` | `tokio::time` | src | time→deps |
| 352 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:829` | `tokio::time` | src | time→deps |
| 353 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:830` | `tokio::time` | src | time→deps |
| 354 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:832` | `tokio::time` | src | time→deps |
| 355 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:858` | `tokio::time` | src | time→deps |
| 356 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:859` | `tokio::time` | src | time→deps |
| 357 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:944` | `tokio::sync` | cfg-test | sync→deps |
| 358 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:945` | `tokio::time` | cfg-test | time→deps |
| 359 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1128` | `tokio::spawn` | cfg-test | rt→deps |
| 360 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1168` | `tokio::time` | cfg-test | time→deps |
| 361 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1277` | `tokio::time` | cfg-test | time→deps |
| 362 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1462` | `tokio::time` | cfg-test | time→deps |
| 363 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1465` | `tokio::time` | cfg-test | time→deps |
| 364 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1523` | `tokio::spawn` | cfg-test | rt→deps |
| 365 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1526` | `tokio::spawn` | cfg-test | rt→deps |
| 366 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1599` | `tokio::spawn` | cfg-test | rt→deps |
| 367 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1618` | `tokio::time` | cfg-test | time→deps |
| 368 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1634` | `tokio::spawn` | cfg-test | rt→deps |
| 369 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1638` | `tokio::spawn` | cfg-test | rt→deps |
| 370 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1656` | `tokio::time` | cfg-test | time→deps |
| 371 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1925` | `tokio::time` | cfg-test | time→deps |
| 372 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1954` | `tokio::time` | cfg-test | time→deps |
| 373 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:1981` | `tokio::time` | cfg-test | time→deps |
| 374 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2018` | `tokio::time` | cfg-test | time→deps |
| 375 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2027` | `tokio::time` | cfg-test | time→deps |
| 376 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2032` | `tokio::time` | cfg-test | time→deps |
| 377 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2068` | `tokio::time` | cfg-test | time→deps |
| 378 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2076` | `tokio::time` | cfg-test | time→deps |
| 379 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2081` | `tokio::time` | cfg-test | time→deps |
| 380 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2104` | `tokio::spawn` | cfg-test | rt→deps |
| 381 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2111` | `tokio::time` | cfg-test | time→deps |
| 382 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2119` | `tokio::time` | cfg-test | time→deps |
| 383 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2124` | `tokio::time` | cfg-test | time→deps |
| 384 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2151` | `tokio::time` | cfg-test | time→deps |
| 385 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2161` | `tokio::time` | cfg-test | time→deps |
| 386 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2166` | `tokio::time` | cfg-test | time→deps |
| 387 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2195` | `tokio::time` | cfg-test | time→deps |
| 388 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2204` | `tokio::time` | cfg-test | time→deps |
| 389 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2209` | `tokio::time` | cfg-test | time→deps |
| 390 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2222` | `tokio::time` | cfg-test | time→deps |
| 391 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2245` | `tokio::spawn` | cfg-test | rt→deps |
| 392 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2254` | `tokio::time` | cfg-test | time→deps |
| 393 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2262` | `tokio::time` | cfg-test | time→deps |
| 394 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2267` | `tokio::time` | cfg-test | time→deps |
| 395 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2311` | `tokio::time` | cfg-test | time→deps |
| 396 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2322` | `tokio::time` | cfg-test | time→deps |
| 397 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2379` | `tokio::time` | cfg-test | time→deps |
| 398 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2389` | `tokio::time` | cfg-test | time→deps |
| 399 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2453` | `tokio::spawn` | cfg-test | rt→deps |
| 400 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2456` | `tokio::time` | cfg-test | time→deps |
| 401 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2472` | `tokio::time` | cfg-test | time→deps |
| 402 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2627` | `tokio::time` | cfg-test | time→deps |
| 403 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2691` | `tokio::time` | cfg-test | time→deps |
| 404 | `crates/camel-core/src/lifecycle/adapters/consumer_management.rs:2754` | `tokio::time` | cfg-test | time→deps |
| 405 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:11` | `tokio::sync` | src | sync→deps |
| 406 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:32` | `tokio::spawn` | src | rt→deps |
| 407 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:117` | `tokio::spawn` | src | rt→deps |
| 408 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:118` | `tokio::time` | src | time→deps |
| 409 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:313` | `tokio::spawn` | src | rt→deps |
| 410 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:400` | `tokio::spawn` | src | rt→deps |
| 411 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:439` | `tokio::time` | src | time→deps |
| 412 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:480` | `tokio::sync` | cfg-test | sync→deps |
| 413 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:481` | `tokio::time` | cfg-test | time→deps |
| 414 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:482` | `tokio::time` | cfg-test | time→deps |
| 415 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:649` | `tokio::spawn` | cfg-test | rt→deps |
| 416 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:998` | `tokio::spawn` | cfg-test | rt→deps |
| 417 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:1017` | `tokio::spawn` | cfg-test | rt→deps |
| 418 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:1034` | `tokio::spawn` | cfg-test | rt→deps |
| 419 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:1060` | `tokio::spawn` | cfg-test | rt→deps |
| 420 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:1077` | `tokio::spawn` | cfg-test | rt→deps |
| 421 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:1094` | `tokio::spawn` | cfg-test | rt→deps |
| 422 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:1151` | `tokio::spawn` | cfg-test | rt→deps |
| 423 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:1190` | `tokio::spawn` | cfg-test | rt→deps |
| 424 | `crates/camel-core/src/lifecycle/adapters/controller_actor.rs:1195` | `tokio::time` | cfg-test | time→deps |
| 425 | `crates/camel-core/src/lifecycle/adapters/controller_actor_commands.rs:12` | `tokio::sync` | src | sync→deps |
| 426 | `crates/camel-core/src/lifecycle/adapters/exchange_uow.rs:133` | `tokio::time` | src | time→deps |
| 427 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:20` | `tokio::sync` | cfg-test | sync→deps |
| 428 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:21` | `tokio::sync` | cfg-test | sync→deps |
| 429 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:62` | `tokio::time` | cfg-test | time→deps |
| 430 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:144` | `tokio::time` | cfg-test | time→deps |
| 431 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:165` | `tokio::time` | cfg-test | time→deps |
| 432 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:174` | `tokio::time` | cfg-test | time→deps |
| 433 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:220` | `tokio::time` | cfg-test | time→deps |
| 434 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:234` | `tokio::time` | cfg-test | time→deps |
| 435 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:255` | `tokio::time` | cfg-test | time→deps |
| 436 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:295` | `tokio::time` | cfg-test | time→deps |
| 437 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:305` | `tokio::time` | cfg-test | time→deps |
| 438 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:318` | `tokio::spawn` | cfg-test | rt→deps |
| 439 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:319` | `tokio::select` | cfg-test | macros→deps |
| 440 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:321` | `tokio::time` | cfg-test | time→deps |
| 441 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:365` | `tokio::time` | cfg-test | time→deps |
| 442 | `crates/camel-core/src/lifecycle/adapters/handshake_tests.rs:376` | `tokio::time` | cfg-test | time→deps |
| 443 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher.rs:46` | `tokio::sync` | src | sync→deps |
| 444 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher.rs:96` | `tokio::sync` | src | sync→deps |
| 445 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher.rs:117` | `tokio::sync` | cfg-test | sync→deps |
| 446 | `crates/camel-core/src/lifecycle/adapters/inline_dispatcher.rs:184` | `tokio::select` | src | macros→deps |
| 447 | `crates/camel-core/src/lifecycle/application/context_lifecycle.rs:17` | `tokio::time` | src | time→deps |
| 448 | `crates/camel-core/src/lifecycle/application/context_lifecycle.rs:361` | `tokio::time` | src | time→deps |
| 449 | `crates/camel-core/src/lifecycle/application/runtime_bus.rs:4` | `tokio::sync` | src | sync→deps |
| 450 | `crates/camel-core/src/lifecycle/cohort_activation.rs:4` | `tokio::sync` | src | sync→deps |
| 451 | `crates/camel-core/src/lifecycle/cohort_activation.rs:107` | `tokio::spawn` | cfg-test | rt→deps |
| 452 | `crates/camel-core/src/shared/observability/adapters/span_test_util.rs:27` | `tokio::sync` | cfg-test | sync→deps |
| 453 | `crates/camel-core/src/shared/observability/adapters/span_test_util.rs:34` | `tokio::sync` | cfg-test | sync→deps |
| 454 | `crates/camel-core/src/shared/observability/adapters/span_test_util.rs:46` | `tokio::sync` | cfg-test | sync→deps |
| 455 | `crates/camel-core/src/shared/observability/adapters/tracer_tests.rs:21` | `tokio::sync` | cfg-test | sync→deps |
| 456 | `crates/camel-core/src/shared/observability/adapters/tracer_tests.rs:712` | `tokio::time` | cfg-test | time→deps |
| 457 | `crates/camel-core/src/shared/observability/adapters/tracer_tests.rs:737` | `tokio::time` | cfg-test | time→deps |
| 458 | `crates/camel-core/src/shared/observability/adapters/tracer_tests.rs:745` | `tokio::time` | cfg-test | time→deps |
| 459 | `crates/camel-core/src/step/function_step.rs:56` | `tokio::time` | src | time→deps |
| 460 | `crates/camel-core/src/step/function_step.rs:478` | `tokio::time` | cfg-test | time→deps |
| 461 | `crates/camel-core/src/transacted_segment.rs:228` | `tokio::time` | src | time→deps |
| 462 | `crates/camel-core/src/transacted_segment.rs:269` | `tokio::time` | src | time→deps |
| 463 | `crates/camel-core/src/transacted_segment.rs:270` | `tokio::select` | src | macros→deps |
| 464 | `crates/camel-core/src/transacted_segment.rs:275` | `tokio::time` | src | time→deps |
| 465 | `crates/camel-core/src/transacted_segment.rs:288` | `tokio::time` | src | time→deps |
| 466 | `crates/camel-core/src/transacted_segment.rs:302` | `tokio::select` | src | macros→deps |
| 467 | `crates/camel-core/src/transacted_segment.rs:304` | `tokio::time` | src | time→deps |
| 468 | `crates/camel-core/src/transacted_segment.rs:330` | `tokio::time` | src | time→deps |
| 469 | `crates/camel-core/src/transacted_segment.rs:331` | `tokio::time` | src | time→deps |
| 470 | `crates/camel-core/src/transacted_segment.rs:359` | `tokio::time` | src | time→deps |
| 471 | `crates/camel-core/src/transacted_segment.rs:439` | `tokio::time` | src | time→deps |
| 472 | `crates/camel-core/src/transacted_segment.rs:477` | `tokio::select` | src | macros→deps |
| 473 | `crates/camel-core/src/transacted_segment.rs:539` | `tokio::sync` | cfg-test | sync→deps |
| 474 | `crates/camel-core/src/transacted_segment.rs:1698` | `tokio::spawn` | cfg-test | rt→deps |
| 475 | `crates/camel-core/src/transacted_segment.rs:1739` | `tokio::spawn` | cfg-test | rt→deps |
| 476 | `crates/camel-core/src/transacted_segment.rs:1945` | `tokio::spawn` | cfg-test | rt→deps |
| 477 | `crates/camel-core/src/transacted_segment.rs:1949` | `tokio::time` | cfg-test | time→deps |
| 478 | `crates/camel-core/src/transacted_segment.rs:1958` | `tokio::time` | cfg-test | time→deps |
| 479 | `crates/camel-core/tests/arc_snapshot_concurrency.rs:16` | `tokio::sync` | tests | sync→deps |
| 480 | `crates/camel-core/tests/arc_snapshot_concurrency.rs:17` | `tokio::time` | tests | time→deps |
| 481 | `crates/camel-core/tests/arc_snapshot_concurrency.rs:94` | `tokio::spawn` | tests | rt→deps |
| 482 | `crates/camel-core/tests/arc_snapshot_concurrency.rs:123` | `tokio::spawn` | tests | rt→deps |
| 483 | `crates/camel-core/tests/business_error_propagation_tests.rs:68` | `tokio::time` | tests | time→deps |
| 484 | `crates/camel-core/tests/business_error_propagation_tests.rs:83` | `tokio::time` | tests | time→deps |
| 485 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:68` | `tokio::sync` | tests | sync→deps |
| 486 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:70` | `tokio::sync` | tests | sync→deps |
| 487 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:81` | `tokio::sync` | tests | sync→deps |
| 488 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:82` | `tokio::sync` | tests | sync→deps |
| 489 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:253` | `tokio::spawn` | tests | rt→deps |
| 490 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:260` | `tokio::time` | tests | time→deps |
| 491 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:263` | `tokio::time` | tests | time→deps |
| 492 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:266` | `tokio::time` | tests | time→deps |
| 493 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:277` | `tokio::spawn` | tests | rt→deps |
| 494 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:280` | `tokio::time` | tests | time→deps |
| 495 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:292` | `tokio::time` | tests | time→deps |
| 496 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:295` | `tokio::time` | tests | time→deps |
| 497 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:299` | `tokio::time` | tests | time→deps |
| 498 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:304` | `tokio::time` | tests | time→deps |
| 499 | `crates/camel-core/tests/cb_fallback_lifecycle_test.rs:313` | `tokio::time` | tests | time→deps |
| 500 | `crates/camel-core/tests/expression_failure_propagation_test.rs:117` | `tokio::time` | tests | time→deps |
| 501 | `crates/camel-core/tests/expression_failure_propagation_test.rs:132` | `tokio::time` | tests | time→deps |
| 502 | `crates/camel-core/tests/hot_reload.rs:197` | `tokio::spawn` | tests | rt→deps |
| 503 | `crates/camel-core/tests/route_interception/bare_controller_cohort.rs:73` | `tokio::spawn` | tests | rt→deps |
| 504 | `crates/camel-core/tests/route_interception/bare_controller_cohort.rs:83` | `tokio::time` | tests | time→deps |
| 505 | `crates/camel-core/tests/route_interception/bare_controller_cohort.rs:93` | `tokio::time` | tests | time→deps |
| 506 | `crates/camel-core/tests/route_interception/divert.rs:15` | `tokio::sync` | tests | sync→deps |
| 507 | `crates/camel-core/tests/route_interception/divert.rs:132` | `tokio::time` | tests | time→deps |
| 508 | `crates/camel-core/tests/route_interception/seda_startup_activation.rs:136` | `tokio::sync` | tests | sync→deps |
| 509 | `crates/camel-core/tests/route_interception/seda_startup_activation.rs:150` | `tokio::time` | tests | time→deps |
| 510 | `crates/camel-core/tests/route_interception/support.rs:16` | `tokio::sync` | tests | sync→deps |
| 511 | `crates/camel-core/tests/route_interception/support.rs:117` | `tokio::time` | tests | time→deps |
| 512 | `crates/camel-core/tests/runtime_commands_test.rs:22` | `tokio::sync` | tests | sync→deps |
| 513 | `crates/camel-core/tests/runtime_consistency_test.rs:39` | `tokio::spawn` | tests | rt→deps |
| 514 | `crates/camel-core/tests/runtime_consistency_test.rs:112` | `tokio::time` | tests | time→deps |
| 515 | `crates/camel-core/tests/runtime_consistency_test.rs:172` | `tokio::time` | tests | time→deps |
| 516 | `crates/camel-core/tests/runtime_consistency_test.rs:259` | `tokio::time` | tests | time→deps |
| 517 | `crates/camel-core/tests/runtime_consistency_test.rs:300` | `tokio::time` | tests | time→deps |
| 518 | `crates/camel-core/tests/runtime_consistency_test.rs:328` | `tokio::time` | tests | time→deps |
| 519 | `crates/camel-core/tests/runtime_consistency_test.rs:361` | `tokio::time` | tests | time→deps |
| 520 | `crates/camel-core/tests/runtime_consistency_test.rs:383` | `tokio::time` | tests | time→deps |
| 521 | `crates/camel-core/tests/runtime_consistency_test.rs:399` | `tokio::time` | tests | time→deps |
| 522 | `crates/camel-core/tests/runtime_consistency_test.rs:415` | `tokio::time` | tests | time→deps |
| 523 | `crates/camel-core/tests/runtime_fault_injection_test.rs:15` | `tokio::sync` | tests | sync→deps |
| 524 | `crates/components/camel-component-api/README.md:197` | `tokio::select` | documentation | — (no feature; prose/comment) |
| 525 | `crates/components/camel-component-api/src/consumer.rs:4` | `tokio::sync` | src | sync→deps |
| 526 | `crates/components/camel-component-api/src/consumer.rs:350` | `tokio::select` | comment | — (no feature; prose/comment) |
| 527 | `crates/components/camel-component-api/src/consumer.rs:577` | `tokio::spawn` | comment | — (no feature; prose/comment) |
| 528 | `crates/components/camel-component-api/src/consumer_claim_tests.rs:3` | `tokio::time` | cfg-test | time→deps |
| 529 | `crates/components/camel-component-api/src/consumer_claim_tests.rs:142` | `tokio::spawn` | cfg-test | rt→deps |
| 530 | `crates/components/camel-component-api/src/consumer_claim_tests.rs:175` | `tokio::spawn` | cfg-test | rt→deps |
| 531 | `crates/components/camel-component-api/src/consumer_claim_tests.rs:200` | `tokio::spawn` | cfg-test | rt→deps |
| 532 | `crates/components/camel-component-api/src/consumer_claim_tests.rs:234` | `tokio::spawn` | cfg-test | rt→deps |
| 533 | `crates/components/camel-component-api/src/consumer_claim_tests.rs:265` | `tokio::spawn` | cfg-test | rt→deps |
| 534 | `crates/components/camel-component-api/src/dispatch.rs:39` | `tokio::sync` | cfg-test | sync→deps |
| 535 | `crates/components/camel-component-api/src/network_retry.rs:41` | `tokio::time` | src | time→deps |
| 536 | `crates/components/camel-component-api/src/network_retry.rs:311` | `tokio::select` | src | macros→deps |
| 537 | `crates/components/camel-component-api/src/network_retry_tests.rs:610` | `tokio::spawn` | cfg-test | rt→deps |
| 538 | `crates/components/camel-component-api/src/network_retry_tests.rs:612` | `tokio::time` | cfg-test | time→deps |
| 539 | `crates/components/camel-component-api/src/network_retry_tests.rs:668` | `tokio::spawn` | cfg-test | rt→deps |
| 540 | `crates/components/camel-component-api/src/network_retry_tests.rs:669` | `tokio::time` | cfg-test | time→deps |
| 541 | `crates/components/camel-component-api/src/network_retry_tests.rs:683` | `tokio::time` | cfg-test | time→deps |
| 542 | `crates/components/camel-component-api/src/network_retry_tests.rs:1146` | `tokio::spawn` | cfg-test | rt→deps |
| 543 | `crates/components/camel-component-api/src/network_retry_tests.rs:1148` | `tokio::time` | cfg-test | time→deps |
| 544 | `crates/components/camel-component-api/src/template_reload.rs:90` | `tokio::sync` | src | sync→deps |
| 545 | `crates/components/camel-component-api/src/template_reload.rs:175` | `tokio::sync` | comment | — (no feature; prose/comment) |
| 546 | `crates/components/camel-component-api/src/template_reload.rs:177` | `tokio::sync` | src | sync→deps |
| 547 | `crates/components/camel-component-api/src/template_reload.rs:184` | `tokio::sync` | src | sync→deps |
| 548 | `crates/components/camel-component-api/src/template_reload.rs:190` | `tokio::sync` | comment | — (no feature; prose/comment) |
| 549 | `crates/components/camel-component-api/src/template_reload.rs:206` | `tokio::sync` | comment | — (no feature; prose/comment) |
| 550 | `crates/components/camel-component-api/src/template_reload.rs:225` | `tokio::time` | src | time→deps |
| 551 | `crates/components/camel-component-api/src/template_reload.rs:371` | `tokio::time` | cfg-test | time→deps |
| 552 | `crates/components/camel-component-api/src/template_reload.rs:535` | `tokio::spawn` | cfg-test | rt→deps |
| 553 | `crates/components/camel-component-api/src/template_reload.rs:536` | `tokio::spawn` | cfg-test | rt→deps |
| 554 | `crates/components/camel-component-api/src/test_support/http.rs:23` | `tokio::io` | src | io-util→deps |
| 555 | `crates/components/camel-component-api/src/test_support/http.rs:24` | `tokio::net` | src | net→deps |
| 556 | `crates/components/camel-component-api/src/test_support/http.rs:113` | `tokio::sync` | src | sync→deps |
| 557 | `crates/components/camel-component-api/src/test_support/http.rs:184` | `tokio::sync` | src | sync→deps |
| 558 | `crates/components/camel-component-api/src/test_support/http.rs:188` | `tokio::sync` | src | sync→deps |
| 559 | `crates/components/camel-component-api/src/test_support/http.rs:364` | `tokio::sync` | src | sync→deps |
| 560 | `crates/components/camel-component-api/src/test_support/http.rs:371` | `tokio::sync` | src | rt→deps, sync→deps |
| 561 | `crates/components/camel-component-api/src/test_support/http.rs:414` | `tokio::spawn` | src | rt→deps |
| 562 | `crates/components/camel-component-api/src/test_support/http.rs:463` | `tokio::time` | src | time→deps |
| 563 | `crates/components/camel-component-api/src/test_support/http.rs:477` | `tokio::time` | src | time→deps |
| 564 | `crates/components/camel-component-api/src/test_support/http.rs:504` | `tokio::select` | src | macros→deps |
| 565 | `crates/components/camel-component-api/src/test_support/http.rs:513` | `tokio::select` | src | macros→deps |
| 566 | `crates/components/camel-component-api/src/test_support/http.rs:531` | `tokio::io` | comment | — (no feature; prose/comment) |
| 567 | `crates/components/camel-component-api/src/test_support/http_tests.rs:2` | `tokio::net` | comment | — (no feature; prose/comment) |
| 568 | `crates/components/camel-component-api/src/test_support/http_tests.rs:7` | `tokio::io` | cfg-test | io-util→deps |
| 569 | `crates/components/camel-component-api/src/test_support/http_tests.rs:8` | `tokio::net` | cfg-test | net→deps |
| 570 | `crates/components/camel-component-api/src/test_support/http_tests.rs:9` | `tokio::sync` | cfg-test | sync→deps |
| 571 | `crates/components/camel-component-api/src/test_support/http_tests.rs:18` | `tokio::time` | cfg-test | time→deps |
| 572 | `crates/components/camel-component-api/src/test_support/http_tests.rs:25` | `tokio::time` | cfg-test | time→deps |
| 573 | `crates/components/camel-component-api/src/test_support/http_tests.rs:37` | `tokio::time` | cfg-test | time→deps |
| 574 | `crates/components/camel-component-api/src/test_support/http_tests.rs:57` | `tokio::spawn` | cfg-test | rt→deps |
| 575 | `crates/components/camel-component-api/src/test_support/http_tests.rs:70` | `tokio::time` | cfg-test | time→deps |
| 576 | `crates/components/camel-component-api/src/test_support/http_tests.rs:81` | `tokio::time` | cfg-test | time→deps |
| 577 | `crates/components/camel-component-api/src/test_support/http_tests.rs:87` | `tokio::time` | cfg-test | time→deps |
| 578 | `crates/components/camel-component-api/src/test_support/http_tests.rs:287` | `tokio::time` | cfg-test | time→deps |
| 579 | `crates/components/camel-component-api/src/test_support/http_tests.rs:320` | `tokio::time` | cfg-test | time→deps |
| 580 | `crates/components/camel-component-api/src/test_support/http_tests.rs:332` | `tokio::time` | cfg-test | time→deps |
| 581 | `crates/components/camel-component-api/src/test_support/http_tests.rs:548` | `tokio::io` | cfg-test | io-util→deps |
| 582 | `crates/components/camel-component-api/src/test_support/http_tests.rs:549` | `tokio::spawn` | cfg-test | rt→deps |
| 583 | `crates/components/camel-component-api/src/test_support/http_tests.rs:561` | `tokio::time` | cfg-test | time→deps |
| 584 | `crates/components/camel-component-api/src/test_support/http_tests.rs:574` | `tokio::time` | cfg-test | time→deps |
| 585 | `crates/components/camel-component-api/src/test_support/http_tests.rs:583` | `tokio::time` | cfg-test | time→deps |
| 586 | `crates/components/camel-component-api/src/test_support/http_tests.rs:606` | `tokio::time` | cfg-test | time→deps |
| 587 | `crates/components/camel-component-api/src/test_support/http_tests.rs:624` | `tokio::time` | cfg-test | time→deps |
| 588 | `crates/components/camel-component-api/src/test_support/http_tests.rs:678` | `tokio::time` | cfg-test | time→deps |
| 589 | `crates/components/camel-component-api/src/test_support.rs:285` | `tokio::sync` | src | sync→deps |
| 590 | `crates/components/camel-component-api/src/test_support.rs:288` | `tokio::sync` | src | sync→deps |
| 591 | `crates/components/camel-component-api/src/test_support.rs:291` | `tokio::time` | src | time→deps |
| 592 | `crates/components/camel-component-api/src/test_support.rs:313` | `tokio::time` | src | time→deps |
| 593 | `crates/components/camel-component-api/src/test_support.rs:385` | `tokio::sync` | cfg-test | sync→deps |
| 594 | `crates/components/camel-component-api/src/test_support.rs:400` | `tokio::sync` | cfg-test | sync→deps |
| 595 | `crates/components/camel-component-api/src/test_support.rs:403` | `tokio::spawn` | cfg-test | rt→deps |
| 596 | `crates/components/camel-component-api/src/test_support.rs:438` | `tokio::sync` | cfg-test | sync→deps |
| 597 | `crates/components/camel-component-api/src/test_support.rs:441` | `tokio::spawn` | cfg-test | rt→deps |
| 598 | `crates/components/camel-component-api/src/test_support.rs:462` | `tokio::sync` | cfg-test | sync→deps |
| 599 | `crates/components/camel-component-api/src/test_support.rs:467` | `tokio::sync` | cfg-test | sync→deps |
| 600 | `crates/components/camel-component-api/src/test_support.rs:576` | `tokio::sync` | cfg-test | sync→deps |
| 601 | `crates/components/camel-component-api/src/test_support.rs:585` | `tokio::sync` | cfg-test | sync→deps |
| 602 | `crates/camel-processor/benches/aggregator.rs:7` | `tokio::sync` | benches | sync→deps |
| 603 | `crates/camel-processor/benches/circuit_breaker.rs:99` | `tokio::time` | benches | time→deps |
| 604 | `crates/camel-processor/benches/circuit_breaker.rs:129` | `tokio::time` | benches | time→deps |
| 605 | `crates/camel-processor/benches/circuit_breaker.rs:168` | `tokio::sync` | benches | sync→deps |
| 606 | `crates/camel-processor/benches/circuit_breaker.rs:173` | `tokio::spawn` | benches | rt→deps |
| 607 | `crates/camel-processor/CONTEXT.md:397` | `tokio::sync` | documentation | — (no feature; prose/comment) |
| 608 | `crates/camel-processor/src/multicast_segment_tests.rs:195` | `tokio::time` | cfg-test | time→deps |
| 609 | `crates/camel-processor/src/multicast_segment_tests.rs:276` | `tokio::time` | cfg-test | time→deps |
| 610 | `crates/camel-processor/src/multicast_segment_tests.rs:437` | `tokio::time` | cfg-test | time→deps |
| 611 | `crates/camel-processor/src/multicast_segment_tests.rs:903` | `tokio::sync` | cfg-test | sync→deps |
| 612 | `crates/camel-processor/src/multicast_segment_tests.rs:1453` | `tokio::sync` | cfg-test | sync→deps |
| 613 | `crates/camel-processor/src/recipient_list.rs:233` | `tokio::sync` | cfg-test | sync→deps |
| 614 | `crates/camel-processor/src/recipient_list.rs:234` | `tokio::time` | cfg-test | time→deps |
| 615 | `crates/camel-processor/src/recipient_list.rs:479` | `tokio::time` | cfg-test | time→deps |
| 616 | `crates/camel-processor/src/recipient_list.rs:799` | `tokio::sync` | cfg-test | sync→deps |
| 617 | `crates/camel-processor/src/recipient_list.rs:800` | `tokio::sync` | cfg-test | sync→deps |
| 618 | `crates/camel-processor/src/recipient_list.rs:834` | `tokio::spawn` | cfg-test | rt→deps |
| 619 | `crates/camel-processor/src/recipient_list.rs:840` | `tokio::time` | cfg-test | time→deps |
| 620 | `crates/camel-processor/src/resequencer/batch.rs:14` | `tokio::sync` | src | sync→deps |
| 621 | `crates/camel-processor/src/resequencer/batch.rs:298` | `tokio::spawn` | cfg-test | rt→deps |
| 622 | `crates/camel-processor/src/resequencer/batch.rs:301` | `tokio::select` | cfg-test | macros→deps |
| 623 | `crates/camel-processor/src/resequencer/batch.rs:302` | `tokio::time` | cfg-test | time→deps |
| 624 | `crates/camel-processor/src/resequencer/batch.rs:481` | `tokio::sync` | src | sync→deps |
| 625 | `crates/camel-processor/src/resequencer/batch.rs:595` | `tokio::time` | cfg-test | time→deps |
| 626 | `crates/camel-processor/src/resequencer/batch.rs:836` | `tokio::time` | cfg-test | time→deps |
| 627 | `crates/camel-processor/src/resequencer/mod.rs:15` | `tokio::sync` | src | sync→deps |
| 628 | `crates/camel-processor/src/resequencer/mod.rs:90` | `tokio::sync` | src | sync→deps |
| 629 | `crates/camel-processor/src/resequencer/mod.rs:146` | `tokio::spawn` | comment | — (no feature; prose/comment) |
| 630 | `crates/camel-processor/src/resequencer/mod.rs:209` | `tokio::spawn` | src | rt→deps |
| 631 | `crates/camel-processor/src/resequencer/mod.rs:236` | `tokio::spawn` | src | rt→deps |
| 632 | `crates/camel-processor/src/resequencer/mod.rs:354` | `tokio::sync` | src | sync→deps |
| 633 | `crates/camel-processor/src/resequencer/mod.rs:426` | `tokio::time` | src | time→deps |
| 634 | `crates/camel-processor/src/resequencer/mod.rs:460` | `tokio::time` | src | time→deps |
| 635 | `crates/camel-processor/src/resequencer/mod.rs:522` | `tokio::time` | cfg-test | time→deps |
| 636 | `crates/camel-processor/src/resequencer/mod.rs:587` | `tokio::time` | cfg-test | time→deps |
| 637 | `crates/camel-processor/src/resequencer/mod.rs:638` | `tokio::time` | cfg-test | time→deps |
| 638 | `crates/camel-processor/src/resequencer/mod.rs:755` | `tokio::time` | cfg-test | time→deps |
| 639 | `crates/camel-processor/src/resequencer/stream.rs:13` | `tokio::sync` | src | sync→deps |
| 640 | `crates/camel-processor/src/resequencer/stream.rs:204` | `tokio::spawn` | src | rt→deps |
| 641 | `crates/camel-processor/src/resequencer/stream.rs:205` | `tokio::select` | src | macros→deps |
| 642 | `crates/camel-processor/src/resequencer/stream.rs:206` | `tokio::time` | src | time→deps |
| 643 | `crates/camel-processor/src/resequencer/stream.rs:511` | `tokio::time` | cfg-test | time→deps |
| 644 | `crates/camel-processor/src/resequencer/stream.rs:768` | `tokio::time` | cfg-test | time→deps |
| 645 | `crates/camel-processor/src/resequencer/stream.rs:776` | `tokio::sync` | cfg-test | sync→deps |
| 646 | `crates/camel-processor/src/resequencer/stream.rs:779` | `tokio::sync` | cfg-test | sync→deps |
| 647 | `crates/camel-processor/src/split_segment.rs:239` | `tokio::sync` | src | sync→deps |
| 648 | `crates/camel-processor/src/split_segment.rs:264` | `tokio::sync` | src | sync→deps |
| 649 | `crates/camel-processor/src/split_segment.rs:543` | `tokio::sync` | comment | — (no feature; prose/comment) |
| 650 | `crates/camel-processor/src/split_segment.rs:551` | `tokio::sync` | cfg-test | sync→deps |
| 651 | `crates/camel-processor/src/split_segment.rs:614` | `tokio::time` | cfg-test | time→deps |
| 652 | `crates/camel-processor/src/split_segment.rs:712` | `tokio::time` | cfg-test | time→deps |
| 653 | `crates/camel-processor/src/streaming_split_segment.rs:29` | `tokio::select` | comment | — (no feature; prose/comment) |
| 654 | `crates/camel-processor/src/streaming_split_segment.rs:154` | `tokio::sync` | cfg-test | sync→deps |
| 655 | `crates/camel-processor/src/stream_cache.rs:66` | `tokio::sync` | cfg-test | sync→deps |
| 656 | `crates/camel-processor/src/tar_splitter.rs:21` | `tokio::sync` | src | sync→deps |
| 657 | `crates/camel-processor/src/throttler.rs:142` | `tokio::time` | src | time→deps |
| 658 | `crates/camel-processor/src/wire_tap.rs:9` | `tokio::sync` | src | sync→deps |
| 659 | `crates/camel-processor/src/wire_tap.rs:239` | `tokio::time` | src | time→deps |
| 660 | `crates/camel-processor/src/wire_tap.rs:357` | `tokio::select` | src | macros→deps |
| 661 | `crates/camel-processor/src/wire_tap.rs:372` | `tokio::select` | src | macros→deps |
| 662 | `crates/camel-processor/src/wire_tap.rs:468` | `tokio::time` | cfg-test | time→deps |
| 663 | `crates/camel-processor/src/wire_tap.rs:523` | `tokio::time` | cfg-test | time→deps |
| 664 | `crates/camel-processor/src/wire_tap.rs:537` | `tokio::time` | cfg-test | time→deps |
| 665 | `crates/camel-processor/src/wire_tap.rs:560` | `tokio::time` | cfg-test | time→deps |
| 666 | `crates/camel-processor/src/wire_tap.rs:579` | `tokio::time` | cfg-test | time→deps |
| 667 | `crates/camel-processor/src/wire_tap.rs:581` | `tokio::time` | cfg-test | time→deps |
| 668 | `crates/camel-processor/src/wire_tap.rs:649` | `tokio::time` | cfg-test | time→deps |
| 669 | `crates/camel-processor/src/wire_tap.rs:664` | `tokio::time` | cfg-test | time→deps |
| 670 | `crates/camel-processor/src/wire_tap.rs:676` | `tokio::time` | cfg-test | time→deps |
| 671 | `crates/camel-processor/src/wire_tap.rs:694` | `tokio::time` | cfg-test | time→deps |
| 672 | `crates/camel-processor/src/wire_tap.rs:708` | `tokio::spawn` | cfg-test | rt→deps |
| 673 | `crates/camel-processor/src/wire_tap.rs:720` | `tokio::spawn` | cfg-test | rt→deps |
| 674 | `crates/camel-processor/src/wire_tap.rs:749` | `tokio::sync` | cfg-test | sync→deps |
| 675 | `crates/camel-processor/src/wire_tap.rs:772` | `tokio::time` | cfg-test | time→deps |
| 676 | `crates/camel-processor/src/wire_tap.rs:786` | `tokio::select` | cfg-test | macros→deps |
| 677 | `crates/camel-processor/src/wire_tap.rs:793` | `tokio::time` | cfg-test | time→deps |
| 678 | `crates/camel-processor/src/wire_tap.rs:817` | `tokio::time` | cfg-test | time→deps |
| 679 | `crates/camel-processor/src/wire_tap.rs:835` | `tokio::spawn` | cfg-test | rt→deps |
| 680 | `crates/camel-processor/src/wire_tap.rs:849` | `tokio::time` | cfg-test | time→deps |
| 681 | `crates/camel-processor/src/wire_tap.rs:854` | `tokio::time` | cfg-test | time→deps |
| 682 | `crates/camel-processor/src/wire_tap.rs:882` | `tokio::time` | cfg-test | time→deps |
| 683 | `crates/camel-processor/src/wire_tap.rs:887` | `tokio::time` | cfg-test | time→deps |
| 684 | `crates/camel-processor/src/wire_tap.rs:899` | `tokio::spawn` | cfg-test | rt→deps |
| 685 | `crates/camel-processor/src/wire_tap.rs:915` | `tokio::spawn` | cfg-test | rt→deps |
| 686 | `crates/camel-processor/src/wire_tap.rs:1023` | `tokio::time` | cfg-test | time→deps |
| 687 | `crates/camel-processor/src/wire_tap.rs:1049` | `tokio::time` | cfg-test | time→deps |
| 688 | `crates/camel-processor/src/wire_tap.rs:1095` | `tokio::time` | cfg-test | time→deps |
| 689 | `crates/camel-processor/src/wire_tap.rs:1098` | `tokio::time` | cfg-test | time→deps |
| 690 | `crates/camel-processor/src/wire_tap.rs:1126` | `tokio::time` | cfg-test | time→deps |
| 691 | `crates/camel-processor/src/wire_tap.rs:1129` | `tokio::time` | cfg-test | time→deps |
| 692 | `crates/camel-processor/src/wire_tap.rs:1158` | `tokio::time` | cfg-test | time→deps |
| 693 | `crates/camel-processor/src/wire_tap.rs:1178` | `tokio::time` | cfg-test | time→deps |
| 694 | `crates/camel-processor/src/wire_tap.rs:1186` | `tokio::time` | cfg-test | time→deps |
| 695 | `crates/camel-processor/src/wire_tap.rs:1278` | `tokio::time` | cfg-test | time→deps |
| 696 | `crates/camel-processor/src/wire_tap.rs:1301` | `tokio::time` | cfg-test | time→deps |
| 697 | `crates/camel-processor/src/wire_tap.rs:1321` | `tokio::time` | cfg-test | time→deps |
| 698 | `crates/camel-processor/src/wire_tap.rs:1324` | `tokio::time` | cfg-test | time→deps |
| 699 | `crates/camel-processor/src/wire_tap.rs:1352` | `tokio::time` | cfg-test | time→deps |
| 700 | `crates/camel-processor/src/wire_tap.rs:1364` | `tokio::spawn` | cfg-test | rt→deps |
| 701 | `crates/camel-processor/src/wire_tap.rs:1371` | `tokio::time` | cfg-test | time→deps |
| 702 | `crates/camel-processor/src/wire_tap.rs:1385` | `tokio::time` | cfg-test | time→deps |
| 703 | `crates/camel-processor/src/wire_tap.rs:1390` | `tokio::time` | cfg-test | time→deps |
| 704 | `crates/camel-processor/src/zip_splitter.rs:8` | `tokio::sync` | src | sync→deps |
| 705 | `crates/camel-processor/src/aggregator.rs:8` | `tokio::sync` | src | sync→deps |
| 706 | `crates/camel-processor/src/aggregator.rs:226` | `tokio::spawn` | comment | — (no feature; prose/comment) |
| 707 | `crates/camel-processor/src/aggregator.rs:273` | `tokio::spawn` | comment | — (no feature; prose/comment) |
| 708 | `crates/camel-processor/src/aggregator.rs:302` | `tokio::spawn` | comment | — (no feature; prose/comment) |
| 709 | `crates/camel-processor/src/aggregator.rs:453` | `tokio::time` | src | time→deps |
| 710 | `crates/camel-processor/src/aggregator.rs:553` | `tokio::spawn` | src | rt→deps |
| 711 | `crates/camel-processor/src/aggregator.rs:555` | `tokio::select` | src | macros→deps |
| 712 | `crates/camel-processor/src/aggregator.rs:557` | `tokio::time` | src | time→deps |
| 713 | `crates/camel-processor/src/aggregator.rs:1041` | `tokio::spawn` | src | rt→deps |
| 714 | `crates/camel-processor/src/aggregator.rs:1042` | `tokio::select` | src | macros→deps |
| 715 | `crates/camel-processor/src/aggregator.rs:1043` | `tokio::time` | src | time→deps |
| 716 | `crates/camel-processor/src/aggregator.rs:1161` | `tokio::sync` | cfg-test | sync→deps |
| 717 | `crates/camel-processor/src/aggregator.rs:1654` | `tokio::time` | cfg-test | time→deps |
| 718 | `crates/camel-processor/src/aggregator.rs:1678` | `tokio::time` | cfg-test | time→deps |
| 719 | `crates/camel-processor/src/aggregator.rs:1698` | `tokio::time` | cfg-test | time→deps |
| 720 | `crates/camel-processor/src/aggregator.rs:1703` | `tokio::time` | cfg-test | time→deps |
| 721 | `crates/camel-processor/src/aggregator.rs:1711` | `tokio::time` | cfg-test | time→deps |
| 722 | `crates/camel-processor/src/aggregator.rs:1756` | `tokio::time` | cfg-test | time→deps |
| 723 | `crates/camel-processor/src/aggregator.rs:1849` | `tokio::time` | cfg-test | time→deps |
| 724 | `crates/camel-processor/src/aggregator.rs:1872` | `tokio::time` | cfg-test | time→deps |
| 725 | `crates/camel-processor/src/aggregator.rs:1908` | `tokio::time` | cfg-test | time→deps |
| 726 | `crates/camel-processor/src/aggregator.rs:1980` | `tokio::sync` | cfg-test | sync→deps |
| 727 | `crates/camel-processor/src/aggregator.rs:2029` | `tokio::sync` | cfg-test | sync→deps |
| 728 | `crates/camel-processor/src/aggregator.rs:2102` | `tokio::time` | cfg-test | time→deps |
| 729 | `crates/camel-processor/src/aggregator.rs:2241` | `tokio::time` | cfg-test | time→deps |
| 730 | `crates/camel-processor/src/aggregator.rs:2282` | `tokio::time` | cfg-test | time→deps |
| 731 | `crates/camel-processor/src/aggregator.rs:2459` | `tokio::time` | cfg-test | time→deps |
| 732 | `crates/camel-processor/src/aggregator.rs:2534` | `tokio::time` | cfg-test | time→deps |
| 733 | `crates/camel-processor/src/aggregator.rs:2550` | `tokio::time` | cfg-test | time→deps |
| 734 | `crates/camel-processor/src/aggregator.rs:3016` | `tokio::time` | cfg-test | time→deps |
| 735 | `crates/camel-processor/src/aggregator.rs:3092` | `tokio::time` | cfg-test | time→deps |
| 736 | `crates/camel-processor/src/cache_eip.rs:62` | `tokio::sync` | src | sync→deps |
| 737 | `crates/camel-processor/src/cache_eip.rs:69` | `tokio::sync` | src | sync→deps |
| 738 | `crates/camel-processor/src/cache_eip.rs:1039` | `tokio::sync` | cfg-test | sync→deps |
| 739 | `crates/camel-processor/src/cache_eip.rs:1363` | `tokio::sync` | cfg-test | sync→deps |
| 740 | `crates/camel-processor/src/cache_eip.rs:2607` | `tokio::sync` | cfg-test | sync→deps |
| 741 | `crates/camel-processor/src/cache_eip.rs:2706` | `tokio::spawn` | cfg-test | rt→deps |
| 742 | `crates/camel-processor/src/cache_eip.rs:2710` | `tokio::spawn` | cfg-test | rt→deps |
| 743 | `crates/camel-processor/src/cache_eip.rs:2712` | `tokio::spawn` | cfg-test | rt→deps |
| 744 | `crates/camel-processor/src/cache_eip.rs:2716` | `tokio::time` | cfg-test | time→deps |
| 745 | `crates/camel-processor/src/cache_eip.rs:2723` | `tokio::time` | cfg-test | time→deps |
| 746 | `crates/camel-processor/src/cache_eip.rs:2731` | `tokio::time` | cfg-test | time→deps |
| 747 | `crates/camel-processor/src/cache_eip.rs:2739` | `tokio::time` | cfg-test | time→deps |
| 748 | `crates/camel-processor/src/cache_eip.rs:2771` | `tokio::spawn` | cfg-test | rt→deps |
| 749 | `crates/camel-processor/src/cache_eip.rs:2775` | `tokio::spawn` | cfg-test | rt→deps |
| 750 | `crates/camel-processor/src/cache_eip.rs:2777` | `tokio::spawn` | cfg-test | rt→deps |
| 751 | `crates/camel-processor/src/cache_eip.rs:2780` | `tokio::time` | cfg-test | time→deps |
| 752 | `crates/camel-processor/src/cache_eip.rs:2826` | `tokio::spawn` | cfg-test | rt→deps |
| 753 | `crates/camel-processor/src/cache_eip.rs:2831` | `tokio::spawn` | cfg-test | rt→deps |
| 754 | `crates/camel-processor/src/cache_eip.rs:2833` | `tokio::time` | cfg-test | time→deps |
| 755 | `crates/camel-processor/src/cache_eip.rs:2880` | `tokio::spawn` | cfg-test | rt→deps |
| 756 | `crates/camel-processor/src/cache_eip.rs:2884` | `tokio::spawn` | cfg-test | rt→deps |
| 757 | `crates/camel-processor/src/cache_eip.rs:2886` | `tokio::time` | cfg-test | time→deps |
| 758 | `crates/camel-processor/src/cache_eip.rs:2894` | `tokio::time` | cfg-test | time→deps |
| 759 | `crates/camel-processor/src/circuit_breaker.rs:672` | `tokio::sync` | cfg-test | sync→deps |
| 760 | `crates/camel-processor/src/circuit_breaker.rs:817` | `tokio::time` | cfg-test | time→deps |
| 761 | `crates/camel-processor/src/circuit_breaker.rs:847` | `tokio::time` | cfg-test | time→deps |
| 762 | `crates/camel-processor/src/circuit_breaker.rs:970` | `tokio::time` | cfg-test | time→deps |
| 763 | `crates/camel-processor/src/circuit_breaker.rs:999` | `tokio::time` | cfg-test | time→deps |
| 764 | `crates/camel-processor/src/circuit_breaker.rs:1091` | `tokio::time` | cfg-test | time→deps |
| 765 | `crates/camel-processor/src/circuit_breaker.rs:1164` | `tokio::spawn` | cfg-test | rt→deps |
| 766 | `crates/camel-processor/src/circuit_breaker.rs:1165` | `tokio::time` | cfg-test | time→deps |
| 767 | `crates/camel-processor/src/circuit_breaker.rs:1224` | `tokio::time` | cfg-test | time→deps |
| 768 | `crates/camel-processor/src/circuit_breaker.rs:1231` | `tokio::spawn` | cfg-test | rt→deps |
| 769 | `crates/camel-processor/src/circuit_breaker.rs:1232` | `tokio::time` | cfg-test | time→deps |
| 770 | `crates/camel-processor/src/circuit_breaker.rs:1304` | `tokio::spawn` | cfg-test | rt→deps |
| 771 | `crates/camel-processor/src/circuit_breaker.rs:1305` | `tokio::time` | cfg-test | time→deps |
| 772 | `crates/camel-processor/src/circuit_breaker.rs:1345` | `tokio::time` | cfg-test | time→deps |
| 773 | `crates/camel-processor/src/circuit_breaker.rs:1379` | `tokio::time` | cfg-test | time→deps |
| 774 | `crates/camel-processor/src/circuit_breaker.rs:1406` | `tokio::time` | cfg-test | time→deps |
| 775 | `crates/camel-processor/src/circuit_breaker.rs:1442` | `tokio::time` | cfg-test | time→deps |
| 776 | `crates/camel-processor/src/circuit_breaker.rs:1496` | `tokio::time` | cfg-test | time→deps |
| 777 | `crates/camel-processor/src/content_enricher.rs:52` | `tokio::sync` | comment | — (no feature; prose/comment) |
| 778 | `crates/camel-processor/src/content_enricher.rs:58` | `tokio::sync` | src | sync→deps |
| 779 | `crates/camel-processor/src/content_enricher.rs:70` | `tokio::sync` | src | sync→deps |
| 780 | `crates/camel-processor/src/content_negotiation.rs:93` | `tokio::sync` | cfg-test | sync→deps |
| 781 | `crates/camel-processor/src/data_format/csv.rs:794` | `tokio::sync` | cfg-test | sync→deps |
| 782 | `crates/camel-processor/src/data_format/csv.rs:961` | `tokio::sync` | cfg-test | sync→deps |
| 783 | `crates/camel-processor/src/data_format/form.rs:456` | `tokio::sync` | cfg-test | sync→deps |
| 784 | `crates/camel-processor/src/data_format/form.rs:497` | `tokio::sync` | cfg-test | sync→deps |
| 785 | `crates/camel-processor/src/data_format/json.rs:210` | `tokio::sync` | cfg-test | sync→deps |
| 786 | `crates/camel-processor/src/data_format/test_util.rs:103` | `tokio::sync` | cfg-test | sync→deps |
| 787 | `crates/camel-processor/src/data_format/test_util.rs:108` | `tokio::sync` | cfg-test | sync→deps |
| 788 | `crates/camel-processor/src/data_format/xml.rs:358` | `tokio::sync` | cfg-test | sync→deps |
| 789 | `crates/camel-processor/src/data_format/zip.rs:240` | `tokio::sync` | cfg-test | sync→deps |
| 790 | `crates/camel-processor/src/data_format/zip.rs:434` | `tokio::sync` | cfg-test | sync→deps |
| 791 | `crates/camel-processor/src/delayer.rs:51` | `tokio::time` | src | time→deps |
| 792 | `crates/camel-processor/src/error_handler.rs:446` | `tokio::time` | src | time→deps |
| 793 | `crates/camel-processor/src/error_handler.rs:890` | `tokio::time` | src | time→deps |
| 794 | `crates/camel-processor/src/idempotent_consumer_tests.rs:9` | `tokio::sync` | cfg-test | sync→deps |
| 795 | `crates/camel-processor/src/idempotent_consumer_tests.rs:48` | `tokio::sync` | cfg-test | sync→deps |
| 796 | `crates/camel-processor/src/idempotent_consumer_tests.rs:49` | `tokio::sync` | cfg-test | sync→deps |
| 797 | `crates/camel-processor/src/idempotent_consumer_tests.rs:61` | `tokio::sync` | cfg-test | sync→deps |
| 798 | `crates/camel-processor/src/idempotent_consumer_tests.rs:62` | `tokio::sync` | cfg-test | sync→deps |
| 799 | `crates/camel-processor/src/idempotent_consumer_tests.rs:67` | `tokio::sync` | cfg-test | sync→deps |
| 800 | `crates/camel-processor/src/idempotent_consumer_tests.rs:72` | `tokio::time` | cfg-test | time→deps |
| 801 | `crates/camel-processor/src/idempotent_consumer_tests.rs:103` | `tokio::sync` | cfg-test | sync→deps |
| 802 | `crates/camel-processor/src/idempotent_consumer_tests.rs:104` | `tokio::sync` | cfg-test | sync→deps |
| 803 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1713` | `tokio::spawn` | cfg-test | rt→deps |
| 804 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1721` | `tokio::time` | cfg-test | time→deps |
| 805 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1746` | `tokio::time` | cfg-test | time→deps |
| 806 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1763` | `tokio::time` | cfg-test | time→deps |
| 807 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1802` | `tokio::spawn` | cfg-test | rt→deps |
| 808 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1811` | `tokio::time` | cfg-test | time→deps |
| 809 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1840` | `tokio::time` | cfg-test | time→deps |
| 810 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1879` | `tokio::spawn` | cfg-test | rt→deps |
| 811 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1885` | `tokio::time` | cfg-test | time→deps |
| 812 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1903` | `tokio::time` | cfg-test | time→deps |
| 813 | `crates/camel-processor/src/idempotent_consumer_tests.rs:1933` | `tokio::time` | cfg-test | time→deps |
| 814 | `crates/camel-processor/src/intercept_compose.rs:70` | `tokio::sync` | cfg-test | sync→deps |
| 815 | `crates/camel-processor/src/multicast_segment.rs:131` | `tokio::sync` | src | sync→deps |
| 816 | `crates/camel-processor/src/multicast_segment.rs:159` | `tokio::sync` | src | sync→deps |
| 817 | `crates/camel-processor/src/multicast_segment.rs:219` | `tokio::time` | src | time→deps |
| 818 | `crates/camel-processor/tests/fanout_drainclaim_tests.rs:27` | `tokio::sync` | tests | sync→deps |
| 819 | `crates/camel-processor/tests/fanout_drainclaim_tests.rs:32` | `tokio::time` | tests | time→deps |
| 820 | `crates/camel-processor/tests/fanout_drainclaim_tests.rs:42` | `tokio::time` | tests | time→deps |
| 821 | `crates/camel-processor/tests/fanout_drainclaim_tests.rs:44` | `tokio::time` | tests | time→deps |
| 822 | `crates/camel-processor/tests/fanout_drainclaim_tests.rs:82` | `tokio::time` | tests | time→deps |
| 823 | `crates/camel-processor/tests/fanout_drainclaim_tests.rs:143` | `tokio::spawn` | tests | rt→deps |
| 824 | `crates/camel-processor/tests/fanout_drainclaim_tests.rs:144` | `tokio::time` | tests | time→deps |
| 825 | `crates/camel-processor/tests/fanout_drainclaim_tests.rs:149` | `tokio::time` | tests | time→deps |
| 826 | `crates/camel-processor/tests/fanout_drainclaim_tests.rs:255` | `tokio::time` | tests | time→deps |
| 827 | `crates/camel-processor/tests/fanout_drainclaim_tests.rs:306` | `tokio::time` | tests | time→deps |

## Examples

Population: 108 `examples/` members in four classes. Later tasks consume these
exact lists. Every example declares tokio in `[dependencies]` only.

### Class A — bare workspace-inherited (`tokio.workspace = true` or `tokio = { workspace = true }`): 75

- `examples/aggregator/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/auto-restart/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/bean-demo/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/cache-example/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/circuit-breaker/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/claim-check/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/config-basic/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/config-profiles/Cargo.toml` L13 — `tokio.workspace = true`
- `examples/content-based-router/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/content-based-routing/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/content-enricher/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/controlbus/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/convert-body-to/Cargo.toml` L18 — `tokio.workspace = true`
- `examples/credential-sources/Cargo.toml` L13 — `tokio.workspace = true`
- `examples/custom-component-bundle/Cargo.toml` L19 — `tokio.workspace = true`
- `examples/delayer/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/do-try/Cargo.toml` L14 — `tokio.workspace = true`
- `examples/dynamic-router/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/env-interpolation/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/error-handling/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/master-leader/Cargo.toml` L18 — `tokio = { workspace = true }`
- `examples/exchange-uow/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/file-p1-features/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/file-pipeline/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/file-pollenrich/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/file-polling/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/grpc-example/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/hello-world/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/hot-reload/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/http-client/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/http-server/Cargo.toml` L13 — `tokio.workspace = true`
- `examples/idempotent-consumer/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/language-js/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/language-jsonpath/Cargo.toml` L18 — `tokio.workspace = true`
- `examples/language-rhai/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/language-simple/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/language-xpath/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/lazy-route/Cargo.toml` L13 — `tokio.workspace = true`
- `examples/load-balancer/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/log-eip/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/marshal-csv/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/marshal-unmarshal/Cargo.toml` L19 — `tokio.workspace = true`
- `examples/metrics-demo/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/middleware-layer/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/multi-route-direct/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/multicast/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/otel-demo/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/pipeline-concurrency/Cargo.toml` L14 — `tokio.workspace = true`
- `examples/prometheus-demo/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/recipientlist/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/resequencer/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/rest-crud/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/routing-slip/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/sampling/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/seda-demo/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/showcase/Cargo.toml` L23 — `tokio.workspace = true`
- `examples/sort/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/splitter/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/sql-datasource-example/Cargo.toml` L18 — `tokio.workspace = true`
- `examples/sql-example/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/sql-streaming/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/stream-echo/Cargo.toml` L13 — `tokio.workspace = true`
- `examples/streaming-split/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/template-basic/Cargo.toml` L18 — `tokio.workspace = true`
- `examples/throttler/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/tracer-demo/Cargo.toml` L15 — `tokio.workspace = true`
- `examples/transform-pipeline/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/validator/Cargo.toml` L18 — `tokio.workspace = true`
- `examples/wasm-bean-example/Cargo.toml` L18 — `tokio.workspace = true`
- `examples/wasm-example/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/wasm-streaming-plugin/Cargo.toml` L17 — `tokio.workspace = true`
- `examples/wiretap/Cargo.toml` L16 — `tokio.workspace = true`
- `examples/ws-server/Cargo.toml` L12 — `tokio.workspace = true`
- `examples/xml-body/Cargo.toml` L12 — `tokio.workspace = true`
- `examples/zip-splitter/Cargo.toml` L16 — `tokio.workspace = true`

### Class B — explicit, non-`full` features: 20

- `examples/container-example/Cargo.toml` L17 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros", "sync", "signal", "time"] }`
- `examples/exec-example/Cargo.toml` L17 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/health-demo/Cargo.toml` L15 — `tokio = { workspace = true, features = ["macros", "rt-multi-thread"] }`
- `examples/jms-container-example/Cargo.toml` L18 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/jms-example/Cargo.toml` L16 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/kafka-example/Cargo.toml` L16 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/llm-example/Cargo.toml` L17 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/mail-example/Cargo.toml` L16 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros", "signal"] }`
- `examples/mcp-example/Cargo.toml` L17 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/mqtt-example/Cargo.toml` L16 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/opensearch-example/Cargo.toml` L16 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/rabbitmq-example/Cargo.toml` L16 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/redis-example/Cargo.toml` L16 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/redis-repositories/Cargo.toml` L15 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/redis-sentinel/Cargo.toml` L16 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/security-keycloak/Cargo.toml` L17 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/security-wasm-policy/Cargo.toml` L18 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/surrealdb-example/Cargo.toml` L17 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/xj-example/Cargo.toml` L17 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`
- `examples/xslt-example/Cargo.toml` L17 — `tokio = { workspace = true, features = ["rt-multi-thread", "macros"] }`

### Class C — explicit `full`: 12 (unchanged by the change)

- `examples/kubernetes-platform/Cargo.toml` L16 — `tokio = { workspace = true, features = ["full"] }`
- `examples/container-hot-reload/Cargo.toml` L14 — `tokio = { workspace = true, features = ["full"] }`
- `examples/container-nginx/Cargo.toml` L14 — `tokio = { workspace = true, features = ["full"] }`
- `examples/cron-example/Cargo.toml` L13 — `tokio = { workspace = true, features = ["full"] }`
- `examples/master-leader-yaml/Cargo.toml` L18 — `tokio = { workspace = true, features = ["full"] }`
- `examples/file-streaming/Cargo.toml` L19 — `tokio = { workspace = true, features = ["full"] }`
- `examples/function-deno-enrich/Cargo.toml` L16 — `tokio = { workspace = true, features = ["full"] }`
- `examples/hot-reload-yaml/Cargo.toml` L15 — `tokio = { workspace = true, features = ["full"] }`
- `examples/http-streaming/Cargo.toml` L15 — `tokio = { workspace = true, features = ["full"] }`
- `examples/json-dsl/Cargo.toml` L14 — `tokio = { workspace = true, features = ["full"] }`
- `examples/loop/Cargo.toml` L13 — `tokio = { workspace = true, features = ["full"] }`
- `examples/yaml-dsl/Cargo.toml` L14 — `tokio = { workspace = true, features = ["full"] }`

### Class D — tokio-less: 1

- `examples/tests/Cargo.toml` — no tokio declaration

### Benchmark members (outside the population; untouched)

- `benchmarks/contenders/axum-bare/Cargo.toml` L15 `[dependencies]`: `tokio = { version = "1", features = ["rt-multi-thread", "macros", "net"] }`
- `benchmarks/harness/loadgen/Cargo.toml` L27 `[dependencies]`: `tokio = { version = "1", features = ["rt-multi-thread", "macros", "io-util", "time", "net", "fs"] }`; L36 `[dev-dependencies]`: `tokio = { version = "1", features = ["rt-multi-thread", "macros", "io-util", "time", "net", "fs", "test-util"] }`
- `benchmarks/contenders/rust-camel-lib/Cargo.toml` L35 `[dependencies]`: `tokio = { version = "1", features = ["rt-multi-thread", "macros", "signal", "net", "time", "fs", "io-util"] }`

## Left bare

Every non-example tokio declaration either receives its derived set or is
listed here. Three declarations remain featureless after the audit:

- **camel-bench** `[dependencies]` L15 `tokio.workspace = true` — zero non-test
  (library/bin) usage; all 29 hits are in `benches/`. The derived bench set
  (`rt`, `rt-multi-thread`, `sync`, `time`) goes on a new
  `[dev-dependencies]` line, which bench targets see; the `[dependencies]`
  declaration stays featureless.
- **camel-otel** `[dependencies]` L22 `tokio.workspace = true` — zero non-test
  usage (19 `cfg-test-src` hits, 10 `tests` hits, 1 doctest). Features go on
  the existing `[dev-dependencies]` line; the `[dependencies]` declaration
  stays featureless.
- **camel-component-grpc** `[dev-dependencies]` L47 `tokio.workspace = true` —
  the derived dev set is empty: every test-only feature is already covered by
  the derived `[dependencies]` set (`macros`, `net`, `rt`, `sync`, `time`), so
  the dev declaration legitimately stays featureless.

Two further declarations have an explicit feature with no non-test hit but are
**not** bare and are left unchanged (no feature removal in this change):
`camel-bean` `[dependencies]` `sync`, `camel-component-controlbus`
`[dependencies]` `sync` (the latter actually uses `sync` only from
`#[cfg(test)]`, so its derived `sync` lands on the dev line).

follow-up: rc-j7nkf

## Stale comments to fix in Tasks 2.2/2.3

1. `crates/camel-cli/Cargo.toml` lines 146–148 (referenced as :147):

   ```text
   # job tests run the real entry under `#[tokio::test(start_paused = true)]`
   # (deterministic batch-drain verdicts); the workspace `full` tokio set
   # does not include test-util (same shape as camel-processor/camel-http).
   ```

   The workspace will no longer carry `full`; the `test-util` dev line stays.

2. `crates/camel-integration-test/Cargo.toml` lines 96–99 (referenced as
   :96–97):

   ```text
   # Paused-time driver tests (`runner/poll.rs`): the workspace `full`
   # feature set does not enable `test-util`, and the poll-discipline
   # tests need `start_paused` + `advance` (no real sleeps,
   # lint-test-sleep).
   ```

3. `crates/components/camel-rabbitmq/Cargo.toml` lines 52–53:

   ```text
   # `start_paused` (deterministic timeout tests) requires tokio's test-util
   # feature, which the workspace `full` set does not include.
   ```

## Root conclusion

**The workspace root keeps NO tokio features.** Every non-example member's
required feature set is derivable from its own source and declarable on that
member (`[dependencies]`, or `[dev-dependencies]` where the usage is test-only).
No member needs a feature it cannot declare locally; no consequence requires
the root to keep `features = ["full"]`. The only deliberate member-level
`full` is `camel-cli` `[dependencies]` (Task 2.2; design.md §"The one
deliberate `full`"), and the 95 example manifests gain `full` member-locally
(Task 2.4). The 3 benchmark members pin tokio directly and are untouched.

Kernel coverage: all 827 raw `kernel-grep` hits are covered by the derived
kernel sets, except comment/prose/Markdown matches that are not usage and
require no feature. There are zero uncovered feature-usage hits.


## Mid-sweep declaration corrections (Task 3.1)

The proof sweep added features the source-derived table above missed. Each
entry names the failing command, the named diagnostic, and the row updated.

- **camel-component-mock** — `cargo check -p camel-dsl --all-targets` failed
  with `cannot find function block_in_place in module tokio::task` (named
  item cfg-gated on `rt-multi-thread`) at `src/inner.rs:196`. `[dependencies]`
  gained `rt-multi-thread` (row above updated: derived deps, non-test hits,
  deviations). The audit mapping treated `block_in_place` as `rt`; it is
  gated on `rt-multi-thread`, so the mapping needs that correction for this
  API. Only `camel-component-mock` was affected: `camel-xj` and `camel-test`
  already declared `rt-multi-thread` in `[dependencies]`.
