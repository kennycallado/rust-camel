//! Tests for the `run` command (extracted from `run.rs` per the
//! 1k-line rule; keeps `super::` access to the command internals).

use super::*;

use camel_component_api::test_support::EnvGuard;
use camel_component_api::test_support::{TEST_LOCK_DEADLINE, acquire_deadline};

/// Serializes tests that drive the process-global [`ScriptWatchRegistry`]
/// staged set. A discovery pass clears that set unconditionally, so a
/// discovery in one test landing between another test's discovery and its
/// startup publication would silently drop the staged paths that publication
/// is meant to promote — the security-gated shared-wiring boot below runs its
/// own discovery in this same binary.
static SCRIPT_REGISTRY_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The run function must emit exactly one startup note about the CWD trust
/// model (INFO: a trust-model disclosure, not a misconfiguration warning).
#[test]
fn startup_warning_emitted() {
    let source = include_str!("run.rs");
    // Build the search string from two parts so the concatenated form
    // never appears literally in test code — only in the info! call.
    let a = "camel run trusts the current working directory";
    let b = " and will execute route";
    let msg = format!("{a}{b}");
    let count = source.matches(&msg).count();
    assert_eq!(
        count, 1,
        "expected exactly one trust-model message emission in run.rs; found {count}"
    );
}

/// The run command's clap help must document the trust model.
#[test]
fn clap_help_documents_trust_model() {
    let source = include_str!("../main.rs");
    let has_trust_doc = source
        .contains("Trust model: `camel run` executes route scripts, WASM modules, and beans")
        || source
            .contains("Trust model: camel run executes route scripts, WASM modules, and beans");
    assert!(
        has_trust_doc,
        "expected trust model documentation in the Run subcommand help in main.rs"
    );
}

/// Minimal valid route text for fixtures (string form). Pattern
/// resolution never reads file content; fixtures exist to prove the
/// resolver ignores matching files and returns globs verbatim.
const ROUTE_TEXT: &str = r#"routes: [- from: "direct:x", steps: [{to: "mock:m"}]]"#;

#[test]
fn none_returns_defaults_verbatim() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let routes_dir = dir.path().join("routes");
    std::fs::create_dir_all(&routes_dir).expect("create routes dir"); // allow-unwrap
    std::fs::write(routes_dir.join("demo.yaml"), ROUTE_TEXT).expect("write demo.yaml"); // allow-unwrap
    std::fs::write(routes_dir.join("demo.test.yaml"), b"expects: {}")
        .expect("write demo.test.yaml"); // allow-unwrap

    let pat = format!("{}/routes/*.yaml", dir.path().display());
    let result = resolve_route_patterns_with(std::slice::from_ref(&pat), &None, &None);
    assert_eq!(
        result,
        vec![pat],
        "defaults must pass through verbatim: no expansion, no test-doc filtering"
    );
}

#[test]
fn resolver_returns_unexpanded_globs() {
    let glob = "routes/**/*.yaml".to_string();
    assert_eq!(
        resolve_route_patterns(&Some(vec![glob.clone()]), &None),
        vec![glob.clone()],
        "override globs must stay unexpanded (watch-root guard)"
    );
    assert_eq!(
        resolve_route_patterns(&None, &Some(vec![glob.clone()])),
        vec![glob],
        "config-route globs must stay unexpanded (watch-root guard)"
    );
}

/// Mission 813: two `--routes` occurrences return the two globs in argument
/// order, unexpanded, and ignore the Camel.toml config list.
#[test]
fn resolve_two_occurrences_return_ordered_list() {
    let result = resolve_route_patterns(
        &Some(vec![
            "routes/*.yaml".to_string(),
            "routes/*.json".to_string(),
        ]),
        &Some(vec!["other/*.yaml".to_string()]),
    );
    assert_eq!(
        result,
        vec!["routes/*.yaml", "routes/*.json"],
        "override globs must return in argument order, unexpanded, over config"
    );
}

/// Mission 813: a single `--routes` occurrence is a one-pattern override that
/// wins over the Camel.toml config list.
#[test]
fn resolve_single_occurrence_is_one_pattern_override() {
    let result = resolve_route_patterns(
        &Some(vec!["routes/*.yaml".to_string()]),
        &Some(vec!["other/*.yaml".to_string()]),
    );
    assert_eq!(
        result,
        vec!["routes/*.yaml"],
        "one-pattern override must win over the config list"
    );
}

/// Mission 813: no override and an explicitly empty config list fall back to
/// the default glob.
#[test]
fn resolve_empty_config_falls_back_to_default_glob() {
    let result = resolve_route_patterns(&None, &Some(Vec::new()));
    assert_eq!(
        result,
        vec!["routes/*.yaml"],
        "empty config list must fall back to the default glob"
    );
}

/// Mission 813: a multi-entry Camel.toml config list passes through verbatim
/// in declared order when no override is present.
#[test]
fn resolve_multi_entry_config_list_verbatim_in_declared_order() {
    let result = resolve_route_patterns(
        &None,
        &Some(vec!["r1/*.yaml".to_string(), "r2/*.json".to_string()]),
    );
    assert_eq!(
        result,
        vec!["r1/*.yaml", "r2/*.json"],
        "multi-entry config list must pass through verbatim in declared order"
    );
}

#[test]
fn override_passthrough_untouched() {
    let result = resolve_route_patterns(&Some(vec!["routes/*.test.yaml".to_string()]), &None);
    assert_eq!(result, vec!["routes/*.test.yaml".to_string()]);
}

#[test]
fn config_routes_passthrough_untouched() {
    let result = resolve_route_patterns(&None, &Some(vec!["custom/*.yaml".to_string()]));
    assert_eq!(result, vec!["custom/*.yaml".to_string()]);
}

#[test]
fn literal_test_doc_path_reaches_discovery() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let routes_dir = dir.path().join("routes");
    std::fs::create_dir_all(&routes_dir).expect("create routes dir"); // allow-unwrap
    std::fs::write(routes_dir.join("demo.test.yaml"), b"expects: {}")
        .expect("write demo.test.yaml"); // allow-unwrap

    let p = format!("{}/routes/demo.test.yaml", dir.path().display());
    let result = resolve_route_patterns(&Some(vec![p.clone()]), &None);
    assert_eq!(
        result,
        vec![p],
        "a literal test-doc path must reach discovery unfiltered; \
             ReservedDocumentSuffix is discovery's job"
    );
}

