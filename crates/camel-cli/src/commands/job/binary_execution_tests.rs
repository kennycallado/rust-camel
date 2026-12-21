//! Phase-2 `run_job` wiring subprocess tests for `camel job` (jobflags
//! Task 1.5 family), split out of `tests.rs` for file-size hygiene.
//! Behavior and test names are unchanged.

use super::tests::{
    read_report, run_camel_job, run_camel_job_env, write_job_fixture_config,
    write_jobs_root_document, write_tap_route,
};

// ---- jobflags Task 1.5: phase-2 `run_job` wiring -------------------------
//
// The dynamic-flag contract spans the whole binary — phase-1 tail
// capture, the hoisted interface parse, tail lowering, and the
// report/report-path merge — so the tests act through the same
// subprocess harness as the jobargs family.

/// The declared-args tap job shared by the dynamic-flag execution
/// tests: one required string argument interpolated into the reply
/// body through `${arg:name}` (the jobargs-family fixture shape: the
/// tap route echoes body and headers back into the report).
fn write_declared_name_job(dir: &std::path::Path) {
    std::fs::write(
        dir.join("job.job.yaml"),
        r#"args:
  name:
    required: true
execute:
  mode: one-shot
  timeout: 60s
  capture-reply: true
  send:
    to: direct:tap
    body: "hello ${arg:name}"
routeFiles:
  - routes/job-route.yaml
"#,
    )
    .expect("write job doc");
}

/// The declared-bool tap job: `verbose` defaults to `false` and the
/// canonicalized value lands in the reply body.
fn write_declared_bool_job(dir: &std::path::Path) {
    std::fs::write(
        dir.join("job.job.yaml"),
        r#"args:
  verbose:
    type: bool
    default: "false"
execute:
  mode: one-shot
  timeout: 60s
  capture-reply: true
  send:
    to: direct:tap
    body: "verbose=${arg:verbose}"
routeFiles:
  - routes/job-route.yaml
"#,
    )
    .expect("write job doc");
}

/// A dynamic flag works through bare-name resolution: `hello` probes
/// `jobs/hello.job.yaml` in the default root and `--name` fills the
/// declared argument.
#[test]
fn binary_bare_name_with_dynamic_flag() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_job_fixture_config(dir.path());
    write_jobs_root_document(
        dir.path(),
        "hello",
        r#"args:
  name:
    required: true
execute:
  mode: one-shot
  timeout: 60s
  capture-reply: true
  send:
    to: direct:tap
    body: "hello ${arg:name}"
routes:
  - id: "job-tap"
    from: "direct:tap"
"#,
    );
    let report = dir.path().join("report.json");

    let (code, _stdout, stderr) = run_camel_job(
        dir.path(),
        &[
            "hello",
            "--name",
            "world",
            "--report",
            report.to_str().expect("utf8"),
        ],
    );
    assert_eq!(code, 0, "bare-name run must complete; stderr:\n{stderr}");
    let json = read_report(&report);
    assert_eq!(json["outcome"], "Completed", "report: {json}");
    assert_eq!(json["reply"]["body"], "hello world", "report: {json}");
}

/// Bool dynamic flags end to end: `--verbose` lowers `true`,
/// `--no-verbose` lowers `false`, and an omitted flag falls through to
/// the declared default — all three visible in the interpolated body.
#[test]
fn binary_bool_spellings_end_to_end() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_job_fixture_config(dir.path());
    write_tap_route(dir.path());
    write_declared_bool_job(dir.path());
    let report = dir.path().join("report.json");

    let (code, _stdout, stderr) = run_camel_job(
        dir.path(),
        &[
            "job.job.yaml",
            "--verbose",
            "--report",
            report.to_str().expect("utf8"),
        ],
    );
    assert_eq!(code, 0, "bare-bool run must complete; stderr:\n{stderr}");
    assert_eq!(
        read_report(&report)["reply"]["body"],
        "verbose=true",
        "--verbose must lower true"
    );

    let (code, _stdout, stderr) = run_camel_job(
        dir.path(),
        &[
            "job.job.yaml",
            "--no-verbose",
            "--report",
            report.to_str().expect("utf8"),
        ],
    );
    assert_eq!(code, 0, "negated run must complete; stderr:\n{stderr}");
    assert_eq!(
        read_report(&report)["reply"]["body"],
        "verbose=false",
        "--no-verbose must lower false"
    );

    // No flag: the declared default (`false`) applies downstream.
    let (code, _stdout, stderr) = run_camel_job(
        dir.path(),
        &["job.job.yaml", "--report", report.to_str().expect("utf8")],
    );
    assert_eq!(code, 0, "default run must complete; stderr:\n{stderr}");
    assert_eq!(
        read_report(&report)["reply"]["body"],
        "verbose=false",
        "the declared default must apply when the flag is omitted"
    );
}

