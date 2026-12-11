# Tasks: test-camel-toml-beans

Single phase (design.md `## Phases`): one coherent slice — extract the
`camel run` WASM-bean loader into a shared camel-bundles helper, wire it
into the FULL test boot, add the LEAN pointed error, add the bean-aware
boot-selection carve-out, with the feature-gated test file authored first
(red-then-green).

Environment for EVERY cargo command in every task:
`export CARGO_TARGET_DIR=/home/shared/tmp/test-camel-toml-beans/target TMPDIR=/home/shared/tmp`.
Never run cargo without it. Worktree: `/home/shared/rust-camel-worktrees/test-camel-toml-beans`.

## Implementation

### Task 1.1: Author the feature-gated test file and record today's red/green states

**Files:**
- `crates/camel-cli/tests/test_camel_toml_beans.rs` (new)

**Steps:**
1. Create the file with NO file-level feature gate and three cfg'd test
   modules plus ungated shared helpers (every test fn is
   `#[tokio::test(flavor = "multi_thread")]` per the `test_beans.rs`
   pattern; shared helpers carry `#[allow(dead_code)]` — whole modules are
   cfg'd out per lane, so some helpers are unused in any given lane):
   - shared helpers (ungated, std only + `camel_cli::commands::test::run_tests`):
     `fn temp_project(tag: &str) -> std::path::PathBuf` creating
     `std::env::temp_dir().join(format!("camel-toml-beans-{tag}-{}", std::process::id()))`;
     `fn write_camel_toml(root: &Path, toml_text: &str)` writing `Camel.toml`;
     `fn copy_fixture(root: &Path)` copying
     `examples/wasm-bean-example/fixtures/text_utils.wasm` (resolve via
     `PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/wasm-bean-example/fixtures/text_utils.wasm")`)
     into `root/plugins/text_utils.wasm` (create_dir_all first);
     `fn write_scenario_doc(root: &Path, yaml: &str)` writing
     `root/telephony.test.yaml`; `fn write_unit_doc(root: &Path, yaml: &str)`
     writing `root/unit.test.yaml`;
     `fn write_route_file(root: &Path, yaml: &str)` writing
     `root/routes.yaml` (scenario docs declare their routes through
     `routeFiles:` — inline `routes:` are rejected at load, rc-9dpx);
     `fn run_tests_at(root: &Path, doc: &str) -> (camel_cli::commands::test::TestRunSummary, Vec<u8>)`
     calling `camel_cli::commands::test::run_tests(&[root.join(doc)], &mut out, &mut err)`
     with `Vec<u8>` buffers and returning (summary, err buffer).
   - `#[cfg(all(feature = "wasm", feature = "integration-http"))] mod wasm_toml_beans`
     — the nine module-1 tests listed below.
   - `#[cfg(all(not(feature = "wasm"), any(feature = "integration-http", feature = "integration-sql", feature = "integration-surreal", feature = "integration-redis")))] mod no_wasm_rejection`
     — the module-2 test.
   - `#[cfg(not(any(feature = "integration-http", feature = "integration-sql", feature = "integration-surreal", feature = "integration-redis")))] mod no_full_boot`
     — the module-3 test.
2. The base project fixture every FULL/LEAN test uses: `Camel.toml` with the
   documented profile-sectioned shape —
   `[default.beans.text_utils]\nplugin = "text_utils"\n\n[default.components.wasm]\nplugins_dir = "plugins"` —
   (the `[default.components.*]` section form: a root-level `components`
   key is rejected when a `[default]` section exists —
   `config.rs:3144`, `plugin.rs:711` precedent) plus
   `plugins/text_utils.wasm` from the fixture, unless a test overrides a
   field (invalid name / missing file / escape / `${env:UNSET_X}` / absent
   plugin).
3. The base FULL document (scenario tier — inline `routes:` are rejected at
   load per rc-9dpx, so it declares `routeFiles:`): helper
   `fn write_route_file(root: &Path, yaml: &str)` writes `root/routes.yaml`
   containing the route wrapped under the top-level `routes:` key
   (`routes:\n  - id: greet\n    from: "direct:start"\n    steps:\n      - bean:\n          name: text_utils\n          method: upper"`
   — a bare YAML sequence without `routes:` fails
   `RouteDslRoutes::deserialize`); the document `root/telephony.test.yaml`
   contains
   `routeFiles:\n  - routes.yaml\nscenario:\n  - send:\n      to: direct:start\n      body: hello\n      expectReply:\n        equals: "HELLO"`
   (scenario actions are the nested map form; `expectReply` takes matcher
   verbs directly; a `direct:` send asserts the route's synchronous reply,
   which is the uppercased body).
4. The base unit document (LEAN tier — inline routes allowed there):
   `routes:\n  - id: greet\n    from: "direct:start"\n    steps:\n      - bean:\n          name: text_utils\n          method: upper\n      - to: "mock:out"\ninputs:\n  - to: "direct:start"\n    body: "x"\nexpects:\n  mock:out:\n    count: 1`.
5. Write the eleven tests across the three modules exactly as specified in
   Tests below. Do not invent additional tests; if a needed test is not
   specified, STOP and report `test-design-gap: <what>`.
6. Run the explicit lane and record per-test state in the task report:
   `cargo test -p camel-cli --features wasm --test test_camel_toml_beans`.
   The repro, pointed-error, validation, and all-fake-carve-out tests are
   RED today; collision, no-Camel-toml, and env-fallback tests are GREEN
   today. Record the repro's exact failure text (must contain
   `Bean not found: text_utils` inside `full-boot-failure`) for the park.

