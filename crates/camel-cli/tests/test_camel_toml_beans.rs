//! Integration tests for `Camel.toml` WASM beans under `camel test`
//! (OpenSpec change `test-camel-toml-beans`, task 1.1).
//!
//! Today's defect: `camel run` registers `[<profile>.beans.*]` WASM plugins
//! and the FULL scenario boot never does, so a scenario document whose route
//! invokes such a bean fails with a bare `Bean not found: <name>`. These
//! tests are authored against the POST-FIX behavior; the red/green states
//! recorded in the task report pin today's behavior, and later tasks make
//! the red ones green.
//!
//! No file-level feature gate: three cfg'd modules keep every lane compiling
//! exactly the sections that can run there.
//!
//! # Fixture shapes (all pinned by the change design)
//!
//! - `Camel.toml` beans live under the profile section
//!   (`[default.beans.*]`); a root-level `components` key is rejected when a
//!   `[default]` section exists, so `plugins_dir` lives in
//!   `[default.components.wasm]` too.
//! - Scenario documents declare their routes through `routeFiles:`; inline
//!   `routes:` are rejected at load (rc-9dpx).
//! - Route files keep the top-level `routes:` wrapper
//!   (`RouteDslRoutes::deserialize` rejects bare sequences).
//! - Scenario actions are the nested map form; `expectReply` takes matcher
//!   verbs directly (`equals`).

use std::fs;
use std::path::{Path, PathBuf};

use camel_cli::commands::test::TestRunSummary;
use camel_cli::commands::test::run_tests;

/// The documented profile-sectioned `Camel.toml` shape: root-level
/// `components` would be rejected once `[default]` exists
/// (`config.rs` root-key policy), so the section form is the only accepted
/// one.
#[allow(dead_code)]
const CAMEL_TOML: &str = r#"
[default.beans.text_utils]
plugin = "text_utils"

[default.components.wasm]
plugins_dir = "plugins"
"#;

/// Route for the FULL scenario fixture: the route's synchronous reply is the
/// bean's uppercased body. Wrapped under `routes:` — a bare YAML sequence
/// fails `RouteDslRoutes::deserialize`.
#[allow(dead_code)]
const ROUTE_DIRECT: &str = r#"
routes:
  - id: greet
    from: "direct:start"
    steps:
      - bean:
          name: text_utils
          method: upper
"#;

/// The FULL scenario document: a `direct:` send asserts the route's
/// synchronous reply, which is the uppercased body.
#[allow(dead_code)]
const DOC_DIRECT: &str = r#"
routeFiles:
  - routes.yaml
scenario:
  - send:
      to: direct:start
      body: hello
      expectReply:
        equals: "HELLO"
"#;

/// The all-`fake:` route (`fake:` is the ONLY wired scheme): the smoke path
/// is today's selected outcome for it, and the carve-out must route a
/// bean-invoking document through the full boot instead.
#[allow(dead_code)]
const ROUTE_FAKE: &str = r#"
routes:
  - id: r
    from: "fake:in"
    steps:
      - bean:
          name: text_utils
          method: upper
      - to: "log:out"
"#;

/// The all-`fake:` scenario document (routeFiles form).
#[allow(dead_code)]
const DOC_FAKE: &str = r#"
routeFiles:
  - routes.yaml
scenario:
  - send:
      to: fake:in
      body: hi
"#;

/// The LEAN (unit) document WITHOUT a `beans:` block: the bean call is
/// uncovered, so a `Camel.toml`-only declaration is the LEAN pointed-error
/// case.
#[allow(dead_code)]
const UNIT_DOC: &str = r#"
routes:
  - id: greet
    from: "direct:start"
    steps:
      - bean:
          name: text_utils
          method: upper
      - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#;

/// The LEAN document WITH the pinned echo stub (`methods` omitted means the
/// stub accepts every invoked method): the stub passes body `x` through to
/// `mock:out`.
#[allow(dead_code)]
const UNIT_DOC_WITH_STUB: &str = r#"
routes:
  - id: greet
    from: "direct:start"
    steps:
      - bean:
          name: text_utils
          method: upper
      - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
beans:
  text_utils:
    kind: echo
expects:
  mock:out:
    count: 1
"#;

/// Project root for one test: a per-process, per-tag temp directory.
#[allow(dead_code)]
fn temp_project(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("camel-toml-beans-{tag}-{}", std::process::id()));
    fs::create_dir_all(&root).expect("create temp project"); // allow-unwrap
    root
}

#[allow(dead_code)]
fn write_camel_toml(root: &Path, toml_text: &str) {
    fs::write(root.join("Camel.toml"), toml_text).expect("write Camel.toml"); // allow-unwrap
}