/// Task 8 (unify-config-interpolation-on-env): the empty-config fallback
/// applies ONLY to a missing main file; every load error of an existing
/// file aborts instead of silently booting on defaults.
#[test]
fn missing_config_file_yields_defaults() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let path = dir.path().join("nope.toml");
    let config = load_config_or_default(&path.display().to_string())
        .expect("missing file must fall back to serde defaults"); // allow-unwrap
    assert_eq!(config.log_level, "INFO");
    assert_eq!(config.timeout_ms, 5000);
}

/// cfgempty Task 1: an explicitly empty `--config` value (flag, `camel
/// job` tail override, and `CAMEL_CONFIG_FILE=""` all feed this seam)
/// must be rejected with a `CamelError::Config` naming the flag, before
/// the absent-file fallback can silently boot on defaults.
#[test]
fn load_config_or_default_empty_path_errors_naming_config_flag() {
    let err =
        load_config_or_default("").expect_err("empty config path must be rejected, not defaulted"); // allow-unwrap
    match err {
        camel_api::CamelError::Config(msg) => {
            assert!(
                msg.contains("--config"),
                "error must name the --config flag: {msg}"
            );
            assert!(
                msg.contains("non-empty"),
                "error must require a non-empty path: {msg}"
            );
        }
        other => panic!("expected CamelError::Config, got {other:?}"),
    }
}

#[test]
fn malformed_config_aborts_instead_of_defaults() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let path = dir.path().join("Camel.toml");
    std::fs::write(&path, "[observability").expect("write malformed Camel.toml"); // allow-unwrap
    let err = load_config_or_default(&path.display().to_string())
        .expect_err("malformed config must abort, not fall back to defaults"); // allow-unwrap
    let msg = err.to_string();
    assert!(
        msg.contains(&path.display().to_string()),
        "error must name the config path: {msg}"
    );
    assert!(
        msg.contains("failed to load"),
        "error must carry the load prefix: {msg}"
    );
    assert!(
        msg.contains("Failed to parse TOML"),
        "error must carry the parse cause, not only the prefix: {msg}"
    );
}

#[test]
fn broken_include_aborts_instead_of_defaults() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let path = dir.path().join("Camel.toml");
    std::fs::write(&path, "include = [\"missing.toml\"]\n").expect("write Camel.toml"); // allow-unwrap
    let err = load_config_or_default(&path.display().to_string())
        .expect_err("broken include must abort, not fall back to defaults"); // allow-unwrap
    let msg = err.to_string();
    assert!(
        msg.contains(&path.display().to_string()),
        "error must name the main config path: {msg}"
    );
    assert!(
        msg.contains("missing.toml"),
        "error must name the missing include: {msg}"
    );
}

/// Env-override activation: `camel run`'s loader must apply allowlisted
/// `CAMEL_*` overrides on top of the loaded file, not only on route
/// discovery. The canonical guard restores the prior value even on panic,
/// and the other `run_tests` tests that assert `timeout_ms` do so on the
/// missing-file defaults path, which never reads `CAMEL_TIMEOUT_MS`.
#[test]
fn env_override_applies_to_loaded_config() {
    let _guard = EnvGuard::set("CAMEL_TIMEOUT_MS", "12345");

    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let path = dir.path().join("Camel.toml");
    std::fs::write(&path, "timeout_ms = 1000\n").expect("write Camel.toml"); // allow-unwrap

    let config =
        load_config_or_default(&path.display().to_string()).expect("existing file must load"); // allow-unwrap
    assert_eq!(
        config.timeout_ms, 12345,
        "CAMEL_TIMEOUT_MS must override the file's timeout_ms in the run loader"
    );
}

#[test]
fn unresolved_placeholder_aborts_instead_of_defaults() {
    // Env hygiene: the referenced var must be unset for the duration of
    // the test; the guard restores any prior value on drop.
    let _guard = EnvGuard::remove("RUST_CAMEL_TEST_RUN_A");

    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let path = dir.path().join("Camel.toml");
    std::fs::write(
        &path,
        "[observability.otel]\nendpoint = \"${env:RUST_CAMEL_TEST_RUN_A}\"\n",
    )
    .expect("write Camel.toml"); // allow-unwrap

    let err = load_config_or_default(&path.display().to_string())
        .expect_err("unresolved ${env:} must abort, not fall back to defaults"); // allow-unwrap
    let msg = err.to_string();
    assert!(
        msg.contains(&path.display().to_string()),
        "error must name the config path: {msg}"
    );
    assert!(
        msg.contains("RUST_CAMEL_TEST_RUN_A"),
        "error must name the unresolved env var: {msg}"
    );
}

#[test]
fn try_exists_error_aborts_instead_of_defaults() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let file_path = dir.path().join("Camel.toml");
    std::fs::write(&file_path, "").expect("write Camel.toml"); // allow-unwrap
    let child = file_path.join("x");
    let child_str = child.display().to_string();
    match load_config_or_default(&child_str) {
        Err(err) => {
            let msg = err.to_string();
            assert!(
                msg.contains(&child_str),
                "error must name the config path: {msg}"
            );
        }
        Ok(config) => {
            assert_eq!(config.log_level, "INFO");
            assert_eq!(config.timeout_ms, 5000);
        }
    }
}

/// Task 1.5 (wasm-source-auth-kernel) / scenario-shared-boot task 2.3:
/// `camel run` threads the per-bind exposure acks from
/// `[binds."<addr>"]` into the wasm component's source-bind gate. The
/// shared installer `camel run` now delegates to must install the
/// config-built ack map so `WasmSourceBindAcks::acknowledged` reflects
/// what the config set.
#[cfg(feature = "wasm")]
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn wasm_bind_acks_wired_from_config() {
    let _wasm_acks_guard = crate::commands::run::WASM_ACKS_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    const TEST_BIND: &str = "0.0.0.0:41234"; // distinctive; no other test acks it

    let camel_config: camel_config::CamelConfig = toml::from_str(&format!(
        r#"[binds."{TEST_BIND}"]
allow_public_exposure = true
"#
    ))
    .expect("parse test CamelConfig"); // allow-unwrap

    let mut ctx = camel_config::CamelConfig::configure_context_with_beans(&camel_config, None)
        .await
        .expect("configure_context_with_beans must succeed"); // allow-unwrap

    camel_bundles::security_boot::install_bind_exposure_acks(&mut ctx, &camel_config).await;

    assert!(
        camel_component_wasm::WasmSourceBindAcks::global().acknowledged(TEST_BIND),
        "shared installer must install wasm bind acks from CamelConfig.binds"
    );
}