**Tests:** (module `wasm_toml_beans` unless noted; every test: setup builds a
temp project via the helpers → action `run_tests_at` → assertions on
summary + err buffer)
- `full_boot_registers_camel_toml_wasm_beans`: full fixture set (Camel.toml +
  routes.yaml + plugin file + scenario doc) → run → assert
  `summary.exit_code == 0`, err buffer empty of doc errors. Expected RED
  today: doc error containing `full-boot-failure` and
  `Bean not found: text_utils`.
- `lean_still_refuses_camel_toml_beans_with_pointed_error`: unit doc WITHOUT
  a `beans:` block (bean call uncovered) + Camel.toml + plugin file → run →
  assert `summary.exit_code == 2` and err buffer contains ALL of:
  `text_utils`, `Camel.toml`, `LEAN`, and the two escapes wording
  (`declare a stub bean`, `scenario document`); assert it does NOT contain
  bare `Bean not found: text_utils` alone (a bare match with none of the
  policy words is failure). Expected RED today (today's error is the bare
  `Bean not found: text_utils`).
- `lean_stub_wins_over_same_named_camel_toml_bean`: unit doc WITH
  `beans:\n  text_utils:\n    kind: echo` (the pinned stub grammar from
  `test_beans.rs:156-158`; `methods` omitted means the stub accepts every
  invoked method) + Camel.toml declaring the same name + plugin file ABSENT
  (copy_fixture NOT called) → run → assert `summary.exit_code == 0` and err
  buffer has no doc error (stub echo passes body `x` through to
  `mock:out`). Expected GREEN today.
- `no_camel_toml_keeps_stub_only_behavior`: unit doc WITH the echo stub +
  NO Camel.toml (temp project without write_camel_toml) → run → assert
  `summary.exit_code == 0`. Expected GREEN today.
- `env_placeholder_read_failure_falls_back_to_today`: unit doc WITHOUT
  `beans:` block + Camel.toml containing
  `[default]\nlog_level = "${env:UNSET_X}"` and
  `[default.beans.text_utils]\nplugin = "text_utils"` + NO plugin file →
  run → assert doc error contains `Bean not found: text_utils` and does NOT
  contain `placeholder` / `UNSET_X`. Expected GREEN today and after the fix
  (pins the read-failure fallback).