/// Copy the checked-in `text_utils.wasm` fixture into `<root>/plugins/`.
#[allow(dead_code)]
fn copy_fixture(root: &Path) {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/wasm-bean-example/fixtures/text_utils.wasm");
    let plugins = root.join("plugins");
    fs::create_dir_all(&plugins).expect("create plugins dir"); // allow-unwrap
    fs::copy(&fixture, plugins.join("text_utils.wasm")).expect("copy text_utils.wasm"); // allow-unwrap
}

#[allow(dead_code)]
fn write_scenario_doc(root: &Path, yaml: &str) {
    fs::write(root.join("telephony.test.yaml"), yaml).expect("write telephony.test.yaml"); // allow-unwrap
}

#[allow(dead_code)]
fn write_unit_doc(root: &Path, yaml: &str) {
    fs::write(root.join("unit.test.yaml"), yaml).expect("write unit.test.yaml"); // allow-unwrap
}

/// Scenario documents declare their routes through `routeFiles:` — inline
/// `routes:` are rejected at load (rc-9dpx).
#[allow(dead_code)]
fn write_route_file(root: &Path, yaml: &str) {
    fs::write(root.join("routes.yaml"), yaml).expect("write routes.yaml"); // allow-unwrap
}

/// Run `run_tests` on one document and return the summary plus the err
/// buffer (doc errors are written there as `<path>: <error>`).
#[allow(dead_code)]
async fn run_tests_at(root: &Path, doc: &str) -> (TestRunSummary, Vec<u8>) {
    let mut out: Vec<u8> = Vec::new();
    let mut err: Vec<u8> = Vec::new();
    let summary = run_tests(&[root.join(doc)], &mut out, &mut err).await;
    (summary, err)
}

#[cfg(all(feature = "wasm", feature = "integration-http"))]
mod wasm_toml_beans {
    use super::*;

    /// The repro: a scenario document whose route invokes a `Camel.toml`
    /// WASM bean must run through the full boot once the boot registers the
    /// declared plugins. RED today (bare `Bean not found: text_utils`).
    #[tokio::test(flavor = "multi_thread")]
    async fn full_boot_registers_camel_toml_wasm_beans() {
        let root = temp_project("full-boot-registers");
        write_camel_toml(&root, CAMEL_TOML);
        copy_fixture(&root);
        write_route_file(&root, ROUTE_DIRECT);
        write_scenario_doc(&root, DOC_DIRECT);

        let (summary, err) = run_tests_at(&root, "telephony.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert_eq!(
            summary.exit_code, 0,
            "full boot must pass with the Camel.toml bean registered; err: {err_text}"
        );
        assert!(
            err_text.is_empty(),
            "no doc error expected on the happy path; err: {err_text}"
        );
    }

    /// LEAN still refuses to load user beans, but the failure must be the
    /// pointed policy error (bean, file, LEAN, both escapes) instead of the
    /// bare route-add failure. RED today.
    #[tokio::test(flavor = "multi_thread")]
    async fn lean_still_refuses_camel_toml_beans_with_pointed_error() {
        let root = temp_project("lean-pointed");
        write_camel_toml(&root, CAMEL_TOML);
        copy_fixture(&root);
        write_unit_doc(&root, UNIT_DOC);

        let (summary, err) = run_tests_at(&root, "unit.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert_eq!(
            summary.exit_code, 2,
            "the LEAN pointed error is apparatus class (exit 2); err: {err_text}"
        );
        for needle in [
            "text_utils",
            "Camel.toml",
            "LEAN",
            "declare a stub bean",
            "scenario document",
        ] {
            assert!(
                err_text.contains(needle),
                "the pointed error must contain {needle:?}; err: {err_text}"
            );
        }
        assert!(
            !(err_text.contains("Bean not found: text_utils")
                && !err_text.contains("Camel.toml")
                && !err_text.contains("LEAN")),
            "a bare `Bean not found: text_utils` with none of the policy words \
             is today's failure, not the pointed error; err: {err_text}"
        );
    }

    /// The LEAN stub wins over a same-named `Camel.toml` bean: LEAN never
    /// loads the plugin (no `plugins/` file here at all), the stub echo
    /// passes body `x` through, and the document passes. GREEN today.
    #[tokio::test(flavor = "multi_thread")]
    async fn lean_stub_wins_over_same_named_camel_toml_bean() {
        let root = temp_project("lean-stub-wins");
        write_camel_toml(&root, CAMEL_TOML);
        // copy_fixture is deliberately NOT called: the stub needs no plugin.
        write_unit_doc(&root, UNIT_DOC_WITH_STUB);

        let (summary, err) = run_tests_at(&root, "unit.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert_eq!(
            summary.exit_code, 0,
            "the stub must resolve the bean; err: {err_text}"
        );
        assert!(
            err_text.is_empty(),
            "no doc error expected: the stub covers the call; err: {err_text}"
        );
    }