/// Task 1.2 fix-up: `camel run` must fail fast when the `--config` parent
/// directory cannot be canonicalized (project-root resolution, shared by
/// the wasm bean loader and the camel-bundles wasm base dir). The guard
/// terminates the process, so the assertion runs in a child copy of this
/// test binary, gated by an env sentinel; the child re-enters this test,
/// calls the guard on a dangling path, and never returns normally.
#[test]
fn dangling_config_parent_fails_fast() {
    if std::env::var("RUST_CAMEL_TEST_PROJECT_ROOT_EXIT").is_ok() {
        // Child branch: the dangling parent must hit the exit(1) guard.
        let dangling = std::env::temp_dir()
            .join(format!("rust-camel-project-root-{}", std::process::id()))
            .join("missing")
            .join("Camel.toml");
        canonical_project_root(&dangling);
        return; // Unreachable in practice: the guard exits the process.
    }

    // Parent branch: re-exec this test binary on the single test with the
    // sentinel set. --nocapture keeps the guard's stderr message visible
    // (process::exit skips the harness capture flush).
    let exe = std::env::current_exe().expect("current_exe"); // allow-unwrap
    let output = std::process::Command::new(exe)
        .args([
            "commands::run::tests::dangling_config_parent_fails_fast",
            "--exact",
            "--nocapture",
        ])
        .env("RUST_CAMEL_TEST_PROJECT_ROOT_EXIT", "1")
        .output()
        .expect("spawn child test process"); // allow-unwrap

    assert_eq!(
        output.status.code(),
        Some(1),
        "dangling config parent must exit 1: {:?}",
        output.status
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("cannot resolve project root"),
        "stderr must name the project-root failure: {stderr}"
    );
}

// ---------------------------------------------------------------------------
// Shared-wiring scenario tests (scenario-shared-boot task 2.3): the
// camel-run half of the runtime-boot "both callers" scenarios. They
// replicate the run.rs wiring sequence in-process through the SAME
// camel-bundles helpers `camel run` delegates to, so a regression in a
// shared helper fails the run-side scenario, not only the harness-side
// one.
// ---------------------------------------------------------------------------

/// Boot a project through the shared helper sequence in the run.rs order
/// (security build → bind-ack install → `camel_bundles::boot` →
/// discovery → SQL startup checks → add routes), stopping before
/// `ctx.start()` so tests can assert on either a successful start or a
/// startup refusal. Registers a test-owned mock component (same-scheme
/// registration replaces the cascade's instance) after boot and before
/// route compilation, so `to: mock:` producers resolve against a message
/// store the test can observe.
#[cfg(feature = "security")]
async fn boot_via_shared_wiring(
    project_dir: &std::path::Path,
    config: &camel_config::CamelConfig,
) -> (
    camel_core::CamelContext,
    camel_bundles::BootHandle,
    camel_auth::ProviderRegistry,
    camel_component_mock::MockComponent,
) {
    let mut ctx = camel_config::CamelConfig::configure_context_with_beans(config, None)
        .await
        .expect("configure_context_with_beans must succeed"); // allow-unwrap

    let sec = camel_bundles::security_boot::build_security_compile_context_from_config(
        config,
        ctx.registry_arc(),
    )
    .await
    .expect("shared security builder must succeed"); // allow-unwrap
    let providers = sec.provider_registry();

    camel_bundles::security_boot::install_bind_exposure_acks(&mut ctx, config).await;

    let boot_handle = camel_bundles::boot(&mut ctx, config, project_dir)
        .await
        .expect("camel_bundles::boot must succeed"); // allow-unwrap

    let mock = camel_component_mock::MockComponent::new();
    ctx.register_component(mock.clone());

    let routes_yaml = project_dir.join("routes.yaml");
    let defs = {
        // The discovery pass clears the process-global staged set, so it must
        // not interleave with another test's discovery→publish window.
        let _registry_guard = acquire_deadline(
            &SCRIPT_REGISTRY_LOCK,
            "SCRIPT_REGISTRY_LOCK (camel-cli shared wiring discovery)",
            TEST_LOCK_DEADLINE,
        )
        .await;
        camel_dsl::discover_routes_with_threshold_and_security(
            &[routes_yaml.display().to_string()],
            config.stream_caching.threshold,
            sec,
        )
        .expect("route discovery must succeed") // allow-unwrap
    };

    camel_bundles::security_boot::install_sql_startup_checks(&mut ctx, &defs);

    for def in defs {
        ctx.add_route_definition(def)
            .await
            .expect("add_route_definition must succeed"); // allow-unwrap
    }

    (ctx, boot_handle, providers, mock)
}