- `no_wasm_build_fails_closed_naming_feature_and_bean` (module
  `no_wasm_rejection`): full fixture set (plugin file present) → run →
  assert `summary.exit_code == 2`, err buffer contains `full-boot-failure`,
  `wasm`, and `text_utils`, and does NOT contain `Bean not found`. Expected
  RED today (module compiles only on the no-wasm lane; see Acceptance for
  the lane).
- `bean_invoking_all_fake_document_runs_through_full_boot`: all-`fake:`
  document (the smoke path is today's selected outcome — `fake:` is the
  ONLY wired scheme): `write_route_file` with the route wrapped under the
  top-level `routes:` key —
  `routes:\n  - id: r\n    from: "fake:in"\n    steps:\n      - bean:\n          name: text_utils\n          method: upper\n      - to: "log:out"`
  — and `fs::create_dir_all(root.join("plugins"))` (the empty dir must
  exist so the plugins-dir canonicalize check passes and the
  plugin-file-not-found rejection fires, not `Plugins directory not
  found`), and the doc `routeFiles:\n  - routes.yaml\nscenario:\n  - send:\n      to: fake:in\n      body: hi`
  — with Camel.toml declaring the bean and plugin file ABSENT → run →
  assert `summary.exit_code == 2` and err buffer contains
  `full-boot-failure` and `text_utils` (the boot ran and the named plugin
  rejection fired — smoke would have passed silently). Expected RED today
  (smoke passes: exit 0).
- `no_full_boot_build_reports_infra_unavailable` (module `no_full_boot`):
  the same all-`fake:` bean document (routeFiles form) + Camel.toml → run →
  assert `summary.exit_code == 2` and err buffer contains
  `infra-unavailable` and `full boot`. Expected RED today (smoke passes:
  exit 0).
- `plugin_validation_failures_fail_the_boot_loudly` (author as three
  separate fns named `validation_invalid_plugin_name`,
  `validation_missing_plugin_file`, `validation_path_escape`; each uses the
  FULL scenario-doc fixture in the `routeFiles` form and asserts the err
  buffer contains `full-boot-failure` AND the specific rejection): (a)
  Camel.toml `plugin = "text utils!"` → assert `Invalid bean plugin name`;
  (b) Camel.toml valid name, `fs::create_dir_all(root.join("plugins"))`
  with NO file inside (the empty dir must exist so the plugins-dir
  canonicalize check passes and the plugin-file rejection fires) → assert
  `WASM bean plugin not found:`; (c) plugin name `escape`, create
  `plugins/` with a
  `std::os::unix::fs::symlink` `escape.wasm` → an EXISTING file OUTSIDE
  `plugins/` (create the target first — a dangling symlink makes
  `canonicalize()` fail with `PluginNotFound` before the escape check;
  unix-only by construction, every lane runs on Linux — note that in a
  `#[cfg(unix)]` + comment) → assert `Bean plugin path escapes plugins
  directory`. All three expected RED today (today they surface as bare
  `Bean not found`).

**Acceptance:**
- `cargo test -p camel-cli --features wasm --test test_camel_toml_beans`
  compiles and runs; per-test red/green states recorded in the task report;
  repro red text recorded verbatim.
- `cargo fmt --check -p camel-cli` exits 0.
- `cargo clippy -p camel-cli --features wasm --all-targets -- -D warnings`
  exits 0.
- No-wasm lane compiles module 2:
  `cargo test -p camel-cli --no-default-features --features integration-http,itest-e2e --test test_camel_toml_beans`
  runs (module-2 test expected RED).
- Slim lane compiles module 3:
  `cargo test -p camel-cli --no-default-features --features flavor-slim --test test_camel_toml_beans`
  runs (module-3 test expected RED).

- [x] 1.1

### Task 1.2: Extract the WASM-bean loader into camel-bundles `bean_boot`

