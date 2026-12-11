# Design: test-camel-toml-beans

## Approach

Probe result that decides the shape: `BuilderStep::Bean` compiles by
resolving the bean from the context's registry **at route-add time**
(`camel-core` `step_compilers/core.rs`, `Bean not found: {name}`). So bean
registration must happen after the context exists and before route
discovery — exactly where `camel run` puts it (`run.rs`: registry built,
`configure_context_with_beans(registry)`, WASM block, then discovery).

**Tier (deliverable 1).** The telephony document (direct endpoints + `bean:`
step) runs through the full boot today: `run_scenario_doc` selects the
full boot when any wired scheme is non-fake and all are in `BOOT_SCHEMES`;
the failure is `Bean not found: auth` at route-add inside `boot_scenario`,
surfaced as `full-boot-failure`. The defect is not the derivation for this
shape — it is that the FULL boot never registers `Camel.toml` beans. The
derivation IS the defect for all-`fake:` documents that invoke a bean:
they run through the in-memory smoke path, which never boots and never
parses routes, so the bean is silently unexercised. Ruling (per order
recommendation): a scenario document whose route source invokes a bean
runs through the full boot by definition. Detection: parse the document's
route source (the same `camel_dsl` entry points the LEAN tier uses), walk
with `collect_bean_calls`; a parse error falls through to today's smoke
behavior (no new failure class for smoke documents — boot selection may
only grow). Detection runs only in the smoke-fallback branch: a
bean-invoking document whose wired schemes already select (or reject) the
full boot keeps today's outcome — in particular a wired scheme outside
`BOOT_SCHEMES` keeps today's `infra-unavailable` adapter error. In builds
with no integration feature (no full boot compiled), a bean-invoking
document reports the existing `infra-unavailable` apparatus class naming
the missing full boot instead of silently smoking.

**Extraction (deliverable 2).** The helper cannot live in camel-cli
`commands/plugin.rs`: `boot_scenario` is in `camel-integration-test`, and
`camel-cli` already depends on it — the reverse edge is a cycle. Home:
**camel-bundles** (the composition root per ADR-0069 §10 "sole
responsibility"; both callers depend on it; precedent: bundles already
owns the shared `security_boot` seam that `camel run` and the scenario
tier both call). The crate-level contract stays true — `bundles::boot`
still registers components only; the helper is a standalone function the
caller invokes, mirroring `security_boot`. New `bean_boot` module:
`validate_plugins_dir` (moved verbatim from camel-cli `plugin.rs`, whose
plugin-build call sites now import it from bundles), an error enum whose
`Display` produces today's exact `eprintln!` strings, and
`load_config_wasm_beans(ctx, &registry, config, project_root)` behind
`#[cfg(feature = "wasm")]` — the `run.rs` block moved verbatim: plugins_dir
read from `config.components.raw`, charset check, canonical-dir + escape
check, `WasmBean::new` with the same metric/shutdown-slot wiring, registry
register. `camel run` maps `Err` to `eprintln!("{e}")` + `exit(1)` —
byte-identical output and exit codes, first-failure semantics preserved.
One documented exception to byte-identity: the poisoned-registry-lock
`expect` (panic, exit 101) becomes a `LockPoisoned` error variant with the
same message text and `exit(1)`. No-wasm `camel run` is untouched (order
Do-NOT); its silent `Bean not found` twin (camel run and camel job) is
filed as bd **rc-gx691**. Crate docs move with the code:
`crates/camel-bundles/CONTEXT.md` ("WASM bean loading stays with the
caller" — reworded to name the shared `bean_boot` seam) and
`crates/camel-integration-test/CONTEXT.md` (boot_scenario sequence gains
the bean-registration step).

**FULL wiring (deliverable 3).** Order premise correction, verified: the
context is created and routes are added inside
`camel-integration-test::boot_scenario`, not in `run_scenario_full_boot`
— caller-side registration after `boot_scenario` returns is too late.
`boot_scenario` builds the registry (`Some` iff `config.beans` non-empty),
passes it to `configure_context_with_beans`, and calls the helper after the
security/bind-acks stage with `root` (the nearest `Camel.toml` dir the
driver already derives via `find_camel_toml_root`, rc-jjzy5) as
`project_root`, before `camel_bundles::boot` — mirroring `run.rs` placement
(component registry exists; routes not yet added). Failure maps to
`CamelError::Config` → existing `full-boot-failure` doc-error class.

Feature plumbing (each cfg names its crate): the helper call and registry
wiring live behind **camel-integration-test's** `wasm` feature; today no
crate enables it — `camel-cli`'s `wasm` feature forwards only
`camel-bundles/wasm`, so the design adds
`camel-integration-test/wasm` to `camel-cli`'s `wasm` feature list (the
same forwarding shape `integration-http` uses). Consequence: the default
feature closure changes, so
`crates/camel-cli/tests/fixtures/default-deptree.txt` is regenerated with
the documented `feature_profiles.rs` command (CARGO_TERM_COLOR=never cargo
tree …) as part of the wiring task.