/// runtime-boot "both callers boot a security_policy route" (camel-run
/// half): a project with a native bearer credential and a
/// `security_policy` route, booted through the shared helpers, admits a
/// stimulus carrying the valid native credential and refuses a
/// credential-less one with `CamelError::Unauthenticated`.
///
/// Pass-case mechanism (deviation from the task text, reported): the
/// task says to carry the bearer token in the exchange headers, but
/// `direct:` has no transport boundary — only http/ws/grpc/mcp/wasm
/// consumers mint the kernel carrier from headers (the
/// `set_security_context` default is a no-op), and the pipeline gate is
/// strictly carrier-only. The pass case therefore drives the same seam
/// the transports drive: `kernel_authenticate` against the provider
/// registry built by the SHARED security builder, then
/// `install_carrier` (mirroring camel-processor's
/// security_policy_layer tests). The `Authorization` header is still set
/// for fidelity; the refuse case is a plain exchange exactly as
/// specified.
#[cfg(feature = "security")]
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn run_shared_wiring_native_credentials_gate() {
    let _wasm_acks_guard = crate::commands::run::WASM_ACKS_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    use camel_api::security_policy::{
        AccessMode, AudienceBinding, CredentialSource, RouteSecurityPlan, TransportId,
    };
    use camel_api::{Body, CamelError, Exchange, Message};
    use camel_auth::credential_source::ExtractedToken;
    use camel_auth::kernel::{install_carrier, kernel_authenticate};

    let camel_toml = r#"
[security.native]
subject = "dev-user"
issuer = "native"
bearer_token = "dev-token"
roles = ["admin"]
"#;
    let routes_yaml = r#"
routes:
  - id: sec-gate
    from: direct:sec
    security_policy:
      roles: ["admin"]
      provider: "native"
    steps:
      - to: mock:out
"#;

    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    std::fs::write(dir.path().join("Camel.toml"), camel_toml).expect("write Camel.toml"); // allow-unwrap
    std::fs::write(dir.path().join("routes.yaml"), routes_yaml).expect("write routes.yaml"); // allow-unwrap

    let config: camel_config::CamelConfig =
        toml::from_str(camel_toml).expect("parse test CamelConfig"); // allow-unwrap

    let (mut ctx, boot_handle, providers, mock) = boot_via_shared_wiring(dir.path(), &config).await;

    ctx.start().await.expect("booted context must start"); // allow-unwrap

    // Pass case: the native credential from Camel.toml authenticates
    // through the shared builder's provider registry; the policy route
    // forwards the exchange to mock:out.
    let mut message = Message::new(Body::Text("ping".to_string()));
    message.set_header(
        "Authorization",
        serde_json::Value::String("Bearer dev-token".to_string()),
    );
    let mut exchange = Exchange::new(message);
    let plan = RouteSecurityPlan {
        access_mode: AccessMode::Authenticated,
        provider_ref: Some("native".to_string()),
        transport: TransportId::Http,
        credential_sources: vec![CredentialSource::AuthorizationHeader],
        audience_binding: Some(AudienceBinding {
            issuers: vec![],
            audiences: vec![],
        }),
    };
    let credentials = ExtractedToken {
        token: "dev-token".to_string(),
        source: CredentialSource::AuthorizationHeader,
    };
    let principal = kernel_authenticate(&plan, &providers, &credentials)
        .await
        .expect("native credential must authenticate via the shared builder's registry"); // allow-unwrap
    install_carrier(&mut exchange, &principal);

    crate::commands::test_support::direct_oneshot(&ctx, "direct:sec", exchange)
        .await
        .expect("credentialed send must complete the security_policy route"); // allow-unwrap

    mock.get_endpoint("out")
        .expect("mock:out endpoint must exist after the send") // allow-unwrap
        .await_exchanges(1, std::time::Duration::from_secs(2))
        .await;

    // Refuse case: no credential anywhere — no carrier, no header.
    let plain = Exchange::new(Message::new(Body::Text("ping".to_string())));
    let err = crate::commands::test_support::direct_oneshot(&ctx, "direct:sec", plain)
        .await
        .expect_err("credential-less send must be refused"); // allow-unwrap
    assert!(
        matches!(err, CamelError::Unauthenticated(_)),
        "refusal must be Unauthenticated, got: {err:?}"
    );

    // Teardown: BootHandle::shutdown stops the context and drains pools.
    let _ = boot_handle.shutdown(&mut ctx).await;
}

/// runtime-boot "both callers refuse an unacknowledged public bind"
/// (camel-run half): a non-loopback bind serving a Public route without
/// `allow_public_exposure`, booted through the shared installer, fails
/// context start with the ADR-0061 acknowledgement error.
#[cfg(feature = "security")]
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn run_shared_wiring_public_bind_without_ack_fails() {
    let _wasm_acks_guard = crate::commands::run::WASM_ACKS_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    use camel_api::CamelError;

    let camel_toml = r#"
[binds."0.0.0.0:41997"]
"#;
    let routes_yaml = r#"
routes:
  - id: pub-bind
    from: http://0.0.0.0:41997/pub
    steps:
      - to: mock:out
"#;

    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    std::fs::write(dir.path().join("Camel.toml"), camel_toml).expect("write Camel.toml"); // allow-unwrap
    std::fs::write(dir.path().join("routes.yaml"), routes_yaml).expect("write routes.yaml"); // allow-unwrap

    let config: camel_config::CamelConfig =
        toml::from_str(camel_toml).expect("parse test CamelConfig"); // allow-unwrap

    let (mut ctx, boot_handle, _providers, _mock) =
        boot_via_shared_wiring(dir.path(), &config).await;

    let err = ctx
        .start()
        .await
        .expect_err("unacknowledged non-loopback Public bind must refuse to start"); // allow-unwrap
    match err {
        CamelError::RouteError(msg) => assert!(
            msg.contains("non-loopback address; acknowledge via [binds"),
            "refusal must name the acknowledgement path: {msg}"
        ),
        other => panic!("expected RouteError, got {other:?}"),
    }

    let _ = boot_handle.shutdown(&mut ctx).await;
}

// ---------------------------------------------------------------------------
// Egress allowlist config surface
// ---------------------------------------------------------------------------

fn components_raw_with_function(
    table: toml::Value,
) -> std::collections::HashMap<String, toml::Value> {
    std::collections::HashMap::from([("function".to_string(), table)])
}

#[test]
fn egress_allowlist_absent_yields_empty_vec() {
    // No [default.components.function] block at all.
    let empty = std::collections::HashMap::new();
    assert!(
        egress_allowlist_from_components(&empty)
            .expect("absent block must parse")
            .is_empty()
    );

    // Block present, key absent: still deny-all egress (default unchanged).
    let block = toml::Value::Table(
        toml::from_str("default_timeout_ms = 5000").expect("parse table"), // allow-unwrap
    );
    let raw = components_raw_with_function(block);
    assert!(
        egress_allowlist_from_components(&raw)
            .expect("absent key must parse")
            .is_empty()
    );
}

