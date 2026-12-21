//! Unit tests for the `camel job` shared subprocess harness, phase-1
//! tail capture, exit-code / report / shutdown-budget / store-plan
//! contracts, and the duplicate-dirs regression, split out of `mod.rs`
//! for file-size hygiene. Behavior and test names are unchanged.

use super::{JobArgs, jobs_roots, resolve_job_path, run_job};

// ---- jobargs Task 3.1 harness -------------------------------------------
//
// The declared-argument tests act through the real
// `camel job` execution (boot, send, report) because the contract under
// test spans argv parsing, pre-boot validation, and the send path. The
// subprocess boundary is also the only way to observe stderr (the
// pre-boot diagnostics). Run with `cargo test -p camel-cli --lib
// commands::job` (covers the sibling test modules); the `camel` binary
// must be built first (`cargo build -p camel-cli`).

/// Locate the built `camel` binary. `CARGO_BIN_EXE_camel` is NOT set
/// for unit tests (Cargo only sets it for integration-test targets),
/// so fall back to the package target dir, probing the dev profile
/// first and the release profile second.
///
/// The harness probes `target/debug/camel`; a plain `cargo test --lib`
/// does not rebuild the binary, so build first (`cargo build -p
/// camel-cli`) or run with the binary already built.
pub(super) fn job_test_binary() -> std::path::PathBuf {
    if let Some(path) = std::env::var_os("CARGO_BIN_EXE_camel") {
        return std::path::PathBuf::from(path);
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target")
        });
    let dev = target.join("debug").join("camel");
    if dev.exists() {
        return dev;
    }
    let release = target.join("release").join("camel");
    assert!(
        release.exists(),
        "camel binary not built: run `cargo build -p camel-cli` (probed {} and {})",
        dev.display(),
        release.display()
    );
    release
}

/// Run `camel job` in `dir` to completion and return
/// `(exit_code, stdout, stderr)`. Blocks until the child exits; the
/// job fixtures use short one-shot runs. The ergonomic no-env default
/// over [`run_camel_job_env`].
pub(super) fn run_camel_job(dir: &std::path::Path, args: &[&str]) -> (i32, String, String) {
    run_camel_job_env(dir, args, &[])
}

/// The fixture config: logs off so stderr carries only diagnostics the
/// tests assert on.
pub(super) fn write_job_fixture_config(dir: &std::path::Path) {
    std::fs::write(
        dir.join("Camel.toml"),
        r#"[default]
routes = ["routes/*.yaml"]
log_level = "off"
watch = false
"#,
    )
    .expect("write Camel.toml");
}

/// A direct: tap route with no steps: the reply echoes the input
/// exchange (body and headers survive the empty pipeline), so
/// `capture-reply` reports what the send actually carried.
pub(super) fn write_tap_route(dir: &std::path::Path) {
    std::fs::create_dir(dir.join("routes")).expect("mkdir routes");
    std::fs::write(
        dir.join("routes/job-route.yaml"),
        r#"routes:
  - id: "job-tap"
    from: "direct:tap"
"#,
    )
    .expect("write route");
}

/// Parse the JSON report written to `path`.
pub(super) fn read_report(path: &std::path::Path) -> serde_json::Value {
    let text = std::fs::read_to_string(path).expect("report file exists");
    serde_json::from_str(text.trim()).expect("report is JSON")
}