    /// Without a `Camel.toml` the LEAN tier keeps today's stub-only
    /// behavior. GREEN today.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_camel_toml_keeps_stub_only_behavior() {
        let root = temp_project("no-camel-toml");
        // No Camel.toml at all: the stub registry is the only population.
        write_unit_doc(&root, UNIT_DOC_WITH_STUB);

        let (summary, err) = run_tests_at(&root, "unit.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert_eq!(
            summary.exit_code, 0,
            "stub-only behavior must be unchanged; err: {err_text}"
        );
    }

    /// A sealed-read failure (unresolved `${env:}` placeholder, absent plugin
    /// file) falls back to today's bare `Bean not found`, never a new
    /// placeholder failure class. GREEN today and after the fix.
    #[tokio::test(flavor = "multi_thread")]
    async fn env_placeholder_read_failure_falls_back_to_today() {
        let root = temp_project("env-fallback");
        write_camel_toml(
            &root,
            r#"
[default]
log_level = "${env:UNSET_X}"

[default.beans.text_utils]
plugin = "text_utils"
"#,
        );
        // No plugin file: the fallback must not depend on one.
        write_unit_doc(&root, UNIT_DOC);

        let (_summary, err) = run_tests_at(&root, "unit.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert!(
            err_text.contains("Bean not found: text_utils"),
            "the read failure must fall back to today's bare failure; err: {err_text}"
        );
        assert!(
            !err_text.contains("placeholder"),
            "the fallback must never surface a placeholder error; err: {err_text}"
        );
        assert!(
            !err_text.contains("UNSET_X"),
            "the fallback must never name the unresolved variable; err: {err_text}"
        );
    }

    /// An all-`fake:` document that invokes a bean is not smoke-eligible: it
    /// must run through the full boot, where the absent plugin file fires the
    /// named rejection. RED today (the smoke path passes silently, exit 0).
    #[tokio::test(flavor = "multi_thread")]
    async fn bean_invoking_all_fake_document_runs_through_full_boot() {
        let root = temp_project("fake-full-boot");
        write_camel_toml(&root, CAMEL_TOML);
        // The empty plugins dir must exist so the plugins-dir canonicalize
        // check passes and the plugin-file rejection fires (not
        // `Plugins directory not found`).
        fs::create_dir_all(root.join("plugins")).expect("create plugins dir"); // allow-unwrap
        write_route_file(&root, ROUTE_FAKE);
        write_scenario_doc(&root, DOC_FAKE);

        let (summary, err) = run_tests_at(&root, "telephony.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert_eq!(
            summary.exit_code, 2,
            "the full boot must fail on the absent plugin; err: {err_text}"
        );
        assert!(
            err_text.contains("full-boot-failure"),
            "the rejection must keep the full-boot-failure class; err: {err_text}"
        );
        assert!(
            err_text.contains("text_utils"),
            "the rejection must name the declared bean; err: {err_text}"
        );
        assert!(
            err_text.contains("plugin"),
            "expected the named plugin rejection, got: {err_text}"
        );
    }

    /// An invalid plugin name fails the boot loudly. RED today (bare
    /// `Bean not found`).
    #[tokio::test(flavor = "multi_thread")]
    async fn validation_invalid_plugin_name() {
        let root = temp_project("validation-invalid-name");
        write_camel_toml(
            &root,
            r#"
[default.beans.text_utils]
plugin = "text utils!"

[default.components.wasm]
plugins_dir = "plugins"
"#,
        );
        copy_fixture(&root);
        write_route_file(&root, ROUTE_DIRECT);
        write_scenario_doc(&root, DOC_DIRECT);

        let (_summary, err) = run_tests_at(&root, "telephony.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert!(
            err_text.contains("full-boot-failure"),
            "the rejection must keep the full-boot-failure class; err: {err_text}"
        );
        assert!(
            err_text.contains("Invalid bean plugin name"),
            "the boot must reject the invalid plugin name; err: {err_text}"
        );
    }

    /// A missing plugin file fails the boot loudly. The empty `plugins/` dir
    /// must exist so the plugins-dir canonicalize check passes and the
    /// plugin-file rejection fires. RED today (bare `Bean not found`).
    #[tokio::test(flavor = "multi_thread")]
    async fn validation_missing_plugin_file() {
        let root = temp_project("validation-missing-file");
        write_camel_toml(&root, CAMEL_TOML);
        fs::create_dir_all(root.join("plugins")).expect("create plugins dir"); // allow-unwrap
        write_route_file(&root, ROUTE_DIRECT);
        write_scenario_doc(&root, DOC_DIRECT);

        let (_summary, err) = run_tests_at(&root, "telephony.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert!(
            err_text.contains("full-boot-failure"),
            "the rejection must keep the full-boot-failure class; err: {err_text}"
        );
        assert!(
            err_text.contains("WASM bean plugin not found:"),
            "the boot must reject the missing plugin file; err: {err_text}"
        );
    }

    /// A plugin path escaping `plugins/` fails the boot loudly. Unix-only by
    /// construction: the escape is a symlink, and every lane runs on Linux.
    /// The symlink target must EXIST first — a dangling symlink makes
    /// `canonicalize()` fail with `PluginNotFound` before the escape check.
    /// RED today (bare `Bean not found`).
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn validation_path_escape() {
        let root = temp_project("validation-path-escape");
        write_camel_toml(
            &root,
            r#"
[default.beans.text_utils]
plugin = "escape"

[default.components.wasm]
plugins_dir = "plugins"
"#,
        );
        let plugins = root.join("plugins");
        fs::create_dir_all(&plugins).expect("create plugins dir"); // allow-unwrap
        let target = root.join("outside.wasm");
        fs::write(&target, b"not a wasm module").expect("write outside target"); // allow-unwrap
        std::os::unix::fs::symlink(&target, plugins.join("escape.wasm"))
            .expect("symlink escape.wasm outside plugins"); // allow-unwrap
        write_route_file(&root, ROUTE_DIRECT);
        write_scenario_doc(&root, DOC_DIRECT);

        let (_summary, err) = run_tests_at(&root, "telephony.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert!(
            err_text.contains("full-boot-failure"),
            "the rejection must keep the full-boot-failure class; err: {err_text}"
        );
        assert!(
            err_text.contains("Bean plugin path escapes plugins directory"),
            "the boot must reject the escaping plugin path; err: {err_text}"
        );
    }
}