/// A declared bool given in value form (`--verbose=false`) is a usage
/// error (exit 2) whose targeted diagnostic names both valid
/// spellings — not clap's own render.
#[test]
fn binary_bool_value_form_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_job_fixture_config(dir.path());
    write_tap_route(dir.path());
    write_declared_bool_job(dir.path());

    let (code, _stdout, stderr) = run_camel_job(dir.path(), &["job.job.yaml", "--verbose=false"]);
    assert_eq!(code, 2, "bool value form must exit 2; stderr:\n{stderr}");
    assert!(
        stderr.contains("--verbose"),
        "diagnostic must name the bare spelling; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("--no-verbose"),
        "diagnostic must name the negated spelling; stderr:\n{stderr}"
    );
}

/// A dynamic flag on a legacy (no-`args:`) document is a usage error
/// that steers toward declaring an `args:` block — and is NOT misread
/// as an implicit-header path (no header injection, no deprecation
/// note).
#[test]
fn binary_dynamic_on_legacy_document_errors() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_job_fixture_config(dir.path());
    write_jobs_root_document(
        dir.path(),
        "legacy",
        r#"execute:
  mode: one-shot
  timeout: 60s
  send:
    to: direct:tap
    body: "ping"
routes:
  - id: "job-tap"
    from: "direct:tap"
"#,
    );

    let (code, _stdout, stderr) = run_camel_job(dir.path(), &["legacy", "--name", "x"]);
    assert_eq!(
        code, 2,
        "dynamic flag on a legacy document must exit 2; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("args:"),
        "diagnostic must point at the args block; stderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("deprecated"),
        "a dynamic flag is not a legacy path; stderr:\n{stderr}"
    );
}

/// A tail `--help` wins over flag processing: the declared interface
/// renders, nothing executes (no report write), and the signal
/// streams stay unarmed (no marker with the opt-in env set).
#[test]
fn binary_tail_help_recovered() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_job_fixture_config(dir.path());
    write_tap_route(dir.path());
    write_declared_name_job(dir.path());
    let report = dir.path().join("out.json");

    let (code, stdout, stderr) = run_camel_job_env(
        dir.path(),
        &[
            "job.job.yaml",
            "--name",
            "x",
            "--help",
            "--report",
            report.to_str().expect("utf8"),
        ],
        &[(
            std::ffi::OsString::from("CAMEL_JOB_SIGNAL_MARKER"),
            std::ffi::OsString::from("1"),
        )],
    );
    assert_eq!(code, 0, "tail --help must exit 0; stderr:\n{stderr}");
    assert!(
        stdout.starts_with("job"),
        "stdout renders the declared interface; stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("Arguments:"),
        "argument rows must render; stdout:\n{stdout}"
    );
    assert!(
        !report.exists(),
        "help must not execute or write the report; stdout:\n{stdout}"
    );
    assert!(
        !stderr.contains("signal streams armed"),
        "tail help installs no signal streams; stderr:\n{stderr}"
    );
}