**LEAN pointed error (deliverable 3b).** `stub_registry` grows a `doc_dir`
parameter (threaded through `run_test_doc_with_defs`): a bean call not
covered by the document's `beans:` block whose name the nearest `Camel.toml`
declares errors before boot, naming the bean, the file, the LEAN policy,
and the two escapes (declare a stub; use a scenario document). The read
uses `camel_config::CamelConfig::from_file_sealed` with the pinned profile
`"default"` (unit documents declare no profile; the loader takes the
profile as a plain `&str`, wrapping `Some` internally) — the exact loader
the FULL boot uses, so ambient `CAMEL_*` overrides never apply — with the
unit document's env closure as the lookup (the LEAN hermeticity rule:
fixture values first, ambient never). Because the sealed load is
fail-closed on unresolved `${env:}` placeholders, the read runs ONLY when
an uncovered bean call exists (never eagerly), and ANY read failure falls
back to today's behavior: the document keeps the bare route-add
`Bean not found` failure instead of gaining a new "placeholder
unresolved" class — a LEAN document that never invokes beans is never
newly failed by the read. Beans live under the selected profile section
(`[default.beans.*]`, the documented shape in
`docs/src/components/wasm.md`), not necessarily top-level `[beans.*]`;
tests pin the profile-sectioned fixture shape, and one test pins the
fallback (`Camel.toml` with `${env:UNSET_X}` → today's `Bean not found`,
never a placeholder error).

**Feature gate loud (deliverable 4).** In `boot_scenario`,
`#[cfg(not(feature = "wasm"))]` + non-empty `config.beans` → error naming
the `wasm` feature and every declared bean (sorted), placed before context
creation; surfaced through the existing `full-boot-failure` doc-error
class. Test tier only; `camel run` unchanged. The `#[cfg(not(feature =
"wasm"))]` test section has no lane in the default flavors
(`flavor-regular` includes `wasm`), so it runs on an explicit no-wasm lane
modeled on `integration-sql.yml`'s independence proof:
`cargo test -p camel-cli --no-default-features --features
integration-http,itest-e2e --test test_camel_toml_beans` — recorded in
the gate table alongside the `--features wasm` run.

**Collision rule (deliverable 5).** Chosen: LEAN stub wins by construction
— LEAN never loads from `Camel.toml` (it only reads the profile-selected
bean names for the pointed error), so the stub registry is the only
population; FULL has no stub mechanism, so `Camel.toml` beans are the only
population. The registries are disjoint per tier; silent shadowing cannot
occur. Loud rejection was rejected: it would forbid the primary use case
(stubbing a production bean in a LEAN document) for a collision that cannot
happen at runtime. A test pins stub-wins (stub semantics observed, no wasm
load).

**Tests (deliverables 6-7).** `crates/camel-cli/tests/test_camel_toml_beans.rs`,
harness = `run_tests` on a temp project (`Camel.toml` with the documented
`[default.beans.*]` shape + `plugins/` with the checked-in `text_utils.wasm`
fixture copied in + documents), matching the existing in-process test
style. No file-level feature gate — three cfg'd modules, so every lane
compiles exactly the sections that can run there (the
`test_scenario_cli_e2e.rs` per-section pattern):

- `#[cfg(all(feature = "wasm", feature = "integration-http"))]` — the FULL
  repro (written first, recorded red with `Bean not found: text_utils`
  inside `full-boot-failure` before the fix lands), the LEAN pin, the
  collision proof, the no-`Camel.toml` unchanged pin, the sealed-read
  fallback pin (`Camel.toml` with `${env:UNSET_X}` → today's
  `Bean not found`, never a placeholder error), and the plugin validation
  failures.
- `#[cfg(all(not(feature = "wasm"), any(feature = "integration-http",
  feature = "integration-sql", feature = "integration-surreal",
  feature = "integration-redis")))]` — the loud no-wasm rejection test.
- `#[cfg(not(any(feature = "integration-http", feature = "integration-sql",
  feature = "integration-surreal", feature = "integration-redis")))]` — the
  bean-invoking document in a no-full-boot build asserts the
  `infra-unavailable` class naming the missing full boot and
  `TestRunSummary::exit_code == 2`.

Lanes (each gate-table row records the test names that ran, never just
exit 0): the camel-cli lane
(`--no-default-features --features flavor-regular,exec` — compiles the
wasm module), the explicit `cargo test -p camel-cli --features wasm --test
test_camel_toml_beans` run, the no-wasm lane
(`--no-default-features --features integration-http,itest-e2e` — compiles
the rejection module; modeled on `integration-sql.yml`'s independence
proof), and the slim lane (`--no-default-features --features flavor-slim`
— compiles the no-full-boot module). `camel run` byte-identity is
covered by the existing suite plus the extraction's message-level unit
tests in camel-bundles.

## Affected crates

- `camel-bundles`: new `bean_boot` module (moved validator + helper + error
  enum), gains `camel-bean` dependency (leaf crate, no cycle);
  `CONTEXT.md` bean-loading paragraph reworded.
- `camel-cli`: `wasm` feature forwards `camel-integration-test/wasm`;
  `run.rs` calls the helper (byte-identical wrapper); `plugin.rs` imports
  the moved validator; `test/runner.rs` pointed error; `test/scenario.rs`
  bean-detection term in the boot selection; new test file;
  `tests/fixtures/default-deptree.txt` regenerated.
- `camel-integration-test`: `boot_scenario` registry + helper call +
  no-wasm rejection; gains `camel-bean` dependency; `CONTEXT.md`
  boot_scenario sequence updated.

## Architecture boundaries

Composition-root boot wiring stays in camel-bundles (ADR-0069 §10: route
loading, discovery, startup checks, `ctx.start()` stay with the caller —
unchanged). No new port, no adapter, no component semantics change; the
lean set (ADR-0064) is not grown; hexagonal boundaries untouched (no
camel-core changes).

## Phases

Single phase: one coherent slice (extract → wire → derive → test), no
milestone grouping.