**Files:**
- `crates/camel-bundles/src/bean_boot.rs` (new)
- `crates/camel-bundles/src/lib.rs` (modified)
- `crates/camel-bundles/Cargo.toml` (modified)
- `crates/camel-cli/src/commands/run.rs` (modified)
- `crates/camel-cli/src/commands/plugin.rs` (modified)
- `crates/camel-bundles/CONTEXT.md` (modified)

**Steps:**
1. In `bean_boot.rs` (module declared ungated in `lib.rs` as
   `pub mod bean_boot;`), move `validate_plugins_dir` VERBATIM from
   `crates/camel-cli/src/commands/plugin.rs:285` (same signature
   `pub fn validate_plugins_dir(camel_root: &Path, dir: &str) -> Result<(), String>`;
   keep its doc comment) and move its `#[cfg(test)] mod` unit tests
   (`plugin.rs:635-696` — including the two `#[cfg(unix)]` symlink tests)
   into `bean_boot.rs`.
2. In `plugin.rs`, delete the moved function and tests; replace the two
   call sites (`plugin.rs:378`, `plugin.rs:384`) with
   `camel_bundles::bean_boot::validate_plugins_dir(...)` (add the import).
3. Behind `#[cfg(feature = "wasm")]` in the same module, define:
   ```rust
   pub enum WasmBeanLoadError {
       InvalidPluginsDir(String),                    // "Error: invalid plugins_dir: {0}"
       InvalidPluginName { plugin: String },         // "Invalid bean plugin name '{plugin}': must be alphanumeric with - or _"
       PluginsDirNotFound { dir: String },           // "Plugins directory not found: {dir}"
       PluginNotFound { path: String },              // "WASM bean plugin not found: {path}"
       PathEscape { plugin: String },                // "Bean plugin path escapes plugins directory: {plugin}"
       LoadFailed { bean: String, source: String },  // "Failed to load WASM bean '{bean}': {source}"
       RegisterFailed { bean: String, source: String }, // "Bean registration failed for '{bean}': {source}"
       LockPoisoned { bean: String },                // "Bean registration failed for '{bean}': beans registry lock poisoned"
   }
   ```
   (derive Debug; implement `std::fmt::Display` with the EXACT strings
   shown in the comments — they are today's `eprintln!` texts; implement
   `std::error::Error`.) `LockPoisoned` is a struct variant carrying the
   bean name to keep the message shape; document that this converts
   run.rs's only panic path (poisoned lock, exit 101) into exit 1.
4. Define (still `#[cfg(feature = "wasm")]`):
   ```rust
   pub async fn load_config_wasm_beans(
       ctx: &mut camel_core::CamelContext,
       bean_registry: &std::sync::Arc<std::sync::Mutex<camel_bean::BeanRegistry>>,
       config: &camel_config::config::CamelConfig,
       project_root: &Path,
   ) -> Result<(), WasmBeanLoadError>
   ```
   Move the `run.rs` block (currently `run.rs:359-455`) into it VERBATIM in
   behavior: read `plugins_dir` from
   `config.components.raw.get("wasm").and_then(|v| v.get("plugins_dir")).and_then(|v| v.as_str()).unwrap_or("plugins")`;
   call the moved `validate_plugins_dir(project_root, plugins_dir_raw)` and
   map Err to `WasmBeanLoadError::InvalidPluginsDir(e)`; then for each
   `(bean_name, bean_cfg)` in `&config.beans` keep the exact sequence:
   `tracing::info!` registering log → charset check (alphanumeric/`-`/`_`)
   → `plugins_dir` join + canonicalize checks (dir-not-found,
   plugin-not-found, starts_with escape) →
   `WasmConfig::from_limits(&bean_cfg.limits)` → `WasmBean::new(&wasm_path,
   wasm_config, Arc::new(RegistryComponentContext::new(component_registry)
   .with_component_metric_levers(...).with_shutdown_slot(ctx.shutdown_token_slot())), bean_cfg.config.clone())`
   with the SAME metric-lever wiring (`ctx.metrics()`,
   `config.observability.metrics.components_enabled()`,
   `config.observability.metrics.component_metrics_levers()`) →
   tracing loaded log → registry register. Replace EVERY
   `eprintln!`+`exit(1)` with the matching error variant via `?` / mapping;
   replace the `.expect("beans registry lock")` with a
   `PoisonErrors`-style map to `WasmBeanLoadError::LockPoisoned { bean }`.
   Keep the `tracing::info!` lines byte-identical.