/// A tail `--report` is recovered and used: the run completes and the
/// report file carries the interpolated body (the report goes to the
/// file, not stdout).
#[test]
fn binary_tail_report_recovered() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_job_fixture_config(dir.path());
    write_tap_route(dir.path());
    write_declared_name_job(dir.path());
    let report = dir.path().join("r.json");

    let (code, stdout, stderr) = run_camel_job(
        dir.path(),
        &[
            "job.job.yaml",
            "--name",
            "x",
            "--report",
            report.to_str().expect("utf8"),
        ],
    );
    assert_eq!(
        code, 0,
        "tail --report run must complete; stderr:\n{stderr}"
    );
    assert!(
        !stdout.contains("\"outcome\""),
        "the report goes to the tail --report file, not stdout; stdout:\n{stdout}"
    );
    let json = read_report(&report);
    assert_eq!(json["outcome"], "Completed", "report: {json}");
    assert_eq!(json["reply"]["body"], "hello x", "report: {json}");
}

/// A tail `--config` re-anchors resolution: run from project A, the
/// tail `--config` selects project B's config, whose `[jobs].dirs`
/// root resolves `pick` to B's document — B's body lands in the
/// report.
#[test]
fn binary_tail_config_selects_jobs_root() {
    let project_a = tempfile::tempdir().expect("tempdir");
    let project_b = tempfile::tempdir().expect("tempdir");
    for (project, dirs, marker) in [
        (project_a.path(), "ajobs", "A"),
        (project_b.path(), "bjobs", "B"),
    ] {
        std::fs::write(
            project.join("Camel.toml"),
            format!(
                // Flat config (no `[default]` profile section): a
                // profile structure would make `apply_profile` keep
                // ONLY `[default]`, silently dropping the `[jobs]`
                // table.
                r#"log_level = "off"
watch = false

[jobs]
dirs = ["{dirs}"]
"#
            ),
        )
        .expect("write Camel.toml");
        let jobs = project.join(dirs);
        std::fs::create_dir_all(&jobs).expect("mkdir jobs root");
        std::fs::write(
            jobs.join("pick.job.yaml"),
            format!(
                r#"args:
  tag:
    required: true
execute:
  mode: one-shot
  timeout: 60s
  capture-reply: true
  send:
    to: direct:tap
    body: "{marker}-${{arg:tag}}"
routes:
  - id: "job-tap"
    from: "direct:tap"
"#
            ),
        )
        .expect("write pick job");
    }

    let (code, stdout, stderr) = run_camel_job(
        project_a.path(),
        &[
            "pick",
            "--tag",
            "t",
            "--config",
            project_b.path().join("Camel.toml").to_str().expect("utf8"),
        ],
    );
    assert_eq!(
        code, 0,
        "tail --config run must complete; stderr:\n{stderr}"
    );
    let json: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("stdout is the JSON report; got:\n{stdout}");
    assert_eq!(json["outcome"], "Completed", "report: {json}");
    assert_eq!(
        json["reply"]["body"], "B-t",
        "project B's document must be selected; report: {json}"
    );
    let document = json["document"].as_str().expect("document string");
    assert!(
        document.contains("bjobs"),
        "the resolved document must live in B's root; report: {json}"
    );
}

/// The help path shares the load-time reserved-name guard with
/// execution: a document declaring one of the three static
/// job-subcommand flag names fails the `--help` render pre-boot with
/// exit 2 and the reserved-name diagnostic naming the argument —
/// identically for all three names.
#[test]
fn binary_reserved_name_help_rejected() {
    for name in ["help", "config", "report"] {
        let dir = tempfile::tempdir().expect("tempdir");
        write_job_fixture_config(dir.path());
        let document = format!(
            r#"args:
  {name}:
    required: true
execute:
  mode: one-shot
  timeout: 60s
  send:
    to: direct:tap
    body: "ping"
routes:
  - id: "job-tap"
    from: "direct:tap"
"#
        );
        write_jobs_root_document(dir.path(), "rsv", &document);

        let (code, _stdout, stderr) = run_camel_job(dir.path(), &["rsv", "--help"]);
        assert_eq!(
            code, 2,
            "`{name}` must be rejected on the help path too; stderr:\n{stderr}"
        );
        assert!(
            stderr.contains("reserved") && stderr.contains(name),
            "reserved-name diagnostic must name `{name}`; stderr:\n{stderr}"
        );
    }
}