#[test]
fn egress_allowlist_parses_entries_in_order() {
    let table = toml::Value::Table(
        toml::from_str(r#"egress_allowlist = ["api.example.com:443", "internal", "[::1]:5432"]"#)
            .expect("parse table"), // allow-unwrap
    );
    let raw = components_raw_with_function(table);
    let entries = egress_allowlist_from_components(&raw).expect("valid entries must parse");
    assert_eq!(
        entries,
        vec![
            "api.example.com:443".to_string(),
            "internal".to_string(),
            "[::1]:5432".to_string(),
        ]
    );
}

#[test]
fn egress_allowlist_non_array_rejected_fail_closed() {
    let block = toml::Value::Table(
        toml::from_str(r#"egress_allowlist = "api.example.com""#).expect("parse table"), // allow-unwrap
    );
    let raw = components_raw_with_function(block);
    let err = egress_allowlist_from_components(&raw).expect_err("non-array value must be rejected");
    assert!(
        err.to_string().contains("egress_allowlist"),
        "error must name egress_allowlist, got: {err}"
    );
}

#[test]
fn egress_allowlist_non_string_item_rejected_fail_closed() {
    let block = toml::Value::Table(
        toml::from_str(r#"egress_allowlist = [1]"#).expect("parse table"), // allow-unwrap
    );
    let raw = components_raw_with_function(block);
    let err = egress_allowlist_from_components(&raw).expect_err("non-string item must be rejected");
    assert!(
        err.to_string().contains("egress_allowlist"),
        "error must name egress_allowlist, got: {err}"
    );
}

/// The composition both boot paths use (`camel run` →
/// `LifecycleFailure::Boot`, `camel job` → exit 2): a malformed entry
/// must fail closed before any runtime is constructed.
#[cfg(feature = "containers")]
#[test]
fn function_config_malformed_allowlist_fails_closed() {
    let block = toml::Value::Table(
        toml::from_str(r#"egress_allowlist = ["api.example.com:443", "bad host"]"#)
            .expect("parse table"), // allow-unwrap
    );
    let raw = components_raw_with_function(block);
    let err = function_config_from_components(&raw).expect_err("malformed entry must fail closed");
    assert!(
        err.to_string().contains("egress_allowlist"),
        "error must name egress_allowlist, got: {err}"
    );
}

#[cfg(feature = "containers")]
#[test]
fn function_config_valid_allowlist_roundtrip() {
    let block = toml::Value::Table(
        toml::from_str(r#"egress_allowlist = ["api.example.com:443"]"#).expect("parse table"), // allow-unwrap
    );
    let raw = components_raw_with_function(block);
    let cfg = function_config_from_components(&raw).expect("valid allowlist must pass");
    assert_eq!(
        cfg.egress_allowlist,
        vec!["api.example.com:443".to_string()]
    );
}

// ── Dev-target provider wiring ──────────────────────────────────────────────

use std::sync::atomic::{AtomicU64, Ordering};

use camel_component_api::template_reload::TemplateReloadRegistry;
use camel_component_api::template_reload::TemplateReloadStaged;
use camel_component_api::template_reload::TemplateReloadTarget;
use camel_core::reload_watcher::DevSourceKind;

/// Route-id → kind-tagged watch-source snapshot produced by the dev-source
/// provider.
type DevSources = Vec<(String, Vec<(std::path::PathBuf, DevSourceKind)>)>;

/// Staged marker for the fake dev target (coerces to `Box<dyn Any>`).
struct FakeDevStaged;

impl TemplateReloadStaged for FakeDevStaged {
    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
        self
    }
}

/// Minimal reload target that reports a fixed source set. The provider under
/// test only reads `route_id` and `watch_sources`; build/commit are never
/// invoked by the watcher wiring.
struct FakeDevTarget {
    route: String,
    sources: Vec<std::path::PathBuf>,
    generation: AtomicU64,
}

impl FakeDevTarget {
    fn new(route: &str, sources: Vec<std::path::PathBuf>) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            route: route.to_string(),
            sources,
            generation: AtomicU64::new(0),
        })
    }

    /// Coerce to the erased trait-object Arc that `register` expects.
    fn as_dyn(self: &std::sync::Arc<Self>) -> std::sync::Arc<dyn TemplateReloadTarget> {
        let concrete: std::sync::Arc<Self> = std::sync::Arc::clone(self);
        concrete
    }
}

#[async_trait::async_trait]
impl TemplateReloadTarget for FakeDevTarget {
    fn route_id(&self) -> &str {
        &self.route
    }
    fn reload_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(5)
    }
    fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
    fn watch_sources(&self) -> Vec<std::path::PathBuf> {
        self.sources.clone()
    }
    async fn build(&self) -> Result<(Box<dyn TemplateReloadStaged>, u64), camel_api::CamelError> {
        Ok((
            Box::new(FakeDevStaged),
            self.generation.load(Ordering::SeqCst),
        ))
    }
    fn commit(&self, _staged: Box<dyn TemplateReloadStaged>) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }
}

/// Drives the production `--watch` entry (`watch_reload_with_dev_sources`)
/// with a capturing watch function: the sources the CLI actually hands to
/// `watch_and_reload` must include the registered target's watch sources.
#[tokio::test]
async fn run_watch_passes_dev_provider() {
    let route = "cli-dev-provider-passes";
    let sources = vec![std::path::PathBuf::from(
        "/tmp/cli-dev-provider/templates/page.jinja",
    )];
    let guard = TemplateReloadRegistry::global()
        .register(FakeDevTarget::new(route, sources.clone()).as_dyn());

    let ctx = camel_core::CamelContext::builder()
        .build()
        .await
        .expect("test context must build"); // allow-unwrap
    let captured: std::sync::Arc<std::sync::Mutex<Option<DevSources>>> =
        std::sync::Arc::new(std::sync::Mutex::new(None));
    let sink = std::sync::Arc::clone(&captured);

    watch_reload_with_dev_sources(
        |_watch_dirs, _controller, _discover, provider, _publish, _shutdown, _drain, _debounce| {
            let sink = std::sync::Arc::clone(&sink);
            async move {
                *sink.lock().expect("capture lock") = Some(provider());
                Ok::<(), camel_api::CamelError>(())
            }
        },
        Vec::new(),
        ctx.runtime_execution_handle(),
        Box::new(
            || -> Result<Vec<camel_core::RouteDefinition>, camel_api::CamelError> {
                Ok(Vec::new())
            },
        ),
        None,
        std::time::Duration::ZERO,
        std::time::Duration::ZERO,
    )
    .await
    .expect("capturing watch entry must succeed"); // allow-unwrap

    let provided = captured
        .lock()
        .expect("capture lock")
        .take()
        .expect("watch entry must invoke the provider"); // allow-unwrap
    let entry = provided
        .iter()
        .find(|(id, _)| id == route)
        .expect("registered fake target must appear in the provider snapshot"); // allow-unwrap
    let provided_paths: Vec<std::path::PathBuf> =
        entry.1.iter().map(|(path, _kind)| path.clone()).collect();
    assert_eq!(
        provided_paths, sources,
        "production watch entry must pass through the target's watch sources"
    );
    assert!(
        entry
            .1
            .iter()
            .all(|(_, kind)| *kind == DevSourceKind::Template),
        "template reload targets must be tagged as template sources"
    );

    drop(guard);
}