5. In `Cargo.toml`: `camel-bean = { workspace = true, optional = true }` and
   extend `wasm = ["dep:camel-component-wasm", "dep:camel-bean"]`.
6. In `run.rs`: replace the whole `#[cfg(feature = "wasm")]` block with
   ```rust
   #[cfg(feature = "wasm")]
   if let Some(ref bean_reg) = beans_registry {
       if let Err(e) = camel_bundles::bean_boot::load_config_wasm_beans(
           &mut ctx,
           bean_reg,
           &camel_config,
           &spec.project_root,
       )
       .await
       {
           eprintln!("{e}");
           std::process::exit(1);
       }
   }
   ```
   (same position: after the function-runtime block, before the security
   compile context; `bean_reg` type matches — verify the
   `Arc<Mutex<BeanRegistry>>` shape at `run.rs:315`).
7. Update `crates/camel-bundles/CONTEXT.md` "WASM bundle base dir."
   paragraph (`CONTEXT.md:128-131`): WASM bean loading is offered as the
   shared `bean_boot::load_config_wasm_beans` seam; `boot` itself still
   registers components only — callers invoke the helper before route
   compilation (`camel run` and the scenario-tier boot).
8. Unit tests in `bean_boot.rs` (in addition to the moved validator tests):
   `display_texts_match_run_rs_messages` gated `#[cfg(feature = "wasm")]`
   (the error enum is wasm-gated; the gate keeps
   `cargo test -p camel-bundles --no-default-features` compiling cleanly),
   asserting each variant's Display output equals the exact old `eprintln!`
   string (embed the expected strings in the assertions); `plugins_dir_defaults_to_plugins` calling a
   helper `fn plugins_dir_from(config: &CamelConfig) -> String` gated
   `#[cfg(any(feature = "wasm", test))]` (also used by
   `load_config_wasm_beans`) — assert `"plugins"` when no
   `[default.components.wasm] plugins_dir` is configured.

**Acceptance:**
- `cargo test -p camel-bundles --features wasm` passes (moved + new unit
  tests).
- `cargo test -p camel-cli --features wasm --test test_camel_toml_beans` —
  same states as task 1.1 (nothing flips yet: boot_scenario not wired).
- `cargo fmt --check -p camel-bundles -p camel-cli` exits 0.
- `cargo clippy -p camel-bundles --features wasm --all-targets -- -D warnings`
  and `cargo clippy -p camel-cli --features wasm --all-targets -- -D warnings`
  exit 0.
- `cargo xtask lint-single-source` exits 0 (no duplicated validator).

- [x] 1.2

### Task 1.3: Wire the FULL test boot to load Camel.toml beans; loud no-wasm rejection; deptree regen

**Files:**
- `crates/camel-cli/Cargo.toml` (modified)
- `crates/camel-integration-test/Cargo.toml` (modified)
- `crates/camel-integration-test/src/boot_scenario.rs` (modified)
- `crates/camel-integration-test/CONTEXT.md` (modified)
- `crates/camel-cli/tests/fixtures/default-deptree.txt` (modified)

**Steps:**
1. `crates/camel-cli/Cargo.toml`: extend the `wasm` feature to
   `["dep:camel-component-wasm", "camel-bundles/wasm", "camel-integration-test/wasm"]`.
2. `crates/camel-integration-test/Cargo.toml`: add the plain (ungated)
   dependency `camel-bean.workspace = true` (the registry creation mirrors
   `camel run`'s ungated `beans_registry` build; verify no cycle — camel-bean
   is a leaf).