/// Read `name` under `dir`, retrying until it exists (up to 2 s) —
/// the process has already exited, so the retry only smooths FS
/// visibility, not progress (same shape as the integration-fixture
/// `read_eventually`).
pub(super) fn read_file_eventually(dir: &std::path::Path, name: &str) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
            return text;
        }
        if std::time::Instant::now() >= deadline {
            panic!("{name} missing under {} after 2 s", dir.display());
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// Run `camel job` in `dir` with extra environment entries set on the
/// child and return `(exit_code, stdout, stderr)`. The single spawn
/// path — [`run_camel_job`] delegates here with no extra environment
/// (e.g. `CAMEL_JOB_SIGNAL_MARKER` opt-in).
pub(super) fn run_camel_job_env(
    dir: &std::path::Path,
    args: &[&str],
    env: &[(std::ffi::OsString, std::ffi::OsString)],
) -> (i32, String, String) {
    let mut full: Vec<&str> = vec!["job"];
    full.extend(args.iter().copied());
    let output = std::process::Command::new(job_test_binary())
        .args(full)
        .envs(env.iter().cloned())
        .current_dir(dir)
        .output()
        .expect("spawn camel binary");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Write one job document under the default `[jobs]` root
/// (`jobs/<name>.job.yaml`): bare-name resolution probes exactly this
/// spelling through the default config (no `[jobs]` table). The
/// jobargs fixtures use explicit paths, so this writer is new.
pub(super) fn write_jobs_root_document(dir: &std::path::Path, name: &str, document: &str) {
    let jobs = dir.join("jobs");
    std::fs::create_dir_all(&jobs).expect("mkdir jobs");
    std::fs::write(jobs.join(format!("{name}.job.yaml")), document).expect("write job doc");
}

// ---- jobflags Task 1.2: phase-1 tail capture -----------------------------
//
// The phase-1 argv contract: tokens after the document reference land
// raw in the `dynamic` tail (which starts at the FIRST unknown token),
// so a later phase can re-parse the tail once the document's declared
// flags are known. The tests pin the probed clap 4.x semantics against
// the REAL parse surface — the top-level dispatch with its `job`
// subcommand, not a bare `JobArgs` parse (the flag-before-document
// unknown-argument error and the tail-free bare/doc-only shapes only
// exist under subcommand dispatch). The real `Cli` is private to the
// binary crate and unreachable from lib unit tests, so the harness
// mirrors main.rs's dispatch shape exactly (`Commands::Job(JobArgs)`
// at the same nesting depth; house precedent: the `TestCli` harnesses
// in `commands::journal` and `commands::plugin`).

use clap::{Parser, Subcommand};

use super::{tail_config_override, tail_has_help};

/// Test-local mirror of main.rs's `Cli`: one subcommand slot holding
/// the real `JobArgs` under the real `job` variant shape.
#[derive(Parser, Debug)]
struct TestCli {
    #[command(subcommand)]
    command: TestCommands,
}

/// Test-local mirror of main.rs's `Commands` job variant.
#[derive(Subcommand, Debug)]
enum TestCommands {
    Job(JobArgs),
}

/// Destructure the mirror's job invocation: the only variant the
/// phase-1 contract speaks about.
fn job_of(cli: TestCli) -> JobArgs {
    match cli.command {
        TestCommands::Job(args) => args,
    }
}

/// Build the `&[OsString]` tail the pre-scans take from a `&[&str]`
/// literal (the tests never exercise non-UTF-8 tails; the pre-scans
/// skip those by contract).
fn tail(tokens: &[&str]) -> Vec<std::ffi::OsString> {
    tokens
        .iter()
        .map(|token| std::ffi::OsStr::new(token).to_os_string())
        .collect()
}

/// Static flags after the document reference parse STATICALLY (native
/// back-compat): `--config`, `--report`, and `--help` keep
/// their meaning and the raw tail stays empty.
#[test]
fn phase1_static_flags_after_path_parse_statically() {
    let cli = TestCli::try_parse_from([
        "camel",
        "job",
        "doc.job.yaml",
        "--config",
        "c.toml",
        "--report",
        "r.json",
        "--help",
    ])
    .expect("expected parse success");
    let args = job_of(cli);
    assert_eq!(args.config, "c.toml");
    assert_eq!(args.report.as_deref(), Some(std::path::Path::new("r.json")));
    assert!(args.help);
    assert!(
        args.dynamic.is_empty(),
        "static flags must leave the tail empty; got {:?}",
        args.dynamic
    );
}

/// Unknown flags after the document reference open the raw tail: from
/// the FIRST unknown token on, everything (later static flags
/// included) is captured raw for the tail re-parse.
#[test]
fn phase1_flags_after_path_land_in_dynamic_tail() {
    let cli = TestCli::try_parse_from([
        "camel",
        "job",
        "doc.job.yaml",
        "--name",
        "world",
        "--name=flat",
    ])
    .expect("expected parse success");
    let args = job_of(cli);
    assert_eq!(
        args.document.as_deref(),
        Some(std::path::Path::new("doc.job.yaml"))
    );
    let dynamic: Vec<String> = args
        .dynamic
        .iter()
        .map(|token| token.to_string_lossy().into_owned())
        .collect();
    assert_eq!(dynamic, ["--name", "world", "--name=flat"]);
}

/// The tail starts at the FIRST unknown token: static flags before it
/// still parse statically, while the first unknown token and everything
/// after it is part of the raw tail.
#[test]
fn phase1_tail_starts_at_first_unknown_token() {
    let cli = TestCli::try_parse_from([
        "camel",
        "job",
        "doc.job.yaml",
        "--report",
        "r.json",
        "--name",
        "w",
    ])
    .expect("expected parse success");
    let args = job_of(cli);
    assert_eq!(args.report.as_deref(), Some(std::path::Path::new("r.json")));
    let dynamic: Vec<String> = args
        .dynamic
        .iter()
        .map(|token| token.to_string_lossy().into_owned())
        .collect();
    assert_eq!(dynamic, ["--name", "w"]);
}

/// A flag BEFORE the document reference is a phase-1
/// unknown-argument error (owner decision: path first, flags after —
/// the natural clap shape).
#[test]
fn phase1_flag_before_document_is_unknown_argument() {
    let err = TestCli::try_parse_from(["camel", "job", "--name", "world", "doc.job.yaml"])
        .expect_err("flag before the document must be an unknown-argument error");
    assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument);
}

/// Flagless invocation shapes are unchanged: bare `camel job` and the
/// document-only form both parse with an empty tail.
#[test]
fn phase1_bare_and_doc_only_unchanged() {
    let cli = TestCli::try_parse_from(["camel", "job"]).expect("expected parse success");
    let args = job_of(cli);
    assert!(args.document.is_none());
    assert!(
        args.dynamic.is_empty(),
        "bare invocation must have no tail; got {:?}",
        args.dynamic
    );

    let cli =
        TestCli::try_parse_from(["camel", "job", "doc.job.yaml"]).expect("expected parse success");
    let args = job_of(cli);
    assert!(
        args.dynamic.is_empty(),
        "document-only invocation must have no tail; got {:?}",
        args.dynamic
    );
}

/// The tail `--config` pre-scan returns the LAST match, in either
/// spelling (`--config X` and `--config=X`); a tail without config
/// tokens yields `None`.
#[test]
fn tail_config_override_last_wins() {
    let both = tail_config_override(&tail(&[
        "--name",
        "w",
        "--config",
        "b.toml",
        "--config=a.toml",
    ]));
    assert_eq!(both.as_deref(), Some("a.toml"));
    assert_eq!(tail_config_override(&tail(&["--name", "w"])), None);
}

/// The tail help pre-scan matches exact tokens only: `--help` and
/// `-h` count, a near-miss dynamic flag (`--helpp`) does not.
#[test]
fn tail_has_help_exact_token() {
    assert!(tail_has_help(&tail(&["--name", "x", "--help"])));
    assert!(!tail_has_help(&tail(&["--name", "--helpp"])));
    assert!(tail_has_help(&tail(&["-h"])));
}

#[cfg(test)]
#[path = "batch_drain_tests.rs"]
mod batch_drain_tests;

mod exit_code_tests {
    use crate::commands::job::{JobReport, exit_code_for};

    /// An `Interrupted` report maps to exit code 2 (apparatus class,
    /// same as load/boot/timeout/shutdown errors).
    #[test]
    fn job_exit_code_interrupted() {
        let report = JobReport {
            document: "doc".to_string(),
            mode: "one-shot".to_string(),
            outcome: "Interrupted",
            terminated_early: false,
            duration_ms: 1,
            reply: None,
            error: Some("interrupted by signal (SIGINT/SIGTERM)".to_string()),
            shutdown_error: None,
        };
        assert_eq!(exit_code_for(report.outcome), 2);
    }
}

mod report_tests {
    use crate::commands::job::{
        JobReport, MIN_SHUTDOWN_BUDGET, exit_code_for, record_shutdown_failure,
    };

    /// An `Interrupted` report with a shutdown detail serializes both:
    /// `outcome` stays `Interrupted` and `shutdown_error` is present.
    #[test]
    fn job_report_interrupted_serializes() {
        let report = JobReport {
            document: "doc".to_string(),
            mode: "one-shot".to_string(),
            outcome: "Interrupted",
            terminated_early: false,
            duration_ms: 1,
            reply: None,
            error: Some("interrupted by signal (SIGINT/SIGTERM)".to_string()),
            shutdown_error: Some("shutdown failure: x".to_string()),
        };
        let json = serde_json::to_value(&report).expect("report must serialize");
        assert_eq!(
            json["outcome"],
            serde_json::json!("Interrupted"),
            "outcome must stay Interrupted: {json}"
        );
        assert!(
            json["shutdown_error"].is_string(),
            "shutdown detail must serialize: {json}"
        );
    }

    /// A shutdown failure after an interruption finalizes without
    /// replacing the verdict: `shutdown_error` is recorded for a
    /// non-zero budget, the outcome stays `Interrupted`, and the exit
    /// code is 2.
    #[test]
    fn job_interrupted_shutdown_failure_preserves_verdict() {
        let mut report = JobReport {
            document: "doc".to_string(),
            mode: "one-shot".to_string(),
            outcome: "Interrupted",
            terminated_early: false,
            duration_ms: 1,
            reply: None,
            error: Some("interrupted by signal (SIGINT/SIGTERM)".to_string()),
            shutdown_error: None,
        };
        record_shutdown_failure(
            &mut report,
            "shutdown failure: x".to_string(),
            MIN_SHUTDOWN_BUDGET,
        );
        assert_eq!(report.outcome, "Interrupted");
        assert_eq!(
            report.shutdown_error.as_deref(),
            Some("shutdown failure: x"),
            "non-zero-budget teardown detail must be recorded"
        );
        assert_eq!(exit_code_for(report.outcome), 2);
    }

    /// A shutdown failure after a recorded verdict serializes alongside
    /// the verdict error: `error` keeps the pipeline/timeout detail and
    /// `shutdown_error` carries the teardown detail.
    #[test]
    fn shutdown_error_serializes_alongside_error() {
        let report = JobReport {
            document: "doc".to_string(),
            mode: "one-shot".to_string(),
            outcome: "Failed",
            terminated_early: false,
            duration_ms: 1,
            reply: None,
            error: Some("pipeline failed".to_string()),
            shutdown_error: Some("shutdown failure: x".to_string()),
        };
        let json = serde_json::to_string(&report).expect("report must serialize");
        assert!(
            json.contains("pipeline failed"),
            "verdict error must serialize: {json}"
        );
        assert!(
            json.contains("shutdown failure: x"),
            "shutdown detail must serialize: {json}"
        );
    }

    /// Without a shutdown failure the `shutdown_error` key is omitted
    /// from the JSON report.
    #[test]
    fn shutdown_error_omitted_when_absent() {
        let report = JobReport {
            document: "doc".to_string(),
            mode: "one-shot".to_string(),
            outcome: "Failed",
            terminated_early: false,
            duration_ms: 1,
            reply: None,
            error: Some("pipeline failed".to_string()),
            shutdown_error: None,
        };
        let json = serde_json::to_string(&report).expect("report must serialize");
        assert!(
            !json.contains("shutdown_error"),
            "absent shutdown_error must be omitted: {json}"
        );
    }
}

mod shutdown_budget_tests {
    use std::time::{Duration, Instant};

    use crate::commands::job::document::JobMode;
    use crate::commands::job::{MIN_SHUTDOWN_BUDGET, shutdown_budget};

    /// Batch: the budget is the remaining wall clock, uncapped below.
    #[test]
    fn shutdown_budget_batch_is_remaining() {
        let deadline = Instant::now() + Duration::from_secs(3);
        let budget = shutdown_budget(JobMode::Batch, deadline);
        assert!(
            budget <= Duration::from_secs(3) && budget > Duration::from_secs(2),
            "expected ~3s remaining, got {budget:?}"
        );
    }

    /// Batch with a spent deadline: zero budget, no floor.
    #[test]
    fn shutdown_budget_batch_zero_when_past() {
        let deadline = Instant::now() - Duration::from_secs(1);
        assert_eq!(shutdown_budget(JobMode::Batch, deadline), Duration::ZERO);
    }

    /// One-shot with a spent deadline: floored to MIN_SHUTDOWN_BUDGET.
    #[test]
    fn shutdown_budget_one_shot_floored() {
        let deadline = Instant::now() - Duration::from_secs(1);
        assert_eq!(
            shutdown_budget(JobMode::OneShot, deadline),
            MIN_SHUTDOWN_BUDGET
        );
    }

    /// One-shot with ample remaining time: the remaining clock wins over
    /// the floor.
    #[test]
    fn shutdown_budget_one_shot_is_remaining_when_large() {
        let deadline = Instant::now() + Duration::from_secs(10);
        let budget = shutdown_budget(JobMode::OneShot, deadline);
        assert!(
            budget <= Duration::from_secs(10) && budget > MIN_SHUTDOWN_BUDGET,
            "expected ~10s remaining, got {budget:?}"
        );
    }

    /// Interruption teardown budget by mode with matching deadlines:
    /// an interrupted one-shot gets at least `MIN_SHUTDOWN_BUDGET`
    /// (the floor lifts a spent or short deadline), while an
    /// interrupted batch gets only the remaining deadline with no
    /// floor (zero once the deadline is spent).
    #[test]
    fn job_interrupted_shutdown_budget_by_mode() {
        // Spent deadline: one-shot floored, batch zero.
        let spent = Instant::now() - Duration::from_secs(1);
        assert!(
            shutdown_budget(JobMode::OneShot, spent) >= MIN_SHUTDOWN_BUDGET,
            "interrupted one-shot teardown keeps the floor"
        );
        assert_eq!(
            shutdown_budget(JobMode::Batch, spent),
            Duration::ZERO,
            "interrupted batch teardown has no floor"
        );
        // Live deadline below the floor: one-shot is lifted to the
        // floor, batch keeps the raw remaining clock.
        let soon = Instant::now() + Duration::from_secs(3);
        assert_eq!(shutdown_budget(JobMode::OneShot, soon), MIN_SHUTDOWN_BUDGET);
        let batch = shutdown_budget(JobMode::Batch, soon);
        assert!(
            batch <= Duration::from_secs(3) && batch > Duration::from_secs(2),
            "interrupted batch teardown gets the remaining deadline, got {batch:?}"
        );
    }
}

mod store_plan_tests {
    use crate::commands::job::filter_store_source_plan;
    use crate::compile::store::{StoreDocument, StoreEntryKind, VirtualDocumentStore};

    /// A store with the entry job document, one route document, and a
    /// SECOND job document; `plan` selects the source-plan references.
    fn store(plan: &[&str]) -> VirtualDocumentStore {
        let job_text =
            "execute:\n  mode: one-shot\n  timeout: 30s\n  send:\n    to: direct:start\n";
        VirtualDocumentStore::build(
            "job.job.yaml",
            &[
                StoreDocument {
                    path: "job.job.yaml".to_string(),
                    kind: StoreEntryKind::Job,
                    bytes: job_text.as_bytes().to_vec(),
                },
                StoreDocument {
                    path: "other.job.yaml".to_string(),
                    kind: StoreEntryKind::Job,
                    bytes: job_text.as_bytes().to_vec(),
                },
                StoreDocument {
                    path: "routes/a.yaml".to_string(),
                    kind: StoreEntryKind::Route,
                    bytes: "routes:\n  - id: a\n    from: timer:a\n"
                        .as_bytes()
                        .to_vec(),
                },
            ],
            &[],
            &plan.iter().map(|p| (*p).to_string()).collect::<Vec<_>>(),
        )
        .expect("valid store builds")
    }

    /// The entry job document is dropped from the plan (it is parsed
    /// separately); route references are kept in declared order.
    #[test]
    fn store_plan_entry_dropped_routes_kept() {
        let mut store = store(&["job.job.yaml", "routes/a.yaml"]);
        assert_eq!(filter_store_source_plan(&mut store), None);
        assert_eq!(store.index.source_plan.references, vec!["routes/a.yaml"]);
    }

    /// A SECOND job-kind plan reference is named and rejected, never
    /// silently dropped: only the entry point may leave the plan.
    #[test]
    fn store_plan_extra_job_reference_named() {
        let mut store = store(&["job.job.yaml", "routes/a.yaml", "other.job.yaml"]);
        assert_eq!(
            filter_store_source_plan(&mut store),
            Some("other.job.yaml".to_string())
        );
    }
}

/// Regression for rc-zrcud: an identical duplicate `[jobs].dirs` entry
/// must collapse to ONE discovery root, so a bare name reached through
/// that root is not reported as a cross-root collision.
#[test]
fn duplicate_job_dirs_entries_resolve_bare_name_once() {
    use camel_config::config::{CamelConfig, JobsCamelConfig};

    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("Camel.toml"), "").expect("write Camel.toml");
    std::fs::create_dir_all(dir.path().join("jobs")).expect("mkdir jobs");
    std::fs::write(
        dir.path().join("jobs/probe.job.yaml"),
        "description: probe\nexecute:\n  mode: one-shot\n  timeout: 30s\n  send:\n    to: direct:tap\n",
    )
    .expect("write job doc");

    let config_path = dir.path().join("Camel.toml");
    let config = CamelConfig {
        jobs: JobsCamelConfig {
            dirs: Some(vec!["jobs".to_string(), "jobs".to_string()]),
        },
        ..CamelConfig::default()
    };

    let roots =
        jobs_roots(config_path.to_str().expect("utf-8"), &config).expect("project root resolves");
    assert_eq!(
        roots.len(),
        1,
        "identical dirs entries collapse to one root; got {roots:?}"
    );

    let resolved = resolve_job_path(std::path::Path::new("probe"), &roots)
        .expect("bare name resolves through the single deduped root");
    assert_eq!(
        resolved,
        dir.path()
            .canonicalize()
            .expect("canonical root")
            .join("jobs/probe.job.yaml"),
        "bare-name probe targets the deduped root"
    );
}