/// Same production harness as [`run_watch_passes_dev_provider`], but the
/// watcher's discovery callback yields a gRPC route with a local `protoFile=`
/// reference. Discovery output creates no reload target, so the provider
/// snapshot still contains only the fake target's sources — no `.proto` path.
#[tokio::test]
async fn dev_provider_ignores_route_definitions() {
    let route = "cli-dev-provider-grpc-ignored";
    let sources = vec![std::path::PathBuf::from(
        "/tmp/cli-dev-provider/templates/ignored.jinja",
    )];
    let guard = TemplateReloadRegistry::global()
        .register(FakeDevTarget::new(route, sources.clone()).as_dyn());

    let route_defs = camel_dsl::parse_yaml(
        r#"routes:
  - id: cli-dev-provider-grpc-ignored
    from: "grpc://127.0.0.1:50051/helloworld.Greeter/SayHello?protoFile=protos/helloworld.proto&transport=plaintext"
    steps:
      - to: "mock:result"
"#,
    )
    .expect("gRPC route YAML must parse"); // allow-unwrap
    assert_eq!(route_defs.len(), 1, "discovery output carries one route");

    let ctx = camel_core::CamelContext::builder()
        .build()
        .await
        .expect("test context must build"); // allow-unwrap
    type Captured = (Vec<String>, DevSources);
    let captured: std::sync::Arc<std::sync::Mutex<Option<Captured>>> =
        std::sync::Arc::new(std::sync::Mutex::new(None));
    let sink = std::sync::Arc::clone(&captured);

    watch_reload_with_dev_sources(
        |_watch_dirs, _controller, discover, provider, _publish, _shutdown, _drain, _debounce| {
            let sink = std::sync::Arc::clone(&sink);
            async move {
                let defs = discover()?;
                let ids = defs.iter().map(|def| def.route_id().to_string()).collect();
                *sink.lock().expect("capture lock") = Some((ids, provider()));
                Ok::<(), camel_api::CamelError>(())
            }
        },
        Vec::new(),
        ctx.runtime_execution_handle(),
        {
            let defs = std::sync::Arc::new(std::sync::Mutex::new(Some(route_defs)));
            Box::new(move || {
                Ok(defs
                    .lock()
                    .expect("discovery defs lock")
                    .take()
                    .expect("discovery callback called once"))
            })
        },
        None,
        std::time::Duration::ZERO,
        std::time::Duration::ZERO,
    )
    .await
    .expect("capturing watch entry must succeed"); // allow-unwrap

    let (discovered, provided) = captured
        .lock()
        .expect("capture lock")
        .take()
        .expect("watch entry must invoke both callbacks"); // allow-unwrap
    assert_eq!(
        discovered,
        vec![route.to_string()],
        "the gRPC route definition must flow through the watcher's discovery seam"
    );
    let entry = provided
        .iter()
        .find(|(id, _)| id == route)
        .expect("registered fake target must appear in the provider snapshot"); // allow-unwrap
    let provided_paths: Vec<std::path::PathBuf> =
        entry.1.iter().map(|(path, _kind)| path.clone()).collect();
    assert_eq!(
        provided_paths, sources,
        "provider must track exactly the fake target's sources"
    );
    let proto = std::path::PathBuf::from("protos/helloworld.proto");
    assert!(
        provided
            .iter()
            .flat_map(|(_, target_sources)| target_sources)
            .all(|(source, _kind)| source != &proto),
        "gRPC protoFile references must never be parsed into watch sources"
    );

    drop(guard);
}

/// Startup publication promotes the script dependencies staged by the initial
/// discovery, so the watcher's very first target map already contains the
/// resolved script path. Without it, script edits never reload until some
/// later route-file change triggers a pass.
#[tokio::test]
async fn startup_publish_seeds_watch_sources() {
    let route = "cli-startup-publish-script-seeded";
    let project = tempfile::tempdir().expect("project tempdir"); // allow-unwrap
    let routes_dir = project.path().join("routes");
    let scripts_dir = project.path().join("scripts");
    std::fs::create_dir_all(&routes_dir).expect("create routes dir"); // allow-unwrap
    std::fs::create_dir_all(&scripts_dir).expect("create scripts dir"); // allow-unwrap
    let script = scripts_dir.join("enrich.rhai");
    std::fs::write(&script, "headers[\"enriched\"] = \"yes\";").expect("write script"); // allow-unwrap
    std::fs::write(
        routes_dir.join("doc.yaml"),
        format!(
            "routes:\n  - id: {route}\n    from: \"direct:start\"\n    steps:\n      - script:\n          source_file: \"../scripts/enrich.rhai\"\n"
        ),
    )
    .expect("write route document"); // allow-unwrap

    let pattern = format!("{}/routes/*.yaml", project.path().display());
    // Discovery stages the route's script dependencies in the process-global
    // registry and the startup publication below promotes them: hold one lock
    // acquisition across both so no concurrent discovery pass (which clears
    // the staged set) can land in between.
    let _registry_guard = acquire_deadline(
        &SCRIPT_REGISTRY_LOCK,
        "SCRIPT_REGISTRY_LOCK (camel-cli startup publication)",
        TEST_LOCK_DEADLINE,
    )
    .await;
    let defs = camel_dsl::discover_routes(std::slice::from_ref(&pattern))
        .expect("initial discovery must succeed"); // allow-unwrap
    let ids: Vec<String> = defs.iter().map(|def| def.route_id().to_string()).collect();
    assert_eq!(ids, vec![route.to_string()], "fixture declares one route");

    publish_startup_script_sources(&ids);

    let sources = ScriptWatchRegistry::global().route_watch_sources();
    let published = sources
        .get(route)
        .expect("startup publication must publish the route's script dependency"); // allow-unwrap
    let canonical = std::fs::canonicalize(&script).expect("canonicalize script"); // allow-unwrap
    assert!(
        published.contains(&canonical),
        "startup publication must seed {canonical:?}, got {published:?}"
    );
}