3. In `boot_scenario.rs`, after the sqlite `:memory:` lint and BEFORE
   `configure_context_with_beans`:
   ```rust
   #[cfg(not(feature = "wasm"))]
   if !config.beans.is_empty() {
       let mut names: Vec<String> = config.beans.keys().cloned().collect();
       names.sort();
       return Err(CamelError::Config(format!(
           "Camel.toml declares bean(s) [{}] but this build lacks the `wasm` feature; rebuild with the `wasm` feature (or a flavor that includes it) to load Camel.toml beans",
           names.join(", ")
       )));
   }
   ```
4. Replace `let mut ctx = CamelConfig::configure_context_with_beans(&config, None).await?;`
   with the registry-building form (mirroring `run.rs:314-321`, ungated):
   ```rust
   let beans_registry = if config.beans.is_empty() {
       None
   } else {
       Some(std::sync::Arc::new(std::sync::Mutex::new(camel_bean::BeanRegistry::new())))
   };
   let mut ctx = CamelConfig::configure_context_with_beans(&config, beans_registry.clone()).await?;
   ```
5. After the `install_bind_exposure_acks` call and BEFORE
   `camel_bundles::boot` (mirroring `camel run`'s placement — component
   registry exists, routes not yet added), add:
   ```rust
   #[cfg(feature = "wasm")]
   if let Some(reg) = &beans_registry {
       camel_bundles::bean_boot::load_config_wasm_beans(&mut ctx, reg, &config, root)
           .await
           .map_err(|e| CamelError::Config(e.to_string()))?;
   }
   ```
6. Regenerate the golden feature-closure fixture exactly as documented in
   `crates/camel-cli/tests/feature_profiles.rs:16-20` (the
   `CARGO_TERM_COLOR=never cargo tree -p camel-cli -e features,no-dev
   --prefix none --locked | sed -E 's| \(/[^)]*\)||g; s| \(\*\)||g; s| \[\*\]||g' | LC_ALL=C sort -u`
   pipeline into
   `crates/camel-cli/tests/fixtures/default-deptree.txt`).
7. Update `crates/camel-integration-test/CONTEXT.md` scenario-boot
   paragraph (`CONTEXT.md:145-153`): the sequence gains "register the
   `Camel.toml` WASM bean plugins through
   `camel_bundles::bean_boot::load_config_wasm_beans` (wasm feature) after
   the bind acknowledgements, before route discovery; without the wasm
   feature a bean-declaring config fails closed naming the feature and the
   beans".

**Acceptance:**
- `cargo test -p camel-cli --features wasm --test test_camel_toml_beans`:
  `full_boot_registers_camel_toml_wasm_beans` GREEN (record the pass),
  `validation_*` tests GREEN, module-1 LEAN/collision/no-Camel-toml/
  env-fallback states unchanged from task 1.1.
- `cargo test -p camel-cli --no-default-features --features integration-http,itest-e2e --test test_camel_toml_beans`:
  `no_wasm_build_fails_closed_naming_feature_and_bean` GREEN (record test
  name + pass).
- `cargo test -p camel-cli --features wasm --lib` passes;
  `cargo test --workspace --lib` passes.
- `cargo test -p camel-cli --no-default-features --features flavor-slim --test test_camel_toml_beans`:
  module-3 test still RED (carve-out lands in task 1.5).
- `cargo fmt --check -p camel-cli -p camel-integration-test` exits 0;
  `cargo clippy -p camel-cli --features wasm --all-targets -- -D warnings`
  and `cargo clippy -p camel-integration-test --features wasm --all-targets -- -D warnings`
  exit 0.
- `cargo test -p camel-cli --test feature_profiles` passes (golden deptree
  matches; it is an integration test, not `--lib`; if the regeneration
  command's exact flags differ in the file, follow the file — the fixture
  must be regenerated, not hand-edited).

- [x] 1.3