#[cfg(all(
    not(feature = "wasm"),
    any(
        feature = "integration-http",
        feature = "integration-sql",
        feature = "integration-surreal",
        feature = "integration-redis"
    )
))]
mod no_wasm_rejection {
    use super::*;

    /// A build without the `wasm` feature must fail closed at boot, naming
    /// the feature and the declared bean — never fall through to a bare
    /// `Bean not found`. RED today.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_wasm_build_fails_closed_naming_feature_and_bean() {
        // The tag must not contain `wasm`: the temp path is echoed in the
        // err buffer, and it would satisfy the feature-name assertion for
        // free.
        let root = temp_project("no-feature-rejection");
        write_camel_toml(&root, CAMEL_TOML);
        copy_fixture(&root);
        write_route_file(&root, ROUTE_DIRECT);
        write_scenario_doc(&root, DOC_DIRECT);

        let (summary, err) = run_tests_at(&root, "telephony.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert_eq!(
            summary.exit_code, 2,
            "the missing feature is apparatus class (exit 2); err: {err_text}"
        );
        assert!(
            err_text.contains("full-boot-failure"),
            "the rejection must keep the full-boot-failure class; err: {err_text}"
        );
        assert!(
            err_text.contains("wasm"),
            "the rejection must name the missing feature; err: {err_text}"
        );
        assert!(
            err_text.contains("text_utils"),
            "the rejection must name the declared bean; err: {err_text}"
        );
        assert!(
            !err_text.contains("Bean not found"),
            "the rejection must not fall through to the bare route-add failure; err: {err_text}"
        );
    }
}

#[cfg(not(any(
    feature = "integration-http",
    feature = "integration-sql",
    feature = "integration-surreal",
    feature = "integration-redis"
)))]
mod no_full_boot {
    use super::*;

    /// A build with no full boot must report the `infra-unavailable`
    /// apparatus class naming the missing full boot for a bean-invoking
    /// document — never smoke it silently. RED today (smoke passes: exit 0).
    #[tokio::test(flavor = "multi_thread")]
    async fn no_full_boot_build_reports_infra_unavailable() {
        let root = temp_project("no-full-boot");
        write_camel_toml(&root, CAMEL_TOML);
        // The empty plugins dir must exist so the plugins-dir canonicalize
        // check passes and the plugin-file rejection fires.
        fs::create_dir_all(root.join("plugins")).expect("create plugins dir"); // allow-unwrap
        write_route_file(&root, ROUTE_FAKE);
        write_scenario_doc(&root, DOC_FAKE);

        let (summary, err) = run_tests_at(&root, "telephony.test.yaml").await;
        let err_text = String::from_utf8_lossy(&err);
        assert_eq!(
            summary.exit_code, 2,
            "the missing full boot is apparatus class (exit 2); err: {err_text}"
        );
        assert!(
            err_text.contains("infra-unavailable"),
            "the rejection must use the infra-unavailable class; err: {err_text}"
        );
        assert!(
            err_text.contains("full boot"),
            "the rejection must name the missing full boot; err: {err_text}"
        );
    }
}