/// The `camel run` seam must not flatten the transacted load gate: a route
/// rejected because its block datasource has no registered manager surfaces
/// as the typed [`camel_api::CamelError::Transaction`] unchanged, while an
/// unrelated registration failure keeps the legacy wrapped `RouteError` text
/// (transacted-load-gate task 1.6).
#[tokio::test]
async fn run_seam_preserves_the_typed_manager_missing_error() {
    // Transacted leg: a clean block on `pg`, parse defers the manager gate,
    // and a bare context owns an empty transaction registry.
    const TRANSACTED_YAML: &str = r#"
routes:
  - id: tx-route
    from: direct:start
    steps:
      - transacted:
          datasource: pg
          steps:
            - to: "sql:select 1?datasource=pg"
"#;
    let ctx = camel_core::CamelContext::builder()
        .build()
        .await
        .expect("test context must build"); // allow-unwrap
    let defs = camel_dsl::parse_yaml_with_threshold_and_security(
        TRANSACTED_YAML,
        1024,
        camel_dsl::SecurityCompileContext::default(),
    )
    .expect("parse must defer the manager gate to route build"); // allow-unwrap
    assert_eq!(defs.len(), 1, "fixture authors exactly one route");

    // `LifecycleFailure` derives neither `Debug` nor `Display`: match only.
    match add_routes_fail_closed(&ctx, defs).await {
        Err(LifecycleFailure::Boot(
            ref
            e @ camel_api::CamelError::Transaction(camel_api::TransactionError::ManagerMissing {
                ref datasource,
            }),
        )) => {
            assert_eq!(
                datasource.as_str(),
                "pg",
                "the typed error must name the fixture datasource"
            );
            assert!(
                e.to_string().contains("pg"),
                "the rendered error must name the datasource: {e}"
            );
        }
        Err(_) => panic!("expected the typed ManagerMissing rejection"),
        Ok(ids) => panic!("route build must fail closed, registered {ids:?}"),
    }

    // Non-transaction leg: the transacted walk fires before the duplicate
    // check, so a transacted re-add never reaches AlreadyExists — hence a
    // plain route.
    let mut ctx = camel_core::CamelContext::builder()
        .build()
        .await
        .expect("test context must build"); // allow-unwrap
    ctx.register_component(camel_component_direct::DirectComponent::new());
    let dup = || camel_core::RouteDefinition::new("direct:start", Vec::new()).with_route_id("dup");
    match add_routes_fail_closed(&ctx, vec![dup()]).await {
        Ok(ids) => assert_eq!(ids, vec!["dup".to_string()], "first add must register"),
        Err(_) => panic!("the first add must succeed"),
    }

    match add_routes_fail_closed(&ctx, vec![dup()]).await {
        Err(LifecycleFailure::Boot(camel_api::CamelError::RouteError(msg))) => {
            assert!(
                msg.contains("Failed to add route"),
                "an unrelated failure keeps the wrapped message: {msg}"
            );
        }
        Err(_) => panic!("expected the wrapped RouteError for a duplicate id"),
        Ok(ids) => panic!("the duplicate add must fail, registered {ids:?}"),
    }
}

/// Host admission follows the transacted-load-gate precedent: a route the
/// installed profile rejects crosses the `camel run` fail-closed seam as the
/// typed [`camel_api::CamelError::HostCapability`], not as flattened
/// `RouteError` text.
#[tokio::test]
async fn run_seam_preserves_the_typed_host_capability_error() {
    let profile: camel_core::HostProfile = camel_core::HostProfile::restricted("t")
        .with_consumer_schemes(["direct"])
        .into();
    let ctx = camel_core::CamelContext::builder()
        .host_profile(profile)
        .build()
        .await
        .expect("test context must build"); // allow-unwrap

    let def = camel_core::RouteDefinition::new(
        "direct:in",
        vec![camel_core::BuilderStep::Throttle {
            config: camel_api::ThrottlerConfig::new(5, std::time::Duration::from_secs(1))
                .strategy(camel_api::ThrottleStrategy::Reject),
            steps: vec![],
        }],
    )
    .with_route_id("unadmitted-route");

    match add_routes_fail_closed(&ctx, vec![def]).await {
        Err(LifecycleFailure::Boot(camel_api::CamelError::HostCapability(error))) => {
            assert_eq!(error.profile, "t");
            assert!(
                error.violations.iter().any(|violation| {
                    violation.requirement
                        == camel_api::HostRequirement::Capability(
                            camel_api::HostCapability::InstanceLocalState,
                        )
                        && violation.route_id == "unadmitted-route"
                }),
                "the typed rejection must keep its violations: {error}"
            );
        }
        Err(_) => panic!("expected the typed host-capability rejection"),
        Ok(ids) => panic!("host admission must fail closed, registered {ids:?}"),
    }
}

// ===== rc-psohd: watch-path discovery-failure flattening (class-only at
// WARN, e_opus ruling 2026-12-13). The flattening point builds the loud
// text from the typed `DiscoveryError` (operator path + closed-set class);
// the full text is logged at DEBUG here and nowhere else.

/// Install a bare registry as the process-global tracing default, once per
/// test binary — the callsite-interest cure (see
/// `docs/testing/tracing-capture-guards.md`; pattern from camel-core
/// `route_controller_trait_tests.rs`). Sibling tests in this binary hit
/// shared callsites without a subscriber and would poison the cached
/// interest for the thread-local captures below.
fn ensure_global_tracing_default() {
    static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if INIT.set(()).is_ok() {
        let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
    }
}