### Task 1.4: LEAN pointed error for Camel.toml-only beans

**Files:**
- `crates/camel-cli/src/commands/test/runner.rs` (modified)
- `crates/camel-cli/src/commands/test.rs` (modified)

**Steps:**
1. In `runner.rs`, restructure `stub_registry` (`runner.rs:648-656`) so the
   uncovered-bean check runs for documents WITHOUT a `beans:` block too —
   the current early
   `let Some(decls) = doc.bean_decls() else { return Ok(None); }`
   (`runner.rs:652-654`) must move AFTER the new check. New shape: give the
   fn a `doc_dir: &Path` parameter; compute
   `let calls = collect_bean_calls(defs);` and the covered-name set from
   `doc.bean_decls()` (empty when `None`); resolve the root ONCE outside
   any loop with `find_camel_toml_root(doc_dir)` (local fn); if any call
   name is uncovered AND a root exists, read the declared bean names
   through `camel_config::CamelConfig::from_file_sealed` — guard the read
   so nothing propagates:
   `if let Some(toml_path_str) = root.join("Camel.toml").to_str() && let Ok(cfg) = CamelConfig::from_file_sealed(toml_path_str, "default", &|name| doc.env.get(name).cloned())`
   — the same sealed, profile-selected loader the FULL boot uses (the
   profile is a plain `&str`; the unit document env closure is the lookup,
   fixture values first, ambient never); any non-UTF-8 path or sealed-load
   failure (including unresolved `${env:}` placeholders, unreadable file)
   skips the pointed error and falls back to today's behavior (NO `?` on
   the read). If `cfg.beans` contains the uncovered name, return
   `Err(format!("bean '{name}' is declared in {toml_path}, but the LEAN tier never loads user beans (mock-testkit: LEAN SHALL NOT load user beans); declare a stub bean in the document's beans: block or run it as a scenario document"))`.
   Only after the check: documents with `doc.bean_decls() == None` return
   `Ok(None)` as today; documents with decls build the stub registry as
   today. The read is LAZY: it runs only when an uncovered bean call AND a
   `Camel.toml` root exist — a document that invokes no uncovered bean, or
   has no `Camel.toml` ancestor, never triggers it, so LEAN documents are
   never newly failed by the read. Beans live under the selected profile
   section (`[default.beans.*]`, the documented shape in
   `docs/src/components/wasm.md`), not necessarily top-level `[beans.*]`;
   tests pin the profile-sectioned fixture shape, and one test pins the
   fallback (`Camel.toml` with `${env:UNSET_X}` → today's `Bean not found`,
   never a placeholder error). Do not use `from_file_with_env_and_lookup`
   (it merges ambient `CAMEL_*` overrides — not hermetic).
2. Thread `doc_dir` through `run_test_doc_with_defs`
   (`runner.rs:874`, signature gains `doc_dir: &Path`) and its two callers:
   `run_test_doc` (`runner.rs:853`, already has `doc_dir`) and the driver
   call site in `crates/camel-cli/src/commands/test.rs` (grep
   `run_test_doc_with_defs` — it holds `parent_dir`).
3. Verify the module-1 tests `lean_still_refuses_camel_toml_beans_with_pointed_error`
   and `env_placeholder_read_failure_falls_back_to_today` now pass, and
   `lean_stub_wins_over_same_named_camel_toml_bean` /
   `no_camel_toml_keeps_stub_only_behavior` stay GREEN (covered names never
   trigger the read; no root → no read).

**Acceptance:**
- `cargo test -p camel-cli --features wasm --test test_camel_toml_beans`:
  the four LEAN-path tests GREEN (record names + pass); the FULL-path tests
  unchanged.
- `cargo test -p camel-cli --features wasm --lib` passes (runner_tests
  incl. `find_camel_toml_root` suite).
- `cargo fmt --check -p camel-cli` exits 0;
  `cargo clippy -p camel-cli --features wasm --all-targets -- -D warnings`
  exits 0.

- [x] 1.4

### Task 1.5: Bean-aware boot selection carve-out in the scenario tier

**Files:**
- `crates/camel-cli/src/commands/test/scenario.rs` (modified)

**Steps:**
1. Add a private helper
   `fn doc_invokes_beans(doc: &ScenarioDocument, root: &Path) -> bool`:
   match on `doc.route_source` with a `_ => false` wildcard arm (the enum
   is `#[non_exhaustive]` from a foreign crate — a closed match does not
   compile): `RouteSource::Inline(defs)` → walk
   `super::beans::collect_bean_calls(defs)` directly (inline routes are
   already parsed `Vec<RouteDefinition>`; this arm is defense-in-depth —
   the load rejects inline scenario routes, rc-9dpx); file forms → for
   each entry, `routeFilesFromRoot` joins against `root`,
   `routeFiles` join against `doc.source_path.parent()` (the same anchors
   `runner::load_routes` uses) and parse via
   `camel_dsl::load_from_file_with_env(&path, &lookup)` — where
   `lookup = |name| doc.env.as_ref().and_then(|m| m.get(name).cloned())`
   (the base layer of the boot's `LayeredEnv`; ambient never). Walk the
   parsed defs with `super::beans::collect_bean_calls(&defs)` (already in
   this module tree) and return `!calls.is_empty()`. On ANY parse/load
   error return `false` (fall-through — boot selection may only grow; no
   new failure class for smoke documents).
2. In `run_scenario_doc`, inside the smoke-fallback branch (after the
   full-boot `#[cfg(any(integration-*))]` predicate declined), guard BOTH
   arms with the smoke-eligibility predicate
   `wired.iter().all(|r| scheme_of(&r.endpoint) == FAKE_SCHEME) && doc_invokes_beans(doc, root)`
   — so a document with a wired scheme outside `BOOT_SCHEMES` (e.g.
   `kafka:`, or `http:` in a sql-only build) still falls through to
   `run_scenario_fake_smoke`'s existing `infra-unavailable` adapter error
   (`scenario.rs:496-517`); the carve-out applies only where the smoke path
   was the selected outcome for a smoke-eligible (all-`fake:`) document:
   - Under the same `#[cfg(any(feature = "integration-http", ...))]` gate:
     if the guard holds,
     `return run_scenario_full_boot(doc, root).await;` before
     `run_scenario_fake_smoke`.
   - Under `#[cfg(not(any(...)))]`: if the guard holds, return a
     `ScenarioDocResult` with `doc_error: Some("infra-unavailable: document invokes bean steps that need the full boot; this build provides no full boot (integration features off)".to_string())`
     and `apparatus: true` — mirroring the existing missing-adapter
     infra-unavailable shape.
   - Remove the now-stale `#[cfg_attr(not(any(integration-*)),
     allow(unused_variables))]` on the `root` parameter
     (`scenario.rs:344-352`): `doc_invokes_beans(doc, root)` uses `root` in
     both cfg polarity arms.
3. Verify `bean_invoking_all_fake_document_runs_through_full_boot` (module
   1) and `no_full_boot_build_reports_infra_unavailable` (module 3) now
   pass, and no existing scenario behavior changes: run
   `cargo test -p camel-integration-test --features http` and the
   camel-cli lane.

**Acceptance:**
- `cargo test -p camel-cli --features wasm --test test_camel_toml_beans`:
  all nine module-1 tests GREEN (record names + pass).
- `cargo test -p camel-cli --no-default-features --features flavor-slim --test test_camel_toml_beans`:
  `no_full_boot_build_reports_infra_unavailable` GREEN (record name + pass).
- `cargo test -p camel-integration-test --features http` passes;
  `cargo test --workspace --lib` passes.
- `cargo fmt --check -p camel-cli` exits 0;
  `cargo clippy -p camel-cli --features wasm --all-targets -- -D warnings`
  exits 0.

- [x] 1.5