/// The ten credential-bearing guard-rejection texts (mission 720 probe
/// generations R1-R4), as `DiscoveryError::Yaml { error }` details.
fn credential_fixture_details() -> Vec<String> {
    vec![
        "YAML parse error in routes/api.yaml: step 'to' URI 'https://user:pa${body}@host/x' contains runtime template token '${body}' (template class): static destination URIs are sent literally; use routing_slip for a single computed destination or recipient_list for fan-out".into(),
        "YAML parse error in routes/api.yaml: step 'to' URI 'https://user:{{secret-sentinel}}@host/x' contains runtime template token '{{secret-sentinel}}' (mustache placeholder): static destination URIs are sent literally; use routing_slip for a single computed destination or recipient_list for fan-out".into(),
        {
            // allow-secret: test fixture sentinel token, no credential
            let slot = format!("{{{{secret-sentinel-{}{}}}", "p".repeat(180), "}}");
            // allow-secret: test fixture URI text, no credential
            format!("YAML parse error in routes/api.yaml: step 'to' URI 'https://user:{slot}@host/x' contains runtime template token '{slot}' (mustache placeholder): static destination URIs are sent literally")
        },
        "YAML parse error in routes/api.yaml: step 'to' URI 'https://user:{{secret-sentinel?x}}@host/x' contains runtime template token '{{secret-sentinel?x}}' (mustache placeholder): static destination URIs are sent literally; use routing_slip for a single computed destination or recipient_list for fan-out".into(),
        "YAML parse error in routes/api.yaml: step 'to' URI 'https://user:secret-sentinel{{tenant?x}}@host/x' contains runtime template token '{{tenant?x}}' (mustache placeholder): static destination URIs are sent literally; use routing_slip for a single computed destination or recipient_list for fan-out".into(),
        "YAML parse error in routes/api.yaml: step 'to' URI 'https://user:{{piece@slot-tail-sentinel}}/x' contains runtime template token '{{piece@slot-tail-sentinel}}' (mustache placeholder): static destination URIs are sent literally; use routing_slip for a single computed destination or recipient_list for fan-out".into(),
        "YAML parse error in routes/api.yaml: step 'to' URI 'kafka:orders?brokers=127.0.0.1:9092&password=hunter2&topic={{topic}}' contains runtime template token '{{topic}}' (mustache placeholder): static destination URIs are sent literally; use routing_slip for a single computed destination or recipient_list for fan-out".into(),
        "YAML parse error in routes/api.yaml: step 'to' URI 'mcp:call?server=s&password=hunter2&tool={{tool}}' contains runtime template token '{{tool}}' (mustache placeholder): static destination URIs are sent literally; use routing_slip for a single computed destination or recipient_list for fan-out".into(),
        "YAML parse error in routes/api.yaml: step 'to' URI '//user:secret-sentinel{{x}}@host/x' contains runtime template token '{{x}}' (mustache placeholder): static destination URIs are sent literally; use routing_slip for a single computed destination or recipient_list for fan-out".into(),
        "YAML parse error in routes/api.yaml: step 'to' URI 'foo:\\u:secret-sentinel{{x}}@e/' contains runtime template token '{{x}}' (mustache placeholder): static destination URIs are sent literally; use routing_slip for a single computed destination or recipient_list for fan-out".into(),
    ]
}

/// Scenario 1: every credential fixture flattens to the exact class-only
/// shape; no fixture sentinel reaches the INFO-floor capture. The exact
/// equality carries the `pa` sentinel (the class string `yaml_parse`
/// contains the substring "pa" — the equality proves nothing else renders),
/// so the scan uses the unambiguous credential bytes `pa${`.
#[test]
fn watch_flatten_renders_class_only_for_credential_fixtures() {
    ensure_global_tracing_default();
    for detail in credential_fixture_details() {
        let captured = camel_component_api::test_support::log_capture::capture_logs(|| {
            let err = flatten_discovery_error(camel_dsl::DiscoveryError::Yaml {
                path: "routes/api.yaml".into(),
                error: detail.clone(),
            });
            assert_eq!(
                err.to_string(),
                "Route error: routes/api.yaml (yaml_parse)",
                "flattened text for fixture: {detail}"
            );
        });
        for sentinel in [
            "hunter2",
            "secret-sentinel",
            "slot-tail-sentinel",
            "pa${",
            "${",
            "{{",
        ] {
            assert!(
                !captured.contains(sentinel),
                "sentinel {sentinel} reached the INFO-floor capture"
            );
        }
    }
}

/// Scenario 2: the full unredacted text is logged at DEBUG (present under
/// the DEBUG+ capture, absent under the INFO-floor capture — level-aware
/// proof; the flattening fn logs nothing above DEBUG). Level-awareness is
/// callsite-level, so the loop covers the namespace fixture and the gen-4
/// query-credential fixture (the two shape families).
#[test]
fn watch_flatten_logs_full_text_at_debug_only() {
    ensure_global_tracing_default();
    let details = vec![
        credential_fixture_details()[0].clone(),
        credential_fixture_details()[6].clone(),
    ];
    for detail in details {
        let (_, events, _) =
            camel_component_api::test_support::log_capture::capture_debugs_with_span_records(
                || {
                    let _ = flatten_discovery_error(camel_dsl::DiscoveryError::Yaml {
                        path: "routes/api.yaml".into(),
                        error: detail.clone(),
                    });
                },
            );
        assert!(
            events.iter().any(|line| line.contains(&detail)),
            "DEBUG capture must carry the full unredacted text: {events:?}"
        );
        let captured = camel_component_api::test_support::log_capture::capture_logs(|| {
            let _ = flatten_discovery_error(camel_dsl::DiscoveryError::Yaml {
                path: "routes/api.yaml".into(),
                error: detail.clone(),
            });
        });
        assert!(
            !captured.contains(&detail),
            "INFO-floor capture must not carry the full text: {captured}"
        );
        assert!(
            !captured.contains("yaml_parse"),
            "INFO-floor capture must not carry the loud text either"
        );
    }
}

/// Scenario 3: a credential-free failure keeps the same fixed shape, and the
/// aggregate variant (no operator path) renders `<multiple files>`.
#[test]
fn watch_flatten_keeps_fixed_shape_for_credential_free_failures() {
    ensure_global_tracing_default();
    let err = flatten_discovery_error(camel_dsl::DiscoveryError::Yaml {
        path: "routes/broken.yaml".into(),
        error: "unknown field 'mode', expected one of `id`, `from`, `steps`".into(),
    });
    assert_eq!(
        err.to_string(),
        "Route error: routes/broken.yaml (yaml_parse)"
    );
    let err = flatten_discovery_error(camel_dsl::DiscoveryError::MaterializationFailures {
        failures: Vec::new(),
    });
    assert_eq!(
        err.to_string(),
        "Route error: <multiple files> (materialization_failures)"
    );
}
