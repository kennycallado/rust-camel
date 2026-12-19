use super::*;
use camel_component_api::test_support::EnvGuard;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// Create a unique temp directory for one test.
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("camel-test-cli-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir"); // allow-unwrap
    dir
}

/// Write a passing document (one `direct:` input → `mock:out`, count 1).
fn write_passing(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    )
    .expect("write passing doc"); // allow-unwrap
    path
}

/// Write a failing document (expects 3 exchanges, only 1 delivered).
fn write_failing(dir: &Path, name: &str) -> PathBuf {
    write_failing_count(dir, name, 3)
}

/// Write a failing document expecting `count` exchanges (only 1 delivered).
fn write_failing_count(dir: &Path, name: &str, count: usize) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        format!(
            r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: {count}
"#
        ),
    )
    .expect("write failing doc"); // allow-unwrap
    path
}

/// Write an invalid-YAML document.
fn write_bad(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, "{{{ not yaml").expect("write bad doc"); // allow-unwrap
    path
}

/// Write a passing document asserting the `orders` endpoint (bare key
/// `orders` after `mock:` normalization).
fn write_orders(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:orders"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:orders:
    count: 1
"#,
    )
    .expect("write orders doc"); // allow-unwrap
    path
}

/// Route fixture selector for [`write_expect_failure_doc`].
enum FailureRoute<'a> {
    /// `direct:start` invokes a declarative `fail` stub bean `name`; the
    /// `config.message` key is emitted only when `message` is `Some`.
    FailBean {
        name: &'a str,
        message: Option<&'a str>,
    },
    /// `direct:start` → `mock:out`; delivery succeeds.
    Clean,
    /// No route serves the input target (a clean `direct:start` route still
    /// declares the document's route source).
    MissingConsumer { target: &'a str },
}

/// Write a unit-tier document for `expectFailure` driver tests: `expect_failure`
/// is inserted verbatim at the document root (an `expectFailure` block, or an
/// `expects` block for the no-key compatibility fixture). No `expectReply`
/// appears in any fixture.
fn write_expect_failure_doc(
    dir: &Path,
    name: &str,
    expect_failure: &str,
    route: FailureRoute<'_>,
) -> PathBuf {
    let (routes, beans, input_to) = match route {
        FailureRoute::FailBean { name, message } => {
            let config = match message {
                Some(message) => format!("    config:\n      message: {message}\n"),
                None => String::new(),
            };
            (
                format!(
                    "routes:
  - id: r1
    from: \"direct:start\"
    steps:
      - bean:
          name: {name}
          method: check
"
                ),
                format!("beans:\n  {name}:\n    kind: fail\n{config}"),
                "direct:start",
            )
        }
        FailureRoute::Clean => (
            "routes:
  - id: r1
    from: \"direct:start\"
    steps:
      - to: \"mock:out\"
"
            .to_string(),
            String::new(),
            "direct:start",
        ),
        FailureRoute::MissingConsumer { target } => (
            "routes:
  - id: r1
    from: \"direct:start\"
    steps:
      - to: \"mock:out\"
"
            .to_string(),
            String::new(),
            target,
        ),
    };
    let path = dir.join(name);
    fs::write(
        &path,
        format!(
            "{routes}{beans}inputs:
  - to: \"{input_to}\"
    body: \"x\"
{expect_failure}
"
        ),
    )
    .expect("write expectFailure doc"); // allow-unwrap
    path
}

/// Remove paths on drop (files first, then dirs) — panic-safe cleanup
/// for tests that create corpus files under the crate CWD.
struct CleanupPaths(Vec<PathBuf>);

impl Drop for CleanupPaths {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = fs::remove_file(path);
            let _ = fs::remove_dir(path);
            // Fallback for test temp dirs whose document files live inside:
            // `remove_dir` fails ENOTEMPTY, so recurse to clean the tree.
            let _ = fs::remove_dir_all(path);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn all_pass_exits_zero() {
    let dir = temp_dir("all-pass");
    let path = write_passing(&dir, "a.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    assert_eq!(summary.passed, 1, "summary must count the passing endpoint");
    assert_eq!(summary.failed, 0, "summary must count zero failures");
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("PASS"), "out: {out}");
    assert!(out.contains("1 passed, 0 failed"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn assertion_failure_exits_one() {
    let dir = temp_dir("assert-fail");
    let path = write_failing(&dir, "a.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    assert_eq!(summary.passed, 0, "summary must count zero passes");
    assert_eq!(summary.failed, 1, "summary must count the failing endpoint");
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("FAIL"), "out: {out}");
    assert!(out.contains("0 passed, 1 failed"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn parse_error_continues_and_exits_two() {
    let dir = temp_dir("parse-continue");
    let a = write_passing(&dir, "a.test.yaml");
    let bad = write_bad(&dir, "bad.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[a, bad.clone()], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("PASS"), "a must be attempted: {out}");
    let err = String::from_utf8(err).unwrap();
    assert!(err.contains("bad.test.yaml"), "err: {err}");
    assert!(!err.is_empty(), "err must carry the parse error text");
}

#[tokio::test(flavor = "multi_thread")]
async fn parse_error_doc_named_in_summary() {
    let dir = temp_dir("parse-named");
    let a = write_passing(&dir, "a.test.yaml");
    let bad = write_bad(&dir, "bad.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[a, bad], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(summary.parse_errors, 1);
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("1 passed, 0 failed, 1 parse-error doc (skipped)"),
        "out: {out}"
    );
    let err = String::from_utf8(err).unwrap();
    assert!(err.contains("1 parse-error doc (skipped): "), "err: {err}");
    assert!(err.contains("bad.test.yaml"), "err: {err}");
    let last = err
        .lines()
        .rfind(|l| !l.trim().is_empty())
        .unwrap_or_default();
    assert!(
        last.contains("1 parse-error doc (skipped): "),
        "last non-empty stderr line must be the naming line: {err}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn clean_run_has_no_parse_error_segment() {
    let dir = temp_dir("clean-run");
    let a = write_passing(&dir, "a.test.yaml");
    let b = write_passing(&dir, "b.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[a, b], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    assert_eq!(summary.parse_errors, 0);
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("2 passed, 0 failed"), "out: {out}");
    assert!(!out.contains("parse-error"), "out: {out}");
    let err = String::from_utf8(err).unwrap();
    assert!(!err.contains("parse-error"), "err: {err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn parse_error_only_zero_ran() {
    let dir = temp_dir("parse-only");
    let bad = write_bad(&dir, "bad.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[bad], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(summary.passed, 0);
    assert_eq!(summary.failed, 0);
    assert_eq!(summary.parse_errors, 1);
    let out = String::from_utf8(out).unwrap();
    assert_eq!(out, "0 passed, 0 failed, 1 parse-error doc (skipped)\n");
}

/// Two parse-error documents: the plural noun and the CLI-order naming
/// line (`b1` before `b2`).
#[tokio::test(flavor = "multi_thread")]
async fn two_parse_error_docs_plural_and_order() {
    let dir = temp_dir("parse-plural-order");
    let a = write_passing(&dir, "a.test.yaml");
    let b1 = write_bad(&dir, "b1.test.yaml");
    let b2 = write_bad(&dir, "b2.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[a, b1, b2], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(summary.parse_errors, 2);
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("1 passed, 0 failed, 2 parse-error docs (skipped)"),
        "out: {out}"
    );
    let err = String::from_utf8(err).unwrap();
    let last = err
        .lines()
        .rfind(|l| !l.trim().is_empty())
        .unwrap_or_default();
    let i1 = last.find("b1.test.yaml").expect("b1 named"); // allow-unwrap
    let i2 = last.find("b2.test.yaml").expect("b2 named"); // allow-unwrap
    assert!(i1 < i2, "b1 must precede b2 in the naming line: {err}");
}

/// A verdict failure mixed with a parse error: the summary counts both
/// classes and the parse-error segment carries the singular noun.
#[tokio::test(flavor = "multi_thread")]
async fn parse_error_with_failures_mixes_counts() {
    let dir = temp_dir("parse-fail-mix");
    let f = write_failing(&dir, "f.test.yaml");
    let b = write_bad(&dir, "b.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[f, b], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(summary.passed, 0);
    assert_eq!(summary.failed, 1);
    assert_eq!(summary.parse_errors, 1);
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("0 passed, 1 failed, 1 parse-error doc (skipped)"),
        "out: {out}"
    );
}

/// Declared cases without verdict rows surface as a `not run` segment plus
/// a `— N cases` trailer when the document count is not all-completed. Here
/// a settle-timeout document declares two expects but produces only its
/// single `<settle>` row.
///
/// Runs ~5.1 s by design: the proven unbounded-flood pattern
/// (`timer_unstable_traffic_times_out_exit_1`) never quiesces, so the
/// settle deadline fires at route start + quiet + SETTLE_DEADLINE.
#[tokio::test(flavor = "multi_thread")]
async fn settle_timeout_shows_not_run_segment() {
    let dir = temp_dir("not-run-settle");
    let passed = write_passing(&dir, "a.test.yaml");
    let flood = dir.join("b.test.yaml");
    fs::write(
        &flood,
        r#"
routes:
  - id: r1
    from: "timer:flood?period=5"
    steps:
      - to: "mock:result"
expects:
  mock:result:
    count: 1
  mock:other:
    count: 0
"#,
    )
    .expect("write flood doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![passed.clone(), flood.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[passed, flood], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    assert_eq!(summary.not_run, 1, "one declared case has no verdict row");
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let last = out
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or_default();
    assert_eq!(
        last, "1 passed, 1 failed, 1 not run — 3 cases",
        "out: {out}"
    );
    assert_eq!(
        out.lines()
            .filter(|line| line.starts_with("FAIL") && line.contains("#<settle>"))
            .count(),
        1,
        "the settle verdict must print one FAIL row: {out}"
    );
}

/// A unit document that parses but fails at route load (missing
/// `routeFiles` target) produces no rows: all three declared cases are
/// `not run`, and the parse-error segment plus the doc-count trailer render.
#[tokio::test(flavor = "multi_thread")]
async fn unit_doc_error_shows_not_run_and_parse_segment() {
    let dir = temp_dir("not-run-unit-doc-error");
    let passed = write_passing(&dir, "a.test.yaml");
    let bad = dir.join("b.test.yaml");
    fs::write(
        &bad,
        r#"
routeFiles: [missing-does-not-exist.yaml]
expects:
  mock:a: {count: 1}
  mock:b: {count: 1}
  mock:c: {count: 1}
"#,
    )
    .expect("write route-load-failure doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![passed.clone(), bad.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[passed, bad], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(summary.not_run, 3);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let last = out
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or_default();
    assert_eq!(
        last, "1 passed, 0 failed, 3 not run, 1 parse-error doc (skipped) — 4 cases in 2 docs",
        "out: {out}"
    );
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert!(err.contains("missing-does-not-exist.yaml"), "err: {err}");
}

/// An in-run document error (input delivery to an unserved `direct:`
/// URI) produces no rows: the three declared cases are `not run`. This
/// reaches the unit doc-error report site the route-load test does not.
#[tokio::test(flavor = "multi_thread")]
async fn input_delivery_error_shows_not_run_segment() {
    let dir = temp_dir("not-run-input-delivery");
    let passed = dir.join("a.test.yaml");
    fs::write(
        &passed,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:a"
      - to: "mock:b"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:a: {count: 1}
  mock:b: {count: 1}
"#,
    )
    .expect("write two-case passing doc"); // allow-unwrap
    let bad = dir.join("b.test.yaml");
    fs::write(
        &bad,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:a"
inputs:
  - to: "direct:missing"
    body: "x"
expects:
  mock:a: {count: 1}
  mock:b: {count: 1}
  mock:c: {count: 1}
"#,
    )
    .expect("write input-delivery-failure doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![passed.clone(), bad.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[passed, bad], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(summary.not_run, 3);
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert!(
        err.contains("b.test.yaml"),
        "err must name the document: {err}"
    );
    assert!(
        err.contains("direct:missing"),
        "the input-error diagnostic must name the dead target: {err}"
    );
    assert!(err.contains("failed"), "err: {err}");
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(
        !out.contains("b.test.yaml#"),
        "the failing document renders no verdict rows: {out}"
    );
    let last = out
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or_default();
    assert_eq!(
        last, "2 passed, 0 failed, 3 not run, 1 parse-error doc (skipped) — 5 cases in 2 docs",
        "out: {out}"
    );
}

/// A scenario that fails mid-action stops early: the trailing action
/// produces no row, so its declared case is `not run`.
#[tokio::test(flavor = "multi_thread")]
async fn scenario_early_stop_shows_not_run_segment() {
    let dir = temp_dir("not-run-scenario-stop");
    fs::write(dir.join("Camel.toml"), "# minimal\n").expect("write Camel.toml"); // allow-unwrap
    fs::write(
        dir.join("routes.yaml"),
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:out"
"#,
    )
    .expect("write scenario routes"); // allow-unwrap
    let path = dir.join("a.test.yaml");
    let _guard = CleanupPaths(vec![
        dir.join("Camel.toml"),
        dir.join("routes.yaml"),
        path.clone(),
        dir.clone(),
    ]);
    fs::write(
        &path,
        r#"
routeFiles: [routes.yaml]
scenario:
  - sleep: {duration: 1ms}
  - sleep: {duration: 1ms}
  - receive:
      from: "fake:idle"
      deadline: "10ms"
  - sleep: {duration: 1ms}
"#,
    )
    .expect("write early-stop scenario doc"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    assert_eq!(summary.not_run, 1);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(
        !out.contains("#scenario[3] sleep"),
        "the action after the failure must not run: {out}"
    );
    let last = out
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or_default();
    assert_eq!(
        last, "2 passed, 1 failed, 1 not run — 4 cases",
        "out: {out}"
    );
}

/// Regression guard: a produced failure row consumes the only declared
/// case, so no `not run` segment or trailer renders.
#[tokio::test(flavor = "multi_thread")]
async fn not_run_segment_absent_when_row_present() {
    let dir = temp_dir("not-run-absent");
    let path = write_failing(&dir, "a.test.yaml");
    let _guard = CleanupPaths(vec![path.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    assert_eq!(summary.not_run, 0);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let last = out
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or_default();
    assert_eq!(last, "0 passed, 1 failed", "out: {out}");
    assert!(!out.contains("not run"), "out: {out}");
}

/// An empty directory argument is an expansion (parse-class) error: it
/// counts in `parse_errors`, the naming line names the directory, and
/// stdout is exactly the zero-ran summary with the skipped segment.
#[tokio::test(flavor = "multi_thread")]
async fn expansion_error_counts_in_summary() {
    let empty = tempfile::tempdir().expect("create empty dir"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[empty.path().to_path_buf()], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(summary.parse_errors, 1);
    let out = String::from_utf8(out).unwrap();
    assert_eq!(out, "0 passed, 0 failed, 1 parse-error doc (skipped)\n");
    let err = String::from_utf8(err).unwrap();
    assert!(err.contains("1 parse-error doc (skipped): "), "err: {err}");
    let name = empty.path().display().to_string();
    assert!(err.contains(name.as_str()), "err must name the dir: {err}");
}

/// An expansion error alongside a passing document: the doc still runs
/// and the summary carries the skipped segment; exit stays 2.
#[tokio::test(flavor = "multi_thread")]
async fn expansion_error_alongside_passing_doc() {
    let file_dir = tempfile::tempdir().expect("create file dir"); // allow-unwrap
    let file = write_passing(file_dir.path(), "a.test.yaml");
    let empty = tempfile::tempdir().expect("create empty dir"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[file, empty.path().to_path_buf()], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(summary.parse_errors, 1);
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("1 passed, 0 failed, 1 parse-error doc (skipped)"),
        "out: {out}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn precedence_parse_beats_assertion() {
    let dir = temp_dir("precedence");
    let a = write_failing(&dir, "a.test.yaml");
    let bad = write_bad(&dir, "bad.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[a, bad], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn multi_doc_second_failing_both_evaluated() {
    let dir = temp_dir("multi-second-fail");
    let a = write_passing(&dir, "a.test.yaml");
    let b = write_failing(&dir, "b.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[a, b], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    assert_eq!(summary.passed, 1, "one passing endpoint across both docs");
    assert_eq!(summary.failed, 1, "one failing endpoint across both docs");
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("a.test.yaml#out"), "out: {out}");
    assert!(out.contains("b.test.yaml#out"), "out: {out}");
    assert!(out.contains("1 passed, 1 failed"), "out: {out}");
}

/// Spec scenario "sequential execution unchanged" (settlefix), extended
/// from the former two-document pin: three lean documents with distinct
/// endpoint names, passed in a known argument order, must print their
/// per-document result lines to stdout in that same order.
#[tokio::test(flavor = "multi_thread")]
async fn multi_doc_arg_order() {
    let dir = temp_dir("arg-order");
    let a = write_passing(&dir, "a.test.yaml"); // mock:out
    let b = write_orders(&dir, "b.test.yaml"); // mock:orders
    let c = write_lean_result_doc(&dir, "c.test.yaml", None); // mock:result
    let _guard = CleanupPaths(vec![a.clone(), b.clone(), c.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[a, b, c], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    assert_eq!(summary.passed, 3, "one endpoint per document");
    let out = String::from_utf8(out).unwrap();
    let ia = out.find("a.test.yaml#out").expect("a PASS line"); // allow-unwrap
    let ib = out.find("b.test.yaml#orders").expect("b PASS line"); // allow-unwrap
    let ic = out.find("c.test.yaml#result").expect("c PASS line"); // allow-unwrap
    assert!(ia < ib, "a must precede b in out: {out}");
    assert!(ib < ic, "b must precede c in out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_file_exits_two() {
    let dir = temp_dir("missing");
    let path = dir.join("nope.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&path), &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let err = String::from_utf8(err).unwrap();
    assert!(err.contains("nope.test.yaml"), "err: {err}");
}

#[test]
fn dir_expansion_recursive_sorted() {
    let dir = tempfile::tempdir().expect("create tempdir"); // allow-unwrap
    let root = dir.path();
    fs::write(root.join("b.test.yaml"), "").expect("write b"); // allow-unwrap
    fs::write(root.join("a.test.yaml"), "").expect("write a"); // allow-unwrap
    fs::create_dir_all(root.join("sub")).expect("create sub"); // allow-unwrap
    fs::write(root.join("sub/c.test.yml"), "").expect("write c"); // allow-unwrap
    let (docs, _explicit, errors) = expand_test_paths(&[root.to_path_buf()]);
    assert!(errors.is_empty(), "errors: {errors:?}");
    let expected = [
        root.join("a.test.yaml"),
        root.join("b.test.yaml"),
        root.join("sub/c.test.yml"),
    ];
    assert_eq!(
        docs, expected,
        "documents must be byte-sorted within the directory"
    );
}

#[test]
fn dir_expansion_skips_excluded_dirs() {
    let dir = tempfile::tempdir().expect("create tempdir"); // allow-unwrap
    let root = dir.path();
    fs::write(root.join("ok.test.yaml"), "").expect("write ok"); // allow-unwrap
    fs::create_dir_all(root.join("target")).expect("create target"); // allow-unwrap
    fs::write(root.join("target/gen.test.yaml"), "").expect("write gen"); // allow-unwrap
    let (docs, _explicit, errors) = expand_test_paths(&[root.to_path_buf()]);
    assert!(errors.is_empty(), "errors: {errors:?}");
    assert_eq!(
        docs,
        vec![root.join("ok.test.yaml")],
        "target must be skipped"
    );
}

#[test]
fn dir_expansion_empty_dir_is_error() {
    let dir = tempfile::tempdir().expect("create tempdir"); // allow-unwrap
    let root = dir.path();
    fs::write(root.join(".keep"), "").expect("write keep"); // allow-unwrap
    let (docs, _explicit, errors) = expand_test_paths(&[root.to_path_buf()]);
    assert!(docs.is_empty(), "docs: {docs:?}");
    assert_eq!(errors.len(), 1, "errors: {errors:?}");
    assert_eq!(
        errors[0].0, root,
        "error must carry the directory path: {errors:?}"
    );
    assert_eq!(
        errors[0].1, "no test documents found",
        "error must carry the bare message: {errors:?}"
    );
}

#[test]
fn dir_expansion_dedupes_first_occurrence() {
    let dir = tempfile::tempdir().expect("create tempdir"); // allow-unwrap
    let root = dir.path();
    let a = root.join("a.test.yaml");
    fs::write(&a, "").expect("write a"); // allow-unwrap
    let (docs, _explicit, errors) = expand_test_paths(&[root.to_path_buf(), a.clone()]);
    assert!(errors.is_empty(), "errors: {errors:?}");
    assert_eq!(
        docs,
        vec![a],
        "duplicate must collapse to the first occurrence"
    );
}

#[test]
fn dir_expansion_file_args_verbatim() {
    let args = vec![PathBuf::from("foo.yaml")];
    let (docs, _explicit, errors) = expand_test_paths(&args);
    assert!(errors.is_empty(), "errors: {errors:?}");
    assert_eq!(docs, args, "file args pass through unchanged");
}

#[tokio::test(flavor = "multi_thread")]
async fn mixed_args_dir_file_empty_order_and_exit_two() {
    let dir_a = tempfile::tempdir().expect("create dir_a"); // allow-unwrap
    let empty_dir = tempfile::tempdir().expect("create empty_dir"); // allow-unwrap
    let file_x_dir = tempfile::tempdir().expect("create file_x dir"); // allow-unwrap
    // dir_a contains one passing document
    write_passing(dir_a.path(), "a.test.yaml");
    // file_x is a standalone passing document
    let file_x = write_passing(file_x_dir.path(), "standalone.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(
        &[
            dir_a.path().to_path_buf(),
            file_x.clone(),
            empty_dir.path().to_path_buf(),
        ],
        &mut out,
        &mut err,
    )
    .await;
    assert_eq!(summary.exit_code, 2, "empty dir must force exit 2");
    let out = String::from_utf8(out).unwrap(); // allow-unwrap
    assert!(
        out.contains("standalone.test.yaml#out"),
        "file_x must still run despite expansion error: {out}"
    );
    let ia = out.find("a.test.yaml#out").expect("dir_a PASS line"); // allow-unwrap
    let ib = out
        .find("standalone.test.yaml#out")
        .expect("file_x PASS line"); // allow-unwrap
    assert!(
        ia < ib,
        "dir_a must precede file_x across mixed args: {out}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn no_flags_output_is_byte_identical() {
    let dir = temp_dir("byte-identical");
    let a = write_passing(&dir, "a.test.yaml");
    let b = write_failing_count(&dir, "b.test.yaml", 2);
    let bad = write_bad(&dir, "bad.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&dir), &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let out = String::from_utf8(out).unwrap();
    let err = String::from_utf8(err).unwrap();
    let expected_out = format!(
        "{a} [lean]\nPASS {a}#out\n{b} [lean]\nFAIL {b}#out — MockEndpoint 'out': expected 2 exchanges, got 1\n1 passed, 1 failed, 1 parse-error doc (skipped)\n",
        a = a.display(),
        b = b.display()
    );
    assert_eq!(out, expected_out, "stdout must be byte-identical");
    let expected_err = format!(
        // noyalib 0.0.29 emits a libyaml-style parse message for flow mappings.
        "{bad}: invalid test document: expected ',' or '}}' in flow mapping at line 2 column 1\n1 parse-error doc (skipped): {bad}\n",
        bad = bad.display()
    );
    assert_eq!(err, expected_err, "stderr must be byte-identical");
}

#[tokio::test(flavor = "multi_thread")]
async fn filter_file_separator_semantics() {
    // The corpus must be reachable as plain relative paths so the
    // displayed path is exactly `a.test.yaml` / `sub/b.test.yaml`
    // (the separator-semantics scenario: `*` must not cross `/`).
    // Tests run from crates/camel-cli; create the corpus under the
    // crate CWD and remove it afterwards (Drop guard covers panics).
    let cwd = std::env::current_dir().expect("current dir"); // allow-unwrap
    let a = cwd.join("a.test.yaml");
    let sub = cwd.join("sub");
    let b = sub.join("b.test.yaml");
    fs::create_dir_all(&sub).expect("create sub"); // allow-unwrap
    write_passing(&cwd, "a.test.yaml");
    write_passing(&sub, "b.test.yaml");
    let _guard = CleanupPaths(vec![a, b, sub]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![
            PathBuf::from("a.test.yaml"),
            PathBuf::from("sub/b.test.yaml"),
        ],
        filter_files: vec![glob::Pattern::new("*.test.yaml").expect("pattern")], // allow-unwrap
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("a.test.yaml#out"), "out: {out}");
    assert!(
        !out.contains("sub/b.test.yaml"),
        "`*` must not cross `/`: {out}"
    );
    assert!(out.contains("1 passed, 0 failed"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn filter_file_applies_before_reading() {
    let dir = temp_dir("filter-before-read");
    let bad = write_bad(&dir, "bad.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![bad],
        filter_files: vec![glob::Pattern::new("other*").expect("pattern")], // allow-unwrap
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let err = String::from_utf8(err).unwrap();
    assert_eq!(
        err, "no test documents matched --filter-file other*\n",
        "stderr must hold ONLY the zero-survivors misuse error"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.ends_with("0 passed, 0 failed\n"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn filter_endpoint_selects_expects_keys() {
    let dir = temp_dir("filter-endpoint");
    let orders = write_orders(&dir, "orders.test.yaml");
    let other = write_passing(&dir, "other.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![orders, other],
        filter_endpoints: vec!["orders".to_string()],
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("orders.test.yaml#orders"), "out: {out}");
    assert!(
        !out.contains("other.test.yaml"),
        "filtered-out document must be silent: {out}"
    );
    assert!(out.contains("1 passed, 0 failed"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn filters_compose_and() {
    // `./`-prefix semantics: a glob anchored at `./sub/` must match
    // the exact displayed-path string a `.` directory argument would
    // produce. Asserted purely (no fs) against that string.
    let options = glob::MatchOptions {
        require_literal_separator: true,
        ..glob::MatchOptions::new()
    };
    assert!(
        glob::Pattern::new("./sub/**")
            .expect("pattern") // allow-unwrap
            .matches_with("./sub/one.test.yaml", options),
        "`./sub/**` must match the `./`-prefixed displayed path"
    );
    // e2e half: a directory arg yields absolute paths, so the file
    // filter uses `**/one.test.yaml` (which crosses `/`) and the
    // endpoint filter admits only documents declaring `orders`.
    let dir = temp_dir("filters-compose");
    fs::create_dir_all(dir.join("sub")).expect("create sub"); // allow-unwrap
    write_orders(&dir.join("sub"), "one.test.yaml");
    write_orders(&dir, "two.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![dir],
        filter_files: vec![glob::Pattern::new("**/one.test.yaml").expect("pattern")], // allow-unwrap
        filter_endpoints: vec!["orders".to_string()],
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("one.test.yaml#orders"), "out: {out}");
    assert!(
        !out.contains("two.test.yaml"),
        "only the overlap document may run: {out}"
    );
    assert!(out.contains("1 passed, 0 failed"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn zero_survivors_is_misuse() {
    let dir = temp_dir("zero-survivors");
    let doc = write_passing(&dir, "a.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![doc],
        filter_endpoints: vec!["nosuch".to_string()],
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let err = String::from_utf8(err).unwrap();
    assert!(
        err.contains("--filter-endpoint nosuch"),
        "misuse error must name the filter: {err}"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("0 passed, 0 failed"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn parse_error_survives_endpoint_filter() {
    let dir = temp_dir("parse-survives-filter");
    let bad = write_bad(&dir, "bad.test.yaml");
    let ok = write_orders(&dir, "ok.test.yaml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![bad, ok],
        filter_endpoints: vec!["orders".to_string()],
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let err = String::from_utf8(err).unwrap();
    assert!(
        err.contains("bad.test.yaml"),
        "parse error must surface under the endpoint filter: {err}"
    );
    assert!(
        !err.contains("no test documents matched"),
        "a parse-error survivor must suppress the zero-survivor error: {err}"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("ok.test.yaml#orders"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn junit_all_pass_report() {
    let dir = temp_dir("junit-all-pass");
    let path = write_passing(&dir, "a.test.yaml");
    let report = dir.join("r.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![path],
        junit: Some(report.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    let bytes = fs::read(&report).expect("report must exist"); // allow-unwrap
    let text = String::from_utf8(bytes).unwrap();
    assert!(
        text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"),
        "report must open with the XML declaration: {text}"
    );
    assert!(
        text.contains("tests=\"1\" failures=\"0\" errors=\"0\""),
        "root totals must count the single passing testcase: {text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn junit_failure_detail() {
    let dir = temp_dir("junit-failure");
    let path = write_failing(&dir, "a.test.yaml");
    let report = dir.join("r.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![path],
        junit: Some(report.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    let text = fs::read_to_string(&report).expect("report must exist"); // allow-unwrap
    assert!(
        text.contains("<failure message=\"MockEndpoint &apos;out&apos;: expected 3 exchanges, got 1\">MockEndpoint &apos;out&apos;: expected 3 exchanges, got 1</failure>"),
        "failure element must carry first-line message and full detail body: {text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn junit_document_error_and_expansion() {
    // run 1: passing doc + unparsable doc via file args
    let dir = temp_dir("junit-doc-err");
    let ok = write_passing(&dir, "ok.test.yaml");
    let bad = write_bad(&dir, "bad.test.yaml");
    let report1 = dir.join("r1.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![ok, bad],
        junit: Some(report1.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let text = fs::read_to_string(&report1).expect("report must exist"); // allow-unwrap
    assert!(
        text.contains("tests=\"1\" failures=\"0\" errors=\"0\""),
        "passing suite must hold its row: {text}"
    );
    assert!(text.contains("errors=\"1\""), "doc-error suite: {text}");
    assert!(
        text.contains("<testcase name=\"&lt;document&gt;\""),
        "doc-error testcase: {text}"
    );
    assert!(text.contains("<error"), "doc-error element: {text}");
    assert!(
        text.contains("<testsuites tests=\"2\" failures=\"0\" errors=\"1\">"),
        "root totals must count the passing row plus the doc error: {text}"
    );

    // run 2: empty directory arg → expansion error
    let empty = tempfile::tempdir().expect("create empty dir"); // allow-unwrap
    let report2 = dir.join("r2.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![empty.path().to_path_buf()],
        junit: Some(report2.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let text = fs::read_to_string(&report2).expect("report must exist"); // allow-unwrap
    assert_eq!(
        text.matches("<testsuite ").count(),
        1,
        "exactly one synthetic suite: {text}"
    );
    assert!(
        text.contains(&format!("<testsuite name=\"{}\"", empty.path().display())),
        "synthetic suite must be named by the directory's displayed path: {text}"
    );
    assert!(
        text.contains("<testcase name=\"&lt;expansion&gt;\""),
        "expansion testcase: {text}"
    );
    assert!(text.contains("<error"), "expansion error element: {text}");
    assert!(
        text.contains("<testsuites tests=\"1\" failures=\"0\" errors=\"1\">"),
        "root totals must count the expansion error: {text}"
    );
}

/// A scenario document whose boot fails produces no rows: the driver
/// must still count it in the parse-error channel, exactly like a unit
/// document-level failure. `missing.yaml` is never written — `direct`
/// is a boot scheme, so route discovery fails before any context start.
#[cfg(any(
    feature = "integration-http",
    feature = "integration-sql",
    feature = "integration-surreal",
    feature = "integration-redis"
))]
#[tokio::test(flavor = "multi_thread")]
async fn scenario_doc_error_counts_as_parse_error() {
    let dir = temp_dir("scenario-parse-err");
    let camel_toml = dir.join("Camel.toml");
    fs::write(&camel_toml, "log_level = \"info\"\n").expect("write Camel.toml"); // allow-unwrap
    let ok = write_passing(&dir, "ok.test.yaml");
    let bad = dir.join("bad.test.yaml");
    fs::write(
        &bad,
        r#"routeFiles: [missing.yaml]
scenario:
- send:
    to: direct:start
"#,
    )
    .expect("write scenario doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![camel_toml, ok.clone(), bad.clone(), dir.clone()]);
    let report = dir.join("r.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![ok, bad.clone()],
        junit: Some(report.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(
        summary.parse_errors, 1,
        "a boot-failed scenario document must land in the parse-error channel"
    );
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(
        out.contains(
            "1 passed, 0 failed, 1 not run, 1 parse-error doc (skipped) — 2 cases in 2 docs"
        ),
        "out: {out}"
    );
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert!(err.contains("bad.test.yaml"), "err: {err}");
    assert!(
        err.contains("full-boot-failure"),
        "the diagnostic must name the boot-failure class: {err}"
    );
    assert!(
        err.contains("missing.yaml"),
        "the diagnostic must name the dead route source: {err}"
    );
    let last = err
        .lines()
        .rfind(|l| !l.trim().is_empty())
        .unwrap_or_default();
    assert!(
        last.contains("1 parse-error doc (skipped): "),
        "last non-empty stderr line must be the naming line: {err}"
    );
    assert!(
        last.contains("bad.test.yaml"),
        "the naming line must name the scenario document: {err}"
    );
    let text = fs::read_to_string(&report).expect("report must exist"); // allow-unwrap
    assert_eq!(
        text.matches("<error").count(),
        1,
        "exactly one document error testcase: {text}"
    );
    assert!(
        text.contains("<testcase name=\"&lt;document&gt;\""),
        "doc-error testcase: {text}"
    );
    assert!(
        text.contains(&format!(
            "<testsuite name=\"{}\" tests=\"2\" failures=\"0\" errors=\"1\" skipped=\"1\">",
            bad.display()
        )),
        "scenario suite must count the error testcase plus the skipped case: {text}"
    );
    assert!(
        text.contains(&format!(
            "<testcase name=\"scenario[0] send\" classname=\"{}\"><skipped message=\"not run: document error\"/></testcase>",
            bad.display()
        )),
        "the declared scenario action must render as a skipped testcase: {text}"
    );
    assert!(
        text.contains("tests=\"1\" failures=\"0\" errors=\"0\""),
        "the passing suite keeps its row: {text}"
    );
    assert!(
        text.contains("<testsuites tests=\"3\" failures=\"0\" errors=\"1\" skipped=\"1\">"),
        "root totals must count the passing row, the doc error, and the skipped case: {text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn junit_filtered_documents_have_no_rows() {
    let dir = temp_dir("junit-filtered");
    let orders = write_orders(&dir, "orders.test.yaml");
    let other = write_passing(&dir, "other.test.yaml");
    let report = dir.join("r.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![orders, other],
        filter_endpoints: vec!["orders".to_string()],
        junit: Some(report.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    let text = fs::read_to_string(&report).expect("report must exist"); // allow-unwrap
    assert_eq!(
        text.matches("<testsuite ").count(),
        1,
        "exactly one suite (the survivor's): {text}"
    );
    assert!(text.contains("orders.test.yaml"), "survivor suite: {text}");
    assert!(
        !text.contains("other.test.yaml"),
        "filtered-out document must produce no rows: {text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn junit_zero_survivors_writes_empty_report() {
    let dir = temp_dir("junit-zero-survivors");
    let doc = write_passing(&dir, "a.test.yaml");
    let report = dir.join("r.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![doc],
        filter_endpoints: vec!["nosuch".to_string()],
        junit: Some(report.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2, "zero-survivor misuse must exit 2");
    let bytes = fs::read(&report).expect("report must exist"); // allow-unwrap
    let expected = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites tests=\"0\" failures=\"0\" errors=\"0\">\n</testsuites>\n";
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        expected,
        "empty report must be the pinned bytes (open+close root, no suites)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn junit_write_failure_forces_exit_2() {
    let dir = temp_dir("junit-write-fail");
    let path = write_passing(&dir, "a.test.yaml");
    let report = dir.join("missing").join("r.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![path],
        junit: Some(report.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2, "write failure must override exit 0");
    let err = String::from_utf8(err).unwrap();
    assert!(err.contains("failed to write"), "err: {err}");
    assert!(err.contains("r.xml"), "err must name the path: {err}");
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("PASS"), "stdout must still hold PASS: {out}");
    assert!(
        out.contains("1 passed, 0 failed"),
        "summary must print before the write failure: {out}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn junit_absent_writes_nothing() {
    // The T2 byte-identity corpus (pass + fail + doc error), run twice:
    // plain `run_tests` and `run_tests_full` with `junit: None`.
    let dir = temp_dir("junit-absent");
    let a = write_passing(&dir, "a.test.yaml");
    let b = write_failing_count(&dir, "b.test.yaml", 2);
    let bad = write_bad(&dir, "bad.test.yaml");
    let would_be = dir.join("r.xml");

    let mut out1 = Vec::new();
    let mut err1 = Vec::new();
    let summary1 = run_tests(std::slice::from_ref(&dir), &mut out1, &mut err1).await;
    assert_eq!(summary1.exit_code, 2);
    assert!(
        !would_be.exists(),
        "plain run_tests must not write a report"
    );

    let mut out2 = Vec::new();
    let mut err2 = Vec::new();
    let config = TestRunConfig {
        files: vec![dir],
        junit: None,
        ..Default::default()
    };
    let summary2 = run_tests_full(&config, &mut out2, &mut err2).await;
    assert_eq!(summary2.exit_code, 2);
    assert!(!would_be.exists(), "junit None must not write a report");

    let expected_out = format!(
        "{a} [lean]\nPASS {a}#out\n{b} [lean]\nFAIL {b}#out — MockEndpoint 'out': expected 2 exchanges, got 1\n1 passed, 1 failed, 1 parse-error doc (skipped)\n",
        a = a.display(),
        b = b.display()
    );
    let expected_err = format!(
        // noyalib 0.0.29 emits a libyaml-style parse message for flow mappings.
        "{bad}: invalid test document: expected ',' or '}}' in flow mapping at line 2 column 1\n1 parse-error doc (skipped): {bad}\n",
        bad = bad.display()
    );
    assert_eq!(
        String::from_utf8(out1).unwrap(),
        expected_out,
        "run_tests stdout must match the pinned T2 string"
    );
    assert_eq!(
        String::from_utf8(err1).unwrap(),
        expected_err,
        "run_tests stderr must match the pinned T2 string"
    );
    assert_eq!(
        String::from_utf8(out2).unwrap(),
        expected_out,
        "run_tests_full stdout must match the pinned T2 string"
    );
    assert_eq!(
        String::from_utf8(err2).unwrap(),
        expected_err,
        "run_tests_full stderr must match the pinned T2 string"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn junit_escapes_settle_label() {
    let dir = temp_dir("junit-escapes");
    let path = dir.join("a.test.yaml");
    fs::write(
        &path,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
    bodies:
      - equals: "<a&b>"
"#,
    )
    .expect("write escape doc"); // allow-unwrap
    let report = dir.join("r.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![path],
        junit: Some(report.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    let text = fs::read_to_string(&report).expect("report must exist"); // allow-unwrap
    assert!(
        text.contains("&lt;a&amp;b&gt;"),
        "expected body must be escaped in the failure detail: {text}"
    );
    assert!(text.contains("&lt;"), "escaped angle bracket: {text}");
    assert!(text.contains("&amp;"), "escaped ampersand: {text}");
    assert!(
        !text.contains("<a&b>"),
        "raw unescaped sequence must not appear: {text}"
    );
}

#[test]
fn invalid_glob_config_is_misuse() {
    let args = TestArgs {
        files: vec![PathBuf::from(".")],
        junit: None,
        filter_files: vec!["[".to_string()],
        filter_endpoints: vec![],
        unit: false,
        integration: false,
    };
    let err = config_from_args(&args).expect_err("invalid glob must fail"); // allow-unwrap
    assert!(
        err.contains("invalid --filter-file pattern"),
        "error must name the flag: {err}"
    );
    assert!(err.contains("["), "error must echo the pattern: {err}");
}

#[test]
fn valid_flags_build_config() {
    let args = TestArgs {
        files: vec![PathBuf::from(".")],
        junit: Some(PathBuf::from("r.xml")),
        filter_files: vec!["*.test.yaml".to_string()],
        filter_endpoints: vec!["orders".to_string()],
        unit: false,
        integration: false,
    };
    let config = config_from_args(&args).expect("valid flags must build"); // allow-unwrap
    assert_eq!(config.files, args.files, "files must pass through");
    assert_eq!(config.junit, Some(PathBuf::from("r.xml")));
    assert_eq!(config.filter_files.len(), 1, "one compiled pattern");
    assert_eq!(
        config.filter_files[0].as_str(),
        "*.test.yaml",
        "pattern must compile to the source glob"
    );
    assert_eq!(
        config.filter_endpoints,
        vec!["orders".to_string()],
        "endpoint names must pass through"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn filtered_stdout_matches_direct_run() {
    let dir = temp_dir("filtered-stdout-match");
    let a = write_orders(&dir, "a.test.yaml");
    let b = write_passing(&dir, "b.test.yaml");
    let mut out_filtered = Vec::new();
    let mut err_filtered = Vec::new();
    let config = TestRunConfig {
        files: vec![a.clone(), b.clone()],
        filter_endpoints: vec!["orders".to_string()],
        ..Default::default()
    };
    let summary_filtered = run_tests_full(&config, &mut out_filtered, &mut err_filtered).await;
    let mut out_direct = Vec::new();
    let mut err_direct = Vec::new();
    let summary_direct =
        run_tests(std::slice::from_ref(&a), &mut out_direct, &mut err_direct).await;
    assert_eq!(summary_filtered.exit_code, 0);
    assert_eq!(summary_direct.exit_code, 0);
    assert_eq!(
        out_filtered, out_direct,
        "survivors' stdout must be identical to running them directly"
    );
}

/// Write a document whose route forwards each input to `mock:out`
/// `arrivals` times and expects `minCount`/`maxCount` on it.
fn write_range_doc(dir: &Path, name: &str, arrivals: usize, min: usize, max: usize) -> PathBuf {
    let path = dir.join(name);
    let mut steps = String::new();
    for _ in 0..arrivals {
        steps.push_str("      - to: \"mock:out\"\n");
    }
    fs::write(
        &path,
        format!(
            r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
{steps}inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    minCount: {min}
    maxCount: {max}
"#
        ),
    )
    .expect("write range doc"); // allow-unwrap
    path
}

/// Write a document whose route sends to `mock:out` only when the filter
/// predicate passes (`sends`); the endpoint is created at route-add either
/// way, and `maxCount: 0` is an absence claim over the settled window.
/// `settle` pins an explicit quiet window; `None` leaves the document on
/// the default settling path.
fn write_absence_doc(dir: &Path, name: &str, sends: bool, settle: Option<&str>) -> PathBuf {
    let path = dir.join(name);
    let needle = if sends { "x" } else { "never-sent" };
    let settle_line = match settle {
        Some(raw) => format!("\nsettle: {raw}"),
        None => String::new(),
    };
    fs::write(
        &path,
        format!(
            r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - filter:
          simple: "${{body}} == '{needle}'"
          steps:
            - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    maxCount: 0{settle_line}
"#
        ),
    )
    .expect("write absence doc"); // allow-unwrap
    path
}

#[tokio::test(flavor = "multi_thread")]
async fn range_bound_passes_inside() {
    let dir = temp_dir("range-pass");
    let path = write_range_doc(&dir, "a.test.yaml", 2, 1, 2);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    assert_eq!(summary.passed, 1, "in-range arrivals must pass");
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("PASS"), "out: {out}");
    assert!(out.contains("a.test.yaml#out"), "out: {out}");
    assert!(out.contains("1 passed, 0 failed"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn range_bound_fails_above() {
    let dir = temp_dir("range-fail");
    let path = write_range_doc(&dir, "a.test.yaml", 3, 1, 2);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("MockEndpoint 'out': expected between 1 and 2 exchanges, got 3"),
        "range failure must render the shared bound text: {out}"
    );
}

/// Write the two-mock sequence document: route `direct:start` →
/// `mock:probe-a` → `mock:probe-b` (direct sends are awaited in step
/// order, so arrival order is causal and deterministic — divert-copy
/// probes deliver detached wire-tap copies and would only assert
/// happened order), plus the declared `sequence:` list body
/// (`sequence` renders the YAML list body, e.g.
/// `"mock:probe-a", "mock:probe-b"`).
fn write_seq_doc(dir: &Path, name: &str, sequence: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        format!(
            r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:probe-a"
      - to: "mock:probe-b"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:probe-a:
    count: 1
  mock:probe-b:
    count: 1
sequence: [{sequence}]
"#
        ),
    )
    .expect("write sequence doc"); // allow-unwrap
    path
}

#[tokio::test(flavor = "multi_thread")]
async fn sequence_passes_causally_ordered_sends() {
    let dir = temp_dir("seq-ordered-pass");
    let path = write_seq_doc(&dir, "a.test.yaml", "\"mock:probe-a\", \"mock:probe-b\"");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0, "causally-ordered sequence must pass");
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("0 failed"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sequence_reversed_fails_naming_first_divergence() {
    let dir = temp_dir("seq-reversed-fail");
    let path = write_seq_doc(&dir, "a.test.yaml", "\"mock:probe-b\", \"mock:probe-a\"");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code, 1,
        "reversed sequence must fail as a verdict"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("position 0"), "out: {out}");
    assert!(out.contains("expected probe-b"), "out: {out}");
    assert!(out.contains("got probe-a"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sequence_repeats_and_narrowing() {
    let dir = temp_dir("seq-repeats-noise");
    let path = dir.join("a.test.yaml");
    fs::write(
        &path,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:probe-a"
      - to: "mock:probe-b"
      - to: "mock:probe-a"
      - to: "mock:noise"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:probe-a:
    count: 2
  mock:probe-b:
    count: 1
  mock:noise:
    count: 1
sequence: ["mock:probe-a", "mock:probe-b", "mock:probe-a"]
"#,
    )
    .expect("write repeats doc"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code, 0,
        "repeated entries must match consecutive arrivals; noise arrivals must be ignored"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("0 failed"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sequence_arrivals_run_out_fails_naming_shortage() {
    // Declared sequence lists three arrivals but the two-probe document
    // delivers only two: the third entry must fail naming the missing
    // arrival's position, expected endpoint, and the no-further-arrival
    // marker.
    let dir = temp_dir("seq-shortage");
    let path = write_seq_doc(
        &dir,
        "a.test.yaml",
        "\"mock:probe-a\", \"mock:probe-b\", \"mock:probe-a\"",
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code, 1,
        "a declared arrival with no backing arrival must fail as a verdict"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("position 2"), "out: {out}");
    assert!(out.contains("expected probe-a"), "out: {out}");
    assert!(out.contains("got <no further arrival>"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sequence_extra_arrival_fails_naming_surplus() {
    // The declared sequence is satisfied, but the route sends one extra
    // arrival after the last declared entry: the surplus must fail naming
    // the position, the end-of-sequence marker, and the unexpected arrival.
    // Direct mock: sends (deterministic causal order) with a third
    // probe-a send for the surplus.
    let dir = temp_dir("seq-surplus");
    let path = dir.join("a.test.yaml");
    fs::write(
        &path,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:probe-a"
      - to: "mock:probe-b"
      - to: "mock:probe-a"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:probe-a:
    count: 2
  mock:probe-b:
    count: 1
sequence: ["mock:probe-a", "mock:probe-b"]
"#,
    )
    .expect("write sequence surplus doc"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code, 1,
        "an arrival past the declared sequence must fail as a verdict"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("position 2"), "out: {out}");
    assert!(out.contains("expected <end of sequence>"), "out: {out}");
    assert!(out.contains("got probe-a"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn divert_copy_locked_end_to_end() {
    let dir = temp_dir("divert-copy-lock");
    let path = dir.join("a.test.yaml");
    fs::write(
        &path,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "seda:audit"
      - to: "mock:sink"
  - id: r2
    from: "seda:audit"
    steps:
      - to: "mock:drained"
inputs:
  - to: "direct:start"
    body: "x"
intercepts:
  seda:audit:
    divertCopyTo: "mock:audit"
expects:
  mock:audit:
    count: 1
  mock:drained:
    count: 1
"#,
    )
    .expect("write divert lock doc"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code, 0,
        "divert copy AND real delivery must both hold"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("a.test.yaml#audit"),
        "divert copy must be recorded: {out}"
    );
    assert!(
        out.contains("a.test.yaml#drained"),
        "real seda consumer must receive: {out}"
    );
    assert!(out.contains("2 passed, 0 failed"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn max_count_zero_asserts_absence() {
    let pass_dir = temp_dir("max-zero-pass");
    let default_dir = temp_dir("max-zero-pass-default");
    let fail_dir = temp_dir("max-zero-fail");
    let _guard = CleanupPaths(vec![
        pass_dir.clone(),
        default_dir.clone(),
        fail_dir.clone(),
    ]);

    // No arrival inside the window: the absence claim holds.
    let path = write_absence_doc(&pass_dir, "pass.test.yaml", false, Some("200ms"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code, 0,
        "maxCount 0 with no arrivals must pass"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("PASS"), "out: {out}");
    assert!(out.contains("pass.test.yaml#out"), "out: {out}");

    // Revised spec scenario (settlefix) "maxCount zero asserts absence
    // after settling", notification arm: no explicit `settle:` — the run
    // settles on the in-flight-zero completion notification with no
    // fixed window floor, and the absence claim still holds.
    let path = write_absence_doc(&default_dir, "pass.test.yaml", false, None);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code, 0,
        "maxCount 0 must pass after default notification settling"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("PASS"), "out: {out}");
    assert!(out.contains("pass.test.yaml#out"), "out: {out}");

    // Same-window arrival: the absence claim fails with the at-most text.
    let path = write_absence_doc(&fail_dir, "fail.test.yaml", true, Some("200ms"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("MockEndpoint 'out': expected at most 0 exchanges, got 1"),
        "an arrival must break the maxCount 0 claim: {out}"
    );
}

/// Write a lean document forwarding one input from `direct:in` to
/// `mock:result` (count 1), with an optional explicit `settle:` window.
fn write_lean_result_doc(dir: &Path, name: &str, settle: Option<&str>) -> PathBuf {
    let path = dir.join(name);
    let settle_line = match settle {
        Some(raw) => format!("settle: {raw}\n"),
        None => String::new(),
    };
    fs::write(
        &path,
        format!(
            r#"
routes:
  - id: r1
    from: "direct:in"
    steps:
      - to: "mock:result"
inputs:
  - to: "direct:in"
    body: "x"
expects:
  mock:result:
    count: 1
{settle_line}"#
        ),
    )
    .expect("write lean result doc"); // allow-unwrap
    path
}

/// Write a self-firing timer document: route `timer:{timer_query}` →
/// `mock:result`, no inputs (the route self-starts), `expects count`
/// on `mock:result`.
fn write_timer_result_doc(dir: &Path, name: &str, timer_query: &str, count: usize) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        format!(
            r#"
routes:
  - id: r1
    from: "timer:{timer_query}"
    steps:
      - to: "mock:result"
expects:
  mock:result:
    count: {count}
"#
        ),
    )
    .expect("write timer result doc"); // allow-unwrap
    path
}

/// Write the late-arrival absence document: route
/// `timer:late?period=1000&delay=100&repeatCount=1` → `mock:silent`
/// (exactly one tick, ~100 ms into the run) with `maxCount: 0` on
/// `mock:silent`.
fn write_late_arrival_absence_doc(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        r#"
routes:
  - id: r1
    from: "timer:late?period=1000&delay=100&repeatCount=1"
    steps:
      - to: "mock:silent"
expects:
  mock:silent:
    maxCount: 0
"#,
    )
    .expect("write late-arrival absence doc"); // allow-unwrap
    path
}

/// Spec scenario "lean document settles on the completion notification",
/// driver level: five lean documents in one run must each settle on the
/// in-flight-zero notification with no quiet-window floor — the old
/// sampler's settle windows alone (5 × 250 ms) would exceed the 1250 ms
/// bound, so the bound pins the notification fast path.
#[tokio::test(flavor = "multi_thread")]
async fn lean_batch_settles_without_window_floor() {
    let dir = temp_dir("lean-batch-fast");
    let paths: Vec<PathBuf> = ["a", "b", "c", "d", "e"]
        .iter()
        .map(|tag| write_lean_result_doc(&dir, &format!("{tag}.test.yaml"), None))
        .collect();
    let mut cleanup = paths.clone();
    cleanup.push(dir.clone());
    let _guard = CleanupPaths(cleanup);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: paths,
        ..Default::default()
    };
    let started = Instant::now();
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    let elapsed = started.elapsed();
    assert_eq!(summary.exit_code, 0);
    assert_eq!(summary.passed, 5, "every lean document must pass");
    assert_eq!(summary.failed, 0);
    assert!(
        elapsed < Duration::from_millis(1250),
        "five lean documents must settle on notifications, not 5×250ms windows: {elapsed:?}"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("5 passed, 0 failed"), "out: {out}");
}

/// Spec scenario "existing `settle:` config keeps working as a pure
/// deadline": a lean document declaring `settle: 50ms` still passes —
/// the explicit window caps the completion notification instead of
/// imposing a fixed sleep.
#[tokio::test(flavor = "multi_thread")]
async fn settle_50ms_keeps_working_as_deadline() {
    let dir = temp_dir("settle-50ms-deadline");
    let path = write_lean_result_doc(&dir, "a.test.yaml", Some("50ms"));
    let _guard = CleanupPaths(vec![path.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![path],
        ..Default::default()
    };
    let started = Instant::now();
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    let elapsed = started.elapsed();
    assert_eq!(summary.exit_code, 0);
    assert!(
        elapsed < Duration::from_secs(1),
        "a 50ms settle deadline must not degrade into a fixed sleep: {elapsed:?}"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("a.test.yaml#result"), "out: {out}");
}

/// Spec scenario "timer route settles before assertion": three ticks at
/// 20 ms must all arrive inside the stability window, and the count
/// assertion evaluated after settling must see all three.
#[tokio::test(flavor = "multi_thread")]
async fn timer_route_settles_before_assertion() {
    let dir = temp_dir("timer-settle-assert");
    let path = write_timer_result_doc(&dir, "a.test.yaml", "tick?period=20&repeatCount=3", 3);
    let _guard = CleanupPaths(vec![path.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![path],
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    let out = String::from_utf8(out).unwrap();
    let err = String::from_utf8(err).unwrap();
    assert_eq!(
        summary.exit_code, 0,
        "all three ticks must arrive before the assertion — out: {out} | err: {err}"
    );
    assert!(out.contains("a.test.yaml#result"), "out: {out}");
    assert!(out.contains("1 passed, 0 failed"), "out: {out}");
}

/// Spec scenario "count change resets the quiet window": with a 150 ms
/// period the second tick restarts the 250 ms quiet window, so the run
/// cannot settle before the second fire plus the full quiet window
/// (~400 ms after route start; boot time only adds). The lower bound
/// pins the reset semantics — a sampler anchored at the first arrival
/// would settle earlier.
#[tokio::test(flavor = "multi_thread")]
async fn timer_count_change_resets_window() {
    let dir = temp_dir("timer-reset-window");
    let path = write_timer_result_doc(&dir, "a.test.yaml", "tick?period=150&repeatCount=2", 2);
    let _guard = CleanupPaths(vec![path.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![path],
        ..Default::default()
    };
    let started = Instant::now();
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    let elapsed = started.elapsed();
    let out = String::from_utf8(out).unwrap();
    assert_eq!(summary.exit_code, 0, "both ticks must arrive: {out}");
    assert!(
        elapsed >= Duration::from_millis(400),
        "the second arrival (~150ms) must restart the 250ms quiet window before settle: {elapsed:?}"
    );
    assert!(out.contains("a.test.yaml#result"), "out: {out}");
}

/// Revised spec scenario "maxCount zero asserts absence after settling",
/// late-arrival arm: the single tick fires ~100 ms into the run — inside
/// the settle window — restarting the quiet window; after it quiets, the
/// absence claim must fail with the at-most text at exit 1.
#[tokio::test(flavor = "multi_thread")]
async fn maxcount_zero_late_arrival_fails() {
    let dir = temp_dir("max-zero-late");
    let path = write_late_arrival_absence_doc(&dir, "a.test.yaml");
    let _guard = CleanupPaths(vec![path.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![path],
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    assert_eq!(summary.failed, 1);
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("MockEndpoint 'silent': expected at most 0 exchanges, got 1"),
        "the late tick must break the maxCount 0 claim: {out}"
    );
}

/// Spec scenario "unstable traffic times out at the instability budget",
/// driver level: a 5 ms infinite timer keeps resetting the quiet window
/// until the deadline (route start + quiet + budget ≈ 5.25 s — the fixed
/// SETTLE_DEADLINE makes this an intentionally ~5 s test). The settle
/// verdict must fail the run at exit 1, and the driver prints the
/// `<settle>` FAIL line to STDOUT (verdict-class row, not stderr).
#[tokio::test(flavor = "multi_thread")]
async fn timer_unstable_traffic_times_out_exit_1() {
    // Runs ~5.25s by design: the fixed SETTLE_DEADLINE (5s) budget plus
    // the 250ms default quiet window must elapse before the settle gives
    // up on continuously-arriving traffic.
    let dir = temp_dir("timer-flood-timeout");
    let path = write_timer_result_doc(&dir, "a.test.yaml", "flood?period=5", 1);
    let _guard = CleanupPaths(vec![path.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![path],
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    assert_eq!(
        summary.failed, 1,
        "the <settle> verdict counts as the one failure"
    );
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("#<settle>"), "out: {out}");
    assert!(
        out.contains("settle timeout: traffic did not quiesce within the 5s instability budget"),
        "out: {out}"
    );
}

/// Write a route file whose circuit breaker `open_duration_ms` carries an
/// env placeholder with a 750 ms default.
fn write_cb_route_file(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        r#"
routes:
  - id: cb-route
    from: "direct:start"
    circuit_breaker:
      failure_threshold: 4
      open_duration_ms: ${env:CB_MS:-750}
    steps:
      - to: "mock:out"
"#,
    )
    .expect("write cb route file"); // allow-unwrap
    path
}

/// Write a route file whose `set_header` step carries the given token in
/// its STRING-typed `value` field (the tree-walk typing canon: a
/// substituted leaf keeps string typing, so string positions interpolate).
fn write_string_header_route_file(dir: &Path, name: &str, value_token: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        format!(
            r#"
routes:
  - id: lean-string-route
    from: "direct:start"
    steps:
      - set_header:
          key: lean-key
          value: {value_token}
"#
        ),
    )
    .expect("write string-header route file"); // allow-unwrap
    path
}

/// The `value` source of the route's single `set_header` step — the
/// STRING-typed field the string-position tests observe.
fn header_value(defs: &[camel_core::RouteDefinition]) -> &camel_api::declarative::ValueSourceDef {
    let def = defs.first().expect("route definition present"); // allow-unwrap
    def.steps()
        .iter()
        .find_map(|step| match step {
            camel_core::BuilderStep::DeclarativeSetHeader { value, .. } => Some(value),
            _ => None,
        })
        .expect("set_header step present") // allow-unwrap
}

/// Write a document referencing a route file via `routeFiles`, with a
/// trivial expectation (`direct:start` → `mock:out`, count 1).
fn write_route_files_doc(dir: &Path, name: &str, route_file: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        format!(
            r#"
routeFiles:
  - {route_file}
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#
        ),
    )
    .expect("write routeFiles doc"); // allow-unwrap
    path
}

/// Parse a `.test.yaml` document from disk for runner-level assertions.
/// Relative `jsonSchema` paths resolve against the document's directory
/// (every call site passes a tempdir-joined path, so `parent()` is `Some`).
fn parse_doc_at(path: &Path) -> document::TestDocument {
    let text = fs::read_to_string(path).expect("read test document"); // allow-unwrap
    let doc_dir = path.parent().unwrap_or(std::path::Path::new("."));
    document::parse_test_document_at(&text, doc_dir).expect("parse test document") // allow-unwrap
}

/// File routes under the LEAN runner load through the same tree-walk-first
/// loader `camel run` uses, so a placeholder on a STRING-typed field
/// (`set_header.value`) interpolates to its `:-default` and the route loads.
#[tokio::test(flavor = "multi_thread")]
async fn lean_file_route_string_placeholder_loads() {
    let dir = temp_dir("lean-file-string");
    let route = write_string_header_route_file(&dir, "string.routes.yaml", "${env:LEAN_T:-hello}");
    let doc_path = write_route_files_doc(&dir, "a.test.yaml", "string.routes.yaml");
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    assert_eq!(
        header_value(&defs),
        &camel_api::declarative::ValueSourceDef::Literal(serde_json::Value::String(
            "hello".to_string()
        )),
        "string-position placeholder must carry the interpolated default"
    );
}

/// A placeholder on the integer-typed `circuit_breaker.open_duration_ms`
/// loads through the loader's typed probe — the file forms share the
/// `camel_dsl::load_from_file_with_env` seam with `camel run` (boot
/// parity: LEAN accepts exactly what the boot path accepts), so the
/// route loads with the `:-default` coerced to `open_duration_ms == 750`.
#[tokio::test(flavor = "multi_thread")]
async fn lean_file_route_int_placeholder_loads() {
    let dir = temp_dir("lean-file-int");
    let route = write_cb_route_file(&dir, "cb.routes.yaml");
    let doc_path = write_route_files_doc(&dir, "a.test.yaml", "cb.routes.yaml");
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    let cb = defs
        .first()
        .expect("route definition present") // allow-unwrap
        .circuit_breaker_config()
        .expect("circuit breaker config present"); // allow-unwrap
    assert_eq!(
        cb.open_duration,
        std::time::Duration::from_millis(750),
        "int-position placeholder must load via the typed probe"
    );
}

/// Inline `routes:` go through the same tree-walk-first interpolation as
/// the file forms (boot parity), so a placeholder on the STRING-typed
/// `set_header.value` field interpolates and the routes parse.
#[tokio::test(flavor = "multi_thread")]
async fn lean_inline_routes_string_placeholder_loads() {
    let dir = temp_dir("lean-inline-string");
    let doc_path = dir.join("a.test.yaml");
    fs::write(
        &doc_path,
        r#"
routes:
  - id: p-route
    from: "direct:start"
    steps:
      - set_header:
          key: k
          value: ${env:P:-one}
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    )
    .expect("write inline doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    assert_eq!(
        header_value(&defs),
        &camel_api::declarative::ValueSourceDef::Literal(serde_json::Value::String(
            "one".to_string()
        )),
        "inline string-position placeholder must interpolate"
    );
}

/// An inline `routes:` block carrying a placeholder on the integer-typed
/// `circuit_breaker.open_duration_ms` loads through the same typed seam
/// as the file forms (boot parity): the runner's inline branch feeds the
/// `camel_dsl::parse_routes_with_env` seam, so the loader's typed probe
/// coerces the whole-scalar leaf and the route loads with
/// `open_duration_ms == 750` (the only test that pins the inline branch
/// to the typed seam instead of the legacy text splice).
#[tokio::test(flavor = "multi_thread")]
async fn lean_inline_routes_int_placeholder_loads() {
    let dir = temp_dir("lean-inline-int");
    let doc_path = dir.join("a.test.yaml");
    fs::write(
        &doc_path,
        r#"
routes:
  - id: cb-route
    from: "direct:start"
    circuit_breaker:
      failure_threshold: 4
      open_duration_ms: ${env:CB_MS:-750}
    steps:
      - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    )
    .expect("write inline cb doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    let cb = defs
        .first()
        .expect("route definition present") // allow-unwrap
        .circuit_breaker_config()
        .expect("circuit breaker config present"); // allow-unwrap
    assert_eq!(
        cb.open_duration,
        std::time::Duration::from_millis(750),
        "inline int-position placeholder must load via the typed probe"
    );
}

/// An unresolved no-default placeholder on a STRING-typed field fails the
/// document with the boot-parity wording (variable name + lowercase
/// `not set`), never a serde type error.
#[tokio::test(flavor = "multi_thread")]
async fn lean_unset_no_default_doc_error_names_var() {
    let dir = temp_dir("lean-unset");
    let route = write_string_header_route_file(&dir, "unset.routes.yaml", "${env:LEAN_UNDEF_xyz}");
    let doc_path = write_route_files_doc(&dir, "a.test.yaml", "unset.routes.yaml");
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    let err = match runner::load_routes(&doc, &dir).await {
        Ok(_) => panic!("unset no-default placeholder must fail the document"),
        Err(e) => e,
    };
    assert!(err.contains("LEAN_UNDEF_xyz"), "err: {err}");
    assert!(err.contains("not set"), "err: {err}");
    assert!(
        !err.contains("invalid type"),
        "failure must not be a serde type error: {err}"
    );
}

/// The default-only lookup is hermetic: an ambient `LEAN_T` value present
/// in the process environment must not influence the resolved string
/// default.
#[tokio::test(flavor = "multi_thread")]
async fn lean_ignores_ambient_env() {
    let dir = temp_dir("lean-ambient");
    let route = write_string_header_route_file(&dir, "ambient.routes.yaml", "${env:LEAN_T:-hello}");
    let doc_path = write_route_files_doc(&dir, "a.test.yaml", "ambient.routes.yaml");
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    // The guard restores the prior value on drop, so a panicking
    // assertion cannot leak the ambient value into other tests.
    let _env = EnvGuard::set("LEAN_T", "ambient");
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    assert_eq!(
        header_value(&defs),
        &camel_api::declarative::ValueSourceDef::Literal(serde_json::Value::String(
            "hello".to_string()
        )),
        "default must win over the ambient value"
    );
}

/// The document `env:` map steers the file-route lookup (rc-l7m7t): the
/// `set_header.value` placeholder resolves to the fixture value `docval`
/// first, the `:-default` only as fallback. `set_header.value` is the
/// real string-typed field the spec's `title` placeholder lands on.
#[tokio::test(flavor = "multi_thread")]
async fn doc_env_steers_file_route_field() {
    let dir = temp_dir("doc-env-file");
    let route = write_string_header_route_file(&dir, "docenv.routes.yaml", "${env:LEAN_T:-hello}");
    let doc_path = dir.join("a.test.yaml");
    fs::write(
        &doc_path,
        r#"
env:
  LEAN_T: docval
routeFiles:
  - docenv.routes.yaml
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    )
    .expect("write doc-env routeFiles doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    assert_eq!(
        header_value(&defs),
        &camel_api::declarative::ValueSourceDef::Literal(serde_json::Value::String(
            "docval".to_string()
        )),
        "document env value must win over the inline default"
    );
}

/// The document `env:` map also feeds the inline-`routes:` seam: the
/// `${env:P:-one}` placeholder resolves to the fixture value `two`.
#[tokio::test(flavor = "multi_thread")]
async fn doc_env_steers_inline_routes_field() {
    let dir = temp_dir("doc-env-inline");
    let doc_path = dir.join("a.test.yaml");
    fs::write(
        &doc_path,
        r#"
env:
  P: two
routes:
  - id: p-route
    from: "direct:start"
    steps:
      - set_header:
          key: k
          value: ${env:P:-one}
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    )
    .expect("write doc-env inline doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    assert_eq!(
        header_value(&defs),
        &camel_api::declarative::ValueSourceDef::Literal(serde_json::Value::String(
            "two".to_string()
        )),
        "inline placeholder must resolve from the document env"
    );
}

/// A no-default placeholder resolves from the document `env:` map alone —
/// no unresolved-variable error when the fixture supplies the value.
#[tokio::test(flavor = "multi_thread")]
async fn doc_env_no_default_resolves() {
    let dir = temp_dir("doc-env-no-default");
    let route = write_string_header_route_file(&dir, "nodefault.routes.yaml", "${env:LEAN_DEF}");
    let doc_path = dir.join("a.test.yaml");
    fs::write(
        &doc_path,
        r#"
env:
  LEAN_DEF: supplied
routeFiles:
  - nodefault.routes.yaml
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    )
    .expect("write doc-env no-default doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    assert_eq!(
        header_value(&defs),
        &camel_api::declarative::ValueSourceDef::Literal(serde_json::Value::String(
            "supplied".to_string()
        )),
        "no-default placeholder must resolve from the document env"
    );
}

/// Typing semantics follow boot when the document env map supplies the
/// value: the int-typed `circuit_breaker.open_duration_ms` placeholder
/// loads through the loader's typed probe with the document env value,
/// exactly as `camel run` accepts the same file (boot parity), so the
/// route loads with `open_duration_ms == 500`.
#[tokio::test(flavor = "multi_thread")]
async fn doc_env_int_position_loads_via_probe() {
    let dir = temp_dir("doc-env-int");
    let route = write_cb_route_file(&dir, "cb.routes.yaml");
    let doc_path = dir.join("a.test.yaml");
    fs::write(
        &doc_path,
        r#"
env:
  CB_MS: "500"
routeFiles:
  - cb.routes.yaml
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    )
    .expect("write doc-env int doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    let cb = defs
        .first()
        .expect("route definition present") // allow-unwrap
        .circuit_breaker_config()
        .expect("circuit breaker config present"); // allow-unwrap
    assert_eq!(
        cb.open_duration,
        std::time::Duration::from_millis(500),
        "document env value must flow through the same probe (boot parity)"
    );
}

/// Fixture values are data, never re-scanned: the env value carrying
/// placeholder-shaped text lands in the route verbatim, with no second
/// interpolation pass over it.
#[tokio::test(flavor = "multi_thread")]
async fn env_value_never_interpolated_route() {
    let dir = temp_dir("env-value-verbatim");
    let route = write_string_header_route_file(&dir, "verbatim.routes.yaml", "${env:A:-d}");
    let doc_path = dir.join("a.test.yaml");
    fs::write(
        &doc_path,
        r#"
env:
  A: "${env:B:-x}literal"
routeFiles:
  - verbatim.routes.yaml
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    )
    .expect("write verbatim doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    assert_eq!(
        header_value(&defs),
        &camel_api::declarative::ValueSourceDef::Expression(
            camel_api::declarative::LanguageExpressionDef {
                language: "simple".to_string(),
                source: "${env:B:-x}literal".to_string(),
            }
        ),
        "fixture value text must land verbatim as a simple template, never re-interpolated"
    );
}

/// The steering scenario end to end (rc-l7m7t): the document env map
/// resolves BOTH the doc-side `repositories.cache` stub key (parse-time
/// identifier pass) and the route-side `cache.repository` reference (the
/// file-route lookup this task threads) to the same fixture value
/// `faststub`, so the stub registers and the cache step binds to it. The
/// tier derivation is asserted directly: the env-map-present document
/// provably stays unit (LEAN) tier.
#[tokio::test(flavor = "multi_thread")]
async fn steering_repository_e2e() {
    let dir = temp_dir("steering-repo");
    let route = dir.join("cache.routes.yaml");
    fs::write(
        &route,
        r#"
routes:
  - id: cache-route
    from: "direct:start"
    steps:
      - cache:
          repository: "${env:CACHE_REPO_NAME:-persistent}"
          key: k
          on_miss:
            - to: "mock:out"
"#,
    )
    .expect("write steering cache route file"); // allow-unwrap
    let doc_path = dir.join("a.test.yaml");
    fs::write(
        &doc_path,
        r#"
env:
  CACHE_REPO_NAME: faststub
routeFiles:
  - cache.routes.yaml
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
repositories:
  cache:
    "${env:CACHE_REPO_NAME:-persistent}": memory
"#,
    )
    .expect("write steering doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    let doc = parse_doc_at(&doc_path);
    // Doc side: the parse-time identifier pass resolved the stub key.
    let cache = doc
        .repositories
        .as_ref()
        .and_then(|repos| repos.cache.as_ref())
        .expect("cache stubs present"); // allow-unwrap
    assert_eq!(cache.len(), 1, "exactly one stub key: {cache:?}");
    assert!(
        cache.contains_key("faststub"),
        "stub key must resolve via doc env: {cache:?}"
    );
    // Route side: the file-route lookup resolved the cache step's
    // repository reference to the same fixture value.
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("route load must succeed: {e}"),
    };
    let repository = defs
        .first()
        .expect("route definition present") // allow-unwrap
        .steps()
        .iter()
        .find_map(|step| match step {
            camel_core::BuilderStep::Cache { repository, .. } => repository.as_ref(),
            _ => None,
        })
        .expect("cache step present"); // allow-unwrap
    assert_eq!(
        repository, "faststub",
        "route-side reference must resolve via doc env"
    );
    // The env-map-present document provably stays unit tier.
    assert!(
        matches!(unit_tier(&doc, &defs), Tier::Lean),
        "env-map-present document must stay LEAN tier"
    );
    // End to end: the driver registers the stub under the resolved name
    // and the route's cache step resolves against it — no registration
    // error, run green.
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[doc_path], &mut out, &mut err).await;
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert_eq!(
        summary.exit_code,
        0,
        "steered repository run must pass — out: {out} | err: {}",
        String::from_utf8_lossy(&err)
    );
}

/// Regression pin for the added env layer: a variable present ONLY in the
/// process environment stays unresolved — ambient is never a resolution
/// source, with or without a document env map.
#[tokio::test(flavor = "multi_thread")]
async fn ambient_only_stays_unresolved() {
    let dir = temp_dir("ambient-only");
    let route =
        write_string_header_route_file(&dir, "ambient-only.routes.yaml", "${env:AMBIENT_ONLY}");
    let doc_path = write_route_files_doc(&dir, "a.test.yaml", "ambient-only.routes.yaml");
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    // The guard restores the prior value on drop, so a panicking
    // assertion cannot leak the ambient value into other tests.
    let _env = EnvGuard::set("AMBIENT_ONLY", "ambient");
    let doc = parse_doc_at(&doc_path);
    let err = match runner::load_routes(&doc, &dir).await {
        Ok(_) => panic!("ambient-only variable must stay unresolved"),
        Err(e) => e,
    };
    assert!(err.contains("AMBIENT_ONLY"), "err: {err}");
    assert!(err.contains("not set"), "err: {err}");
}

/// The pilot pattern (validate-partner-self-declare task 2): a proxy
/// route dials an upstream with a varying query, and the document's
/// ONLY partner reference is the validate action's object-form
/// self-declaration (`provisioning: harness` + `bindVar: UPSTREAM`) —
/// no sacrificial `receive` anywhere. The driver wires the validate
/// ref like a send/receive ref, the scripted harness partner binds,
/// the env tier folds `UPSTREAM -> http://<bound>` in (harness tier
/// wins over the document env), and the route's `${env:UPSTREAM}`
/// interpolates the bound listener at boot — the route file precedent
/// is the flagship retry fixture (`${env:PARTNER_URL}/order`), and the
/// loopback dial needs the `[components.http] allow_internal` opt-in
/// the same fixture declares.
#[cfg(feature = "integration-http")]
#[tokio::test(flavor = "multi_thread")]
async fn validate_only_partner_proxies_varying_query() {
    let dir = temp_dir("validate-only-partner");
    let camel_toml = dir.join("Camel.toml");
    fs::write(
        &camel_toml,
        "log_level = \"info\"\n\n[components.http]\nallow_internal = true\n",
    )
    .expect("write Camel.toml"); // allow-unwrap
    let routes = dir.join("routes.yaml");
    fs::write(
        &routes,
        r#"routes:
  - id: tile-proxy
    from: direct:start
    steps:
      - to: ${env:UPSTREAM}/tiles?bbox=1.2
"#,
    )
    .expect("write routes.yaml"); // allow-unwrap
    let path = dir.join("a.test.yaml");
    fs::write(
        &path,
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
- validate:
    target:
      partner:
        endpoint: http://upstream/tiles
        provisioning: harness
        bindVar: UPSTREAM
    expectation: {count: 1}
    deadline: 5s
partners:
  http://upstream/tiles:
  # The script matches the path-with-query as received
  # (`HttpWireRequest::path` keeps query bytes), so the pass proves the
  # varying query dialed the upstream verbatim.
  - path: /tiles?bbox=1.2
    response:
      status: 200
      body: tile
"#,
    )
    .expect("write scenario doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![camel_toml, routes, path.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert_eq!(
        summary.exit_code,
        0,
        "the validate-only partner run must pass — out: {out} | err: {}",
        String::from_utf8_lossy(&err)
    );
    assert!(out.contains("PASS"), "out: {out}");
    assert!(
        out.contains("scenario[1] validate"),
        "the validate action must run and pass: {out}"
    );
}

/// Spec scenario "no-default identifier fails naming the variable at exit
/// 2", driver level: a document whose `repositories.cache` key carries a
/// no-default `${env:NO_SUCH_VAR}` placeholder fails document validation —
/// the driver reports the parse-error class (exit 2) on stderr, naming the
/// variable.
#[tokio::test(flavor = "multi_thread")]
async fn env_unresolved_identifier_exits_2() {
    let dir = temp_dir("env-unresolved");
    let path = dir.join("a.test.yaml");
    fs::write(
        &path,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
repositories:
  cache:
    "${env:NO_SUCH_VAR}": memory
"#,
    )
    .expect("write env-unresolved doc"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let err = String::from_utf8(err).unwrap();
    assert!(
        err.contains("NO_SUCH_VAR"),
        "err must name the unresolved variable: {err}"
    );
}

/// Write a route file whose single route steps through `wasm:` — a
/// component outside the lean registry (ADR-0064) — then `mock:result`.
/// No wasm guest file is needed: the lean registry misses before any
/// file resolution.
fn write_wasm_route_file(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "wasm:echo.wasm"
      - to: "mock:result"
"#,
    )
    .expect("write wasm route file"); // allow-unwrap
    path
}

/// Write a unit document referencing the `wasm:` route file via
/// `routeFiles`, with one `direct:start` input and `mock:result` count 1.
fn write_wasm_doc(dir: &Path, name: &str, route_file: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        format!(
            r#"
routeFiles:
  - {route_file}
inputs:
  - to: "direct:start"
    body: "hi"
expects:
  mock:result:
    count: 1
"#
        ),
    )
    .expect("write wasm unit doc"); // allow-unwrap
    path
}

/// Spec scenario "full-derived unit document annotates full* with
/// advisory": the annotation tells the truth (`full*` — derived FULL,
/// executed on the lean boot) and one stderr advisory names the lean
/// registry before the run.
#[tokio::test(flavor = "multi_thread")]
async fn unit_wasm_doc_annotates_full_star_with_advisory() {
    let dir = temp_dir("unit-wasm-star");
    let route = write_wasm_route_file(&dir, "route.yaml");
    let doc_path = write_wasm_doc(&dir, "doc.test.yaml", "route.yaml");
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    let config = TestRunConfig {
        files: vec![doc_path],
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    let out = String::from_utf8(out).unwrap();
    let err = String::from_utf8(err).unwrap();
    assert!(out.contains("doc.test.yaml [full*]\n"), "out: {out}");
    assert!(err.contains("R-UNIT-FULL:"), "err: {err}");
    assert!(
        err.contains("direct, log, mock, seda, timer"),
        "advisory must name the lean registry: {err}"
    );
    assert_eq!(
        summary.exit_code, 2,
        "the lean-registry miss is a document-level failure: out: {out} err: {err}"
    );
}

/// Spec scenario "lean registry miss is actionable": the reported
/// doc-error names the missing component AND the lean registry AND the
/// scenario alternative in one string — never a bare
/// `Component not found: wasm`.
#[tokio::test(flavor = "multi_thread")]
async fn unit_wasm_failure_names_lean_registry_and_alternative() {
    let dir = temp_dir("unit-wasm-hint");
    let route = write_wasm_route_file(&dir, "route.yaml");
    let doc_path = write_wasm_doc(&dir, "doc.test.yaml", "route.yaml");
    let _guard = CleanupPaths(vec![route, doc_path.clone(), dir.clone()]);
    let config = TestRunConfig {
        files: vec![doc_path],
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let _summary = run_tests_full(&config, &mut out, &mut err).await;
    let err = String::from_utf8(err).unwrap();
    let line = err
        .lines()
        .find(|line| line.contains("Component not found: wasm"))
        .expect("doc-error line naming the missing component"); // allow-unwrap
    assert!(
        line.contains("lean registry") && line.contains("scenario document"),
        "doc-error must carry the appended hint in one string: {line}"
    );
}

/// Regression guard: a lean-derived document keeps the `[lean]`
/// annotation exactly and writes no `R-UNIT-FULL` advisory.
#[tokio::test(flavor = "multi_thread")]
async fn lean_doc_annotation_stays_lean() {
    let dir = temp_dir("lean-star-regression");
    let doc_path = write_passing(&dir, "doc.test.yaml");
    let _guard = CleanupPaths(vec![doc_path.clone(), dir.clone()]);
    let config = TestRunConfig {
        files: vec![doc_path],
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    let out = String::from_utf8(out).unwrap();
    let err = String::from_utf8(err).unwrap();
    assert!(out.contains("doc.test.yaml [lean]\n"), "out: {out}");
    assert!(!err.contains("R-UNIT-FULL"), "err: {err}");
}

// ---------------------------------------------------------------------------
// Document namespaces (scenario-namespaces task 5.1): run id, ordinals,
// discovery cap, and the harness-env fold, exercised through the driver
// seams `namespace_ordinals` / `mint_scenario_namespaces` and
// `scenario::harness_env_bindings`.
// ---------------------------------------------------------------------------

/// Write a minimal scenario document declaring one namespace binding
/// (`bindVar: ns` → `base`).
fn write_namespace_scenario(dir: &Path, name: &str, base: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(
        &path,
        format!(
            r#"
routeFiles: [routes.yaml]
namespaces:
  - bindVar: ns
    base: {base}
scenario:
  - sleep:
      duration: 1ms
"#
        ),
    )
    .expect("write namespace scenario doc"); // allow-unwrap
    path
}

/// Parse a document and return its scenario half (panics for a unit doc).
fn parse_scenario(path: &Path) -> camel_integration_test::ScenarioDocument {
    let text = fs::read_to_string(path).expect("read scenario doc"); // allow-unwrap
    match super::document::parse_document(path, &text).expect("parse scenario doc") {
        // allow-unwrap
        super::document::ParsedDocument::Scenario(doc) => *doc,
        super::document::ParsedDocument::Unit(_) => {
            panic!("{} is not a scenario doc", path.display())
        }
    }
}

/// Extract the `RUN` and `ORD` segments of a minted namespace
/// (`BASE~it~RUN~ORD~`).
fn mint_segments(value: &str) -> (String, String) {
    let (_, rest) = value.split_once("~it~").expect("mint marker"); // allow-unwrap
    let (run, rest) = rest.split_once('~').expect("run terminator"); // allow-unwrap
    let ordinal = rest.strip_suffix('~').expect("trailing mint terminator"); // allow-unwrap
    (run.to_string(), ordinal.to_string())
}

/// Two discovered documents of one invocation share the identical 8-hex
/// run segment and differ only in their zero-padded ordinal.
#[tokio::test(flavor = "multi_thread")]
async fn namespace_run_id_is_per_invocation() {
    let dir = temp_dir("ns-run-id");
    let a = write_namespace_scenario(&dir, "a.test.yaml", "iso");
    let b = write_namespace_scenario(&dir, "b.test.yaml", "iso");
    let _guard = CleanupPaths(vec![a.clone(), b.clone(), dir.clone()]);

    let documents = vec![a.clone(), b.clone()];
    let ordinals = namespace_ordinals(&documents).expect("ordinals under the cap"); // allow-unwrap
    let lookup = ordinal_map(&ordinals);
    // ONE run id for the whole invocation.
    let run_id = camel_integration_test::namespace::generate_run_id();

    let mut docs = Vec::new();
    for path in &documents {
        let mut doc = parse_scenario(path);
        mint_scenario_namespaces(&mut doc, path, &run_id, &lookup).expect("mint must succeed"); // allow-unwrap
        docs.push(doc);
    }

    let value_a = docs[0].minted_namespaces.get("ns").expect("a mint"); // allow-unwrap
    let value_b = docs[1].minted_namespaces.get("ns").expect("b mint"); // allow-unwrap
    let (run_a, ord_a) = mint_segments(value_a);
    let (run_b, ord_b) = mint_segments(value_b);
    assert_eq!(run_a, run_id, "the mint carries the invocation run id");
    assert_eq!(run_b, run_id, "both documents share the invocation run id");
    assert_eq!(run_a.len(), 8, "the run segment is eight hex characters");
    assert!(
        run_a.bytes().all(|b| b.is_ascii_hexdigit()),
        "run segment: {run_a}"
    );
    assert_eq!(ord_a, "0001", "a is first in the discovered list");
    assert_eq!(ord_b, "0002", "b is second in the discovered list");
    assert_ne!(value_a, value_b, "ordinals keep the mints distinct");
}

/// Ordinals come from the byte-sorted discovered list, never from the
/// execution (CLI argument) order; the input slice is left untouched.
#[test]
fn ordinal_assignment_ignores_execution_order() {
    let root = tempfile::tempdir().expect("create root"); // allow-unwrap
    let a_dir = root.path().join("a_dir");
    fs::create_dir_all(&a_dir).expect("create a_dir"); // allow-unwrap
    let sorted_first = a_dir.join("a.test.yaml");
    fs::write(&sorted_first, "").expect("write a_dir doc"); // allow-unwrap
    let sorted_last = root.path().join("z_standalone.test.yaml");
    fs::write(&sorted_last, "").expect("write standalone doc"); // allow-unwrap

    // CLI order: the named file FIRST, the directory SECOND — the reverse
    // of the byte order of the discovered list.
    let (documents, _explicit, errors) = expand_test_paths(&[sorted_last.clone(), a_dir.clone()]);
    assert!(errors.is_empty(), "errors: {errors:?}");
    assert_eq!(
        documents,
        vec![sorted_last.clone(), sorted_first.clone()],
        "execution order keeps CLI argument order"
    );
    let execution_order = documents.clone();

    let ordinals = namespace_ordinals(&documents).expect("ordinals under the cap"); // allow-unwrap
    assert_eq!(
        ordinals,
        vec![(sorted_first.clone(), 1), (sorted_last.clone(), 2)],
        "ordinals follow the byte-sorted discovered list"
    );
    assert_eq!(
        documents, execution_order,
        "ordinal assignment must not reorder the execution list"
    );
}

/// More than 9999 discovered documents is a load error naming the count.
#[test]
fn discovery_cap_errors_at_10000() {
    let documents: Vec<PathBuf> = (0..10_001)
        .map(|index| PathBuf::from(format!("doc{index}.test.yaml")))
        .collect();
    let err = namespace_ordinals(&documents).expect_err("10001 documents must exceed the cap"); // allow-unwrap
    assert!(
        err.contains("10001"),
        "error must name the discovered count: {err}"
    );
}

/// The driver-entry half of the cap: a directory argument expanding past
/// the cap fails the whole run before any document is read. Empty stubs
/// suffice — the cap check runs ahead of document parsing.
#[tokio::test(flavor = "multi_thread")]
async fn discovery_cap_driver_entry_exits_two() {
    let dir = temp_dir("discovery-cap-driver");
    let _guard = CleanupPaths(vec![dir.clone()]);
    for index in 0..10_001 {
        fs::write(dir.join(format!("doc{index}.test.yaml")), "").expect("write stub doc"); // allow-unwrap
    }
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![dir.clone()],
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2, "the cap is a load error: exit 2");
    assert_eq!(summary.passed, 0, "no document may be executed");
    assert_eq!(summary.failed, 0, "no document may be executed");
    assert!(
        summary.parse_errors >= 1,
        "the cap must count as a parse-class entry"
    );
    let err = String::from_utf8(err).unwrap();
    assert!(
        err.contains("10001"),
        "error must name the discovered count: {err}"
    );
}

/// A directly-constructed scenario document with a harness mint for `ns`
/// and a colliding probe in the document env map.
fn doc_with_mint(ns_mint: &str, env_ns: &str) -> camel_integration_test::ScenarioDocument {
    use camel_integration_test::{RouteSource, ScenarioDocument};
    use std::collections::BTreeMap;
    ScenarioDocument {
        source_path: PathBuf::new(),
        route_source: RouteSource::RouteFiles(Vec::new()),
        scenario: Vec::new(),
        finally: None,
        partners: None,
        env: Some(BTreeMap::from([("ns".to_string(), env_ns.to_string())])),
        env_passthrough: None,
        profile: None,
        send_deadline: None,
        inbound: None,
        logs: None,
        namespaces: Vec::new(),
        minted_namespaces: BTreeMap::from([("ns".to_string(), ns_mint.to_string())]),
    }
}

/// The full-boot harness env tier folds the mints over the partner
/// bindVars, and the layered env resolves the mint with harness
/// precedence over a colliding document-env probe.
#[test]
fn mint_visible_to_env_layer() {
    use camel_integration_test::LayeredEnv;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    let mint = "iso~it~3f9a1c0e~0001~";
    let doc = doc_with_mint(mint, "doc-value");
    let partners = BTreeMap::from([("p1".to_string(), "http://127.0.0.1:9".to_string())]);

    let harness = super::scenario::harness_env_bindings(partners, &doc);
    assert_eq!(
        harness.get("ns").map(String::as_str),
        Some(mint),
        "the mint must land in the harness tier"
    );
    assert_eq!(
        harness.get("p1").map(String::as_str),
        Some("http://127.0.0.1:9"),
        "partner bindVars survive the fold"
    );

    let no_ambient: camel_integration_test::AmbientLookup = Arc::new(|_: &str| None);
    let env = LayeredEnv::new(
        doc.env.clone().unwrap_or_default(),
        harness,
        Vec::new(),
        no_ambient,
    );
    assert_eq!(
        env.lookup("ns").as_deref(),
        Some(mint),
        "harness precedence must win over the colliding doc-env probe"
    );
}

/// Write a reply-assertion document plus the `reply.schema.json` fixture
/// (an object requiring a string `id`) in `dir`. The route replaces the
/// input body with `reply_body` before the reply is captured, so the
/// `expectReply.body` assertion evaluates the value the route produced.
fn write_reply_schema_doc(dir: &Path, name: &str, reply_body: &str, expectation: &str) -> PathBuf {
    fs::write(
        dir.join("reply.schema.json"),
        r#"{"type":"object","required":["id"],"properties":{"id":{"type":"string"}}}"#,
    )
    .expect("write reply schema fixture"); // allow-unwrap
    let body = serde_json::to_string(reply_body).expect("render reply body as YAML string"); // allow-unwrap
    let path = dir.join(name);
    fs::write(
        &path,
        format!(
            r#"
routes:
  - id: r1
    from: "direct:in"
    steps:
      - set_body:
          value: {body}
      - to: "mock:out"
inputs:
  - to: "direct:in"
    body: "x"
    expectReply:
      body:
        {expectation}
expects:
  mock:out:
    count: 1
"#
        ),
    )
    .expect("write reply document"); // allow-unwrap
    path
}

/// Run a reply document through the public runner and return the
/// `reply[0] direct:` row's outcome — the row the driver prints.
async fn reply_outcome(dir: &Path, doc_path: &Path) -> Result<(), String> {
    let doc = parse_doc_at(doc_path);
    let (result, _mock) = runner::run_test_doc(&doc, dir).await;
    assert!(
        result.doc_error.is_none(),
        "document must run without a doc error: {:?}",
        result.doc_error
    );
    result
        .endpoint_results
        .iter()
        .find(|row| row.endpoint.starts_with("reply[0] direct:"))
        .map(|row| row.outcome.clone())
        .expect("a reply[0] direct: row must be present") // allow-unwrap
}

/// A reply conforming to `expectReply.body.jsonSchema` passes; the fixture
/// schema resolves relative to the document's directory.
#[tokio::test(flavor = "multi_thread")]
async fn reply_json_schema_conforming_reply_passes() {
    let dir = temp_dir("reply-schema-pass");
    let doc_path = write_reply_schema_doc(
        &dir,
        "a.test.yaml",
        r#"{"id":"r-1"}"#,
        "jsonSchema: {path: reply.schema.json}",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let outcome = reply_outcome(&dir, &doc_path).await;
    assert!(outcome.is_ok(), "conforming reply must pass: {outcome:?}");
}

/// A schema-violating reply fails with the first violation appended to the
/// reply-body mismatch message (`{message} at {instance_path}`).
#[tokio::test(flavor = "multi_thread")]
async fn reply_json_schema_violating_reply_fails_with_violation() {
    let dir = temp_dir("reply-schema-violation");
    let doc_path = write_reply_schema_doc(
        &dir,
        "a.test.yaml",
        "{}",
        "jsonSchema: {path: reply.schema.json}",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let outcome = reply_outcome(&dir, &doc_path).await;
    let msg = outcome.expect_err("a schema-violating reply must fail"); // allow-unwrap
    assert!(
        msg.contains("reply body mismatch"),
        "failure must keep the mismatch prefix: {msg}"
    );
    assert!(
        msg.contains("jsonSchema"),
        "failure must name the matcher: {msg}"
    );
    assert!(
        msg.contains("reply.schema.json"),
        "failure must name the schema path: {msg}"
    );
    assert!(
        msg.contains(" at "),
        "failure must carry `{{message}} at {{instance_path}}`: {msg}"
    );
}

/// A non-JSON reply fails with the shape note (no schema evaluation).
#[tokio::test(flavor = "multi_thread")]
async fn reply_json_schema_non_json_reply_fails_with_shape_note() {
    let dir = temp_dir("reply-schema-shape");
    let doc_path = write_reply_schema_doc(
        &dir,
        "a.test.yaml",
        "not json",
        "jsonSchema: {path: reply.schema.json}",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let outcome = reply_outcome(&dir, &doc_path).await;
    let msg = outcome.expect_err("a non-JSON reply must fail"); // allow-unwrap
    assert!(
        msg.contains("reply body mismatch"),
        "failure must keep the mismatch prefix: {msg}"
    );
    assert!(
        msg.contains("reply.schema.json"),
        "failure must name the schema path: {msg}"
    );
    assert!(
        msg.contains("body is not JSON"),
        "failure must carry the shape note: {msg}"
    );
}

/// `jsonSubset` reply assertions are untouched by the schema note: a
/// matching subset passes and a non-matching reply fails.
#[tokio::test(flavor = "multi_thread")]
async fn reply_json_subset_unchanged() {
    let pass_dir = temp_dir("reply-subset-pass");
    let pass_doc = write_reply_schema_doc(
        &pass_dir,
        "a.test.yaml",
        r#"{"id":"r-1"}"#,
        r#"jsonSubset: {id: "r-1"}"#,
    );
    let fail_dir = temp_dir("reply-subset-fail");
    let fail_doc = write_reply_schema_doc(
        &fail_dir,
        "a.test.yaml",
        r#"{"id":"other"}"#,
        r#"jsonSubset: {id: "r-1"}"#,
    );
    let _guard = CleanupPaths(vec![pass_dir.clone(), fail_dir.clone()]);
    let pass = reply_outcome(&pass_dir, &pass_doc).await;
    assert!(
        pass.is_ok(),
        "matching jsonSubset reply must pass: {pass:?}"
    );
    let fail = reply_outcome(&fail_dir, &fail_doc).await;
    assert!(fail.is_err(), "non-matching jsonSubset reply must fail");
}

// --- camel-test-expect-failure: driver end-to-end coverage --------------

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_matching_exits_zero() {
    let dir = temp_dir("ef-matching");
    let path = write_expect_failure_doc(
        &dir,
        "a.test.yaml",
        "expectFailure: {message: {contains: boom}}",
        FailureRoute::FailBean {
            name: "boom",
            message: Some("boom"),
        },
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code,
        0,
        "err: {}",
        String::from_utf8_lossy(&err)
    );
    assert_eq!(summary.passed, 1, "the <failure> row must count as passed");
    assert_eq!(summary.failed, 0);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let pass_line = out
        .lines()
        .find(|line| line.starts_with("PASS") && line.contains("#<failure>"))
        .expect("PASS <failure> line"); // allow-unwrap
    assert!(
        pass_line.contains("Processor error: boom"),
        "the full PASS line must carry the actual rendered error: {pass_line}"
    );
    assert!(
        out.contains("1 passed, 0 failed"),
        "summary must read 1 passed, 0 failed: {out}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_equals_full_render_exits_zero() {
    let dir = temp_dir("ef-equals");
    let path = write_expect_failure_doc(
        &dir,
        "a.test.yaml",
        "expectFailure: {message: {equals: \"Processor error: boom\"}}",
        FailureRoute::FailBean {
            name: "boom",
            message: Some("boom"),
        },
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code,
        0,
        "err: {}",
        String::from_utf8_lossy(&err)
    );
    assert_eq!(summary.passed, 1);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(
        out.lines()
            .any(|line| line.starts_with("PASS") && line.contains("#<failure>")),
        "equals on the full rendered error must pass: {out}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_regex_exits_zero() {
    let dir = temp_dir("ef-regex");
    let path = write_expect_failure_doc(
        &dir,
        "a.test.yaml",
        "expectFailure: {message: {regex: \"fail bean [a-z]+\"}}",
        FailureRoute::FailBean {
            name: "gate",
            message: None,
        },
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code,
        0,
        "err: {}",
        String::from_utf8_lossy(&err)
    );
    assert_eq!(summary.passed, 1);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let pass_line = out
        .lines()
        .find(|line| line.starts_with("PASS") && line.contains("#<failure>"))
        .expect("PASS <failure> line"); // allow-unwrap
    assert!(
        pass_line.contains("Processor error: fail bean gate"),
        "unconfigured fail bean render must appear on the PASS line: {pass_line}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_route_succeeds_exits_one() {
    let dir = temp_dir("ef-route-succeeds");
    let path = write_expect_failure_doc(
        &dir,
        "a.test.yaml",
        "expectFailure: {}",
        FailureRoute::Clean,
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    assert_eq!(summary.failed, 1, "clean delivery must fail the document");
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(out.contains("FAIL"), "out: {out}");
    assert!(out.contains("<failure>"), "out: {out}");
    assert!(
        out.contains("expected the route to fail"),
        "the row must state the route did not fail: {out}"
    );
    assert!(
        !out.contains("<settle>"),
        "no <settle> row may appear: {out}"
    );
    assert!(
        !out.contains("parse-error"),
        "no parse-error segment: {out}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_mismatch_exits_one() {
    let dir = temp_dir("ef-mismatch");
    let path = write_expect_failure_doc(
        &dir,
        "a.test.yaml",
        "expectFailure: {message: {equals: other}}",
        FailureRoute::FailBean {
            name: "boom",
            message: Some("boom"),
        },
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    assert_eq!(summary.failed, 1);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let fail_line = out
        .lines()
        .find(|line| line.starts_with("FAIL") && line.contains("#<failure>"))
        .expect("FAIL <failure> line"); // allow-unwrap
    assert!(
        fail_line.contains("expected failure mismatch"),
        "mismatch line: {fail_line}"
    );
    assert!(fail_line.contains("equals"), "matcher name: {fail_line}");
    assert!(
        fail_line.contains("Processor error: boom"),
        "actual render: {fail_line}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_empty_target_exits_two() {
    let dir = temp_dir("ef-empty-target");
    let path = write_expect_failure_doc(
        &dir,
        "a.test.yaml",
        "expectFailure: {}",
        FailureRoute::MissingConsumer { target: "direct:" },
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert!(
        err.contains("failed to create endpoint"),
        "the invalid-URI harness fault must surface at endpoint creation: {err}"
    );
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(
        !out.contains("#<failure>"),
        "no <failure> row for a harness fault: {out}"
    );
    assert!(
        !out.lines()
            .any(|line| line.starts_with("PASS") || line.starts_with("FAIL")),
        "no verdict rows for a document error: {out}"
    );
    assert!(
        out.contains("parse-error doc"),
        "summary must carry the parse-error segment: {out}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_missing_consumer_exits_two() {
    let dir = temp_dir("ef-missing-consumer");
    let path = write_expect_failure_doc(
        &dir,
        "a.test.yaml",
        "expectFailure: {}",
        FailureRoute::MissingConsumer {
            target: "direct:missing",
        },
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert!(
        err.contains("input to direct:missing failed")
            && err.contains("Endpoint creation failed")
            && err.contains("direct endpoint 'missing' not registered"),
        "the endpoint-creation class must surface: {err}"
    );
    assert!(
        !err.contains("unknown field"),
        "must not be a bare unknown-field parse error: {err}"
    );
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(
        !out.contains("#<failure>"),
        "no <failure> row for a missing consumer: {out}"
    );
    assert!(
        out.contains("parse-error doc"),
        "summary must carry the parse-error segment: {out}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_multi_input_stops_at_first_match_exits_zero() {
    let dir = temp_dir("ef-multi-input");
    let path = dir.join("a.test.yaml");
    fs::write(
        &path,
        r#"
routes:
  - id: a
    from: "direct:a"
    steps:
      - bean:
          name: boomA
          method: check
  - id: b
    from: "direct:b"
    steps:
      - bean:
          name: boomB
          method: check
beans:
  boomA:
    kind: fail
    config:
      message: boom
  boomB:
    kind: fail
    config:
      message: other
inputs:
  - to: "direct:a"
    body: "x"
  - to: "direct:b"
    body: "y"
expectFailure: {message: {contains: boom}}
"#,
    )
    .expect("write multi-input doc"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code,
        0,
        "err: {}",
        String::from_utf8_lossy(&err)
    );
    assert_eq!(summary.passed, 1);
    assert_eq!(summary.failed, 0);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let pass_rows: Vec<&str> = out
        .lines()
        .filter(|line| line.starts_with("PASS") && line.contains("#<failure>"))
        .collect();
    assert_eq!(pass_rows.len(), 1, "exactly one PASS <failure> row: {out}");
    assert!(
        !out.lines().any(|line| line.starts_with("FAIL")),
        "the second input must not be delivered or fail the run: {out}"
    );
    assert!(
        out.contains("1 passed, 0 failed"),
        "summary must read 1 passed, 0 failed: {out}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_conflict_exits_two() {
    let dir = temp_dir("ef-conflict");
    let path = write_expect_failure_doc(
        &dir,
        "a.test.yaml",
        "expects:\n  mock:out:\n    count: 1\nexpectFailure: {}",
        FailureRoute::Clean,
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(
        out.contains("parse-error doc"),
        "summary must carry the parse-error segment: {out}"
    );
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert!(
        err.contains("mutually exclusive"),
        "the conflict message must name mutual exclusion: {err}"
    );
    assert!(
        err.contains("expectFailure"),
        "the conflict message must name expectFailure: {err}"
    );
    assert!(
        err.contains("expects"),
        "the conflict message must name expects: {err}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn route_failure_without_expect_failure_exits_two() {
    let dir = temp_dir("ef-no-key");
    let path = write_expect_failure_doc(
        &dir,
        "a.test.yaml",
        "expects:\n  mock:out:\n    count: 1",
        FailureRoute::FailBean {
            name: "boom",
            message: Some("boom"),
        },
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(summary.passed, 0);
    assert_eq!(summary.failed, 0);
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert!(
        err.contains("input to direct:start failed: Processor error: boom"),
        "the unchanged document-error text must surface: {err}"
    );
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(
        out.contains("parse-error doc"),
        "summary must carry the parse-error segment: {out}"
    );
    assert!(
        !out.contains("#<failure>"),
        "no verdict rows without expectFailure: {out}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn route_failure_without_expect_failure_junit_error() {
    let dir = temp_dir("ef-no-key-junit");
    let path = write_expect_failure_doc(
        &dir,
        "a.test.yaml",
        "expects:\n  mock:out:\n    count: 1",
        FailureRoute::FailBean {
            name: "boom",
            message: Some("boom"),
        },
    );
    let report = dir.join("r.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![path.clone()],
        junit: Some(report.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    let text = fs::read_to_string(&report).expect("report must exist"); // allow-unwrap
    assert!(
        text.contains("errors=\"1\""),
        "the document-error suite must count one error: {text}"
    );
    assert_eq!(
        text.matches("<error").count(),
        1,
        "exactly one <error> element: {text}"
    );
    assert!(
        text.contains("<testcase name=\"&lt;document&gt;\""),
        "the error testcase must be named <document>: {text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_scenario_tier_exits_two() {
    let dir = temp_dir("ef-scenario-tier");
    let path = dir.join("s.test.yaml");
    fs::write(
        &path,
        r#"
routeFiles: [routes.yaml]
scenario:
  - sleep:
      duration: 1ms
expectFailure: {}
"#,
    )
    .expect("write scenario-tier doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![path.clone(), dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2);
    assert_eq!(summary.passed, 0);
    assert_eq!(summary.failed, 0);
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert!(
        err.contains("s.test.yaml"),
        "stderr must name the scenario document: {err}"
    );
    assert!(
        err.contains("expectFailure"),
        "the scenario parser's unknown-field rejection must name the key: {err}"
    );
    assert!(
        err.contains("unknown field"),
        "the rejection must be the unknown-field rule: {err}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_typed_evaluation_diagnostic_visible() {
    let dir = temp_dir("ef-typed-eval");
    let path = dir.join("a.test.yaml");
    fs::write(
        &path,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - filter:
          simple: "${int(header.n) + 1}"
          steps:
            - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
    headers:
      n: "5"
expectFailure: {message: {regex: "expression failed"}}
"#,
    )
    .expect("write typed-eval doc"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code,
        0,
        "err: {}",
        String::from_utf8_lossy(&err)
    );
    assert_eq!(summary.passed, 1);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let pass_line = out
        .lines()
        .find(|line| line.starts_with("PASS") && line.contains("#<failure>"))
        .expect("PASS <failure> line"); // allow-unwrap
    assert!(
        pass_line.contains("type-mismatch"),
        "typed diagnostic class must stay visible on PASS: {pass_line}"
    );
    assert!(
        pass_line.contains("filter#0"),
        "typed diagnostic step id must stay visible on PASS: {pass_line}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_junit_report_rows() {
    let dir = temp_dir("ef-junit");
    let mismatch_doc = write_expect_failure_doc(
        &dir,
        "mismatch.test.yaml",
        "expectFailure: {message: {equals: other}}",
        FailureRoute::FailBean {
            name: "boom",
            message: Some("boom"),
        },
    );
    let mismatch_report = dir.join("mismatch.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![mismatch_doc.clone()],
        junit: Some(mismatch_report.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    let text = fs::read_to_string(&mismatch_report).expect("mismatch report must exist"); // allow-unwrap
    assert_eq!(
        text.matches("<testcase ").count(),
        1,
        "exactly one testcase: {text}"
    );
    assert!(
        text.contains("<testcase name=\"&lt;failure&gt;\""),
        "the testcase must be named <failure> XML-escaped: {text}"
    );
    assert!(
        text.contains("<failure message="),
        "a mismatch row carries a <failure> element: {text}"
    );
    assert!(
        text.contains("failures=\"1\""),
        "the mismatch suite must count one failure: {text}"
    );
    assert!(
        text.contains("errors=\"0\""),
        "the mismatch suite must count zero errors: {text}"
    );

    let matching_doc = write_expect_failure_doc(
        &dir,
        "matching.test.yaml",
        "expectFailure: {message: {contains: boom}}",
        FailureRoute::FailBean {
            name: "boom",
            message: Some("boom"),
        },
    );
    let matching_report = dir.join("matching.xml");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let config = TestRunConfig {
        files: vec![matching_doc.clone()],
        junit: Some(matching_report.clone()),
        ..Default::default()
    };
    let summary = run_tests_full(&config, &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 0);
    let text = fs::read_to_string(&matching_report).expect("matching report must exist"); // allow-unwrap
    assert!(
        text.contains("<testcase name=\"&lt;failure&gt;\""),
        "the matching testcase must be named <failure> XML-escaped: {text}"
    );
    assert!(
        !text.contains("<failure"),
        "a matching run has no <failure> element: {text}"
    );
    assert!(
        text.contains("failures=\"0\""),
        "the matching suite must count zero failures: {text}"
    );
}

// --- camel-test-unit-body-json: delivery + diagnostic driver tests -------

/// Write a pass-through `direct:start` → `mock:out` unit-tier document.
/// `body_line` is inserted under the single input (empty omits `body`),
/// `expect_reply` is inserted as an optional `expectReply` block under the
/// input, and `expects` is wrapped under the `mock:out:` endpoint key
/// (empty omits the whole `expects:` key).
fn write_body_doc(
    dir: &Path,
    name: &str,
    body_line: &str,
    expect_reply: &str,
    expects: &str,
) -> PathBuf {
    let path = dir.join(name);
    let input_body = if body_line.is_empty() {
        String::new()
    } else {
        format!("    {body_line}\n")
    };
    let expect_reply_block = if expect_reply.is_empty() {
        String::new()
    } else {
        format!("    {expect_reply}\n")
    };
    let expects_block = if expects.is_empty() {
        String::new()
    } else {
        format!("expects:\n  mock:out:\n    {expects}\n")
    };
    fs::write(
        &path,
        format!(
            r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:out"
inputs:
  - to: "direct:start"
{input_body}{expect_reply_block}{expects_block}"#
        ),
    )
    .expect("write body doc"); // allow-unwrap
    path
}

#[tokio::test(flavor = "multi_thread")]
async fn map_body_delivers_as_json() {
    let dir = temp_dir("body-map-json");
    let path = write_body_doc(
        &dir,
        "a.test.yaml",
        "body:\n      a: 1",
        "",
        "count: 1\n    bodies:\n      - equals: {a: 1}",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code,
        0,
        "err: {}",
        String::from_utf8_lossy(&err)
    );
    assert_eq!(summary.passed, 1, "the endpoint must pass");
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(out.contains("PASS"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn array_body_delivers_as_json() {
    let dir = temp_dir("body-array-json");
    let path = write_body_doc(
        &dir,
        "a.test.yaml",
        "body: [1, 2]",
        "",
        "count: 1\n    bodies:\n      - equals: [1, 2]",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code,
        0,
        "err: {}",
        String::from_utf8_lossy(&err)
    );
    assert_eq!(summary.passed, 1, "the endpoint must pass");
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(out.contains("PASS"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn string_body_delivers_unchanged() {
    let dir = temp_dir("body-string-text");
    let path = write_body_doc(
        &dir,
        "a.test.yaml",
        "body: \"x\"",
        "",
        "count: 1\n    bodies:\n      - equals: \"x\"",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code,
        0,
        "err: {}",
        String::from_utf8_lossy(&err)
    );
    assert_eq!(summary.passed, 1, "the endpoint must pass");
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(out.contains("PASS"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn absent_body_delivers_empty() {
    let dir = temp_dir("body-absent-empty");
    let path = write_body_doc(
        &dir,
        "a.test.yaml",
        "",
        "",
        "count: 1\n    bodies:\n      - exists: null",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code,
        1,
        "err: {}",
        String::from_utf8_lossy(&err)
    );
    assert_eq!(summary.failed, 1, "the exists expectation must fail");
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    assert!(out.contains("FAIL"), "out: {out}");
    assert!(out.contains("exists"), "out: {out}");
    assert!(out.contains("Empty"), "out: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn text_equals_against_json_body_names_shape() {
    let dir = temp_dir("body-shape-text-vs-json");
    let path = write_body_doc(
        &dir,
        "a.test.yaml",
        "body:\n      a: 1",
        "",
        "count: 1\n    bodies:\n      - equals: '{\"a\":1}'",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let fail_line = out
        .lines()
        .find(|line| line.starts_with("FAIL"))
        .expect("FAIL row"); // allow-unwrap
    assert!(
        fail_line.contains("body is JSON, expected text"),
        "fail line must name the body shape: {fail_line}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn json_equals_against_text_body_names_shape() {
    let dir = temp_dir("body-shape-json-vs-text");
    let path = write_body_doc(
        &dir,
        "a.test.yaml",
        "body: \"x\"",
        "",
        "count: 1\n    bodies:\n      - equals: {other: 1}",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let fail_line = out
        .lines()
        .find(|line| line.starts_with("FAIL"))
        .expect("FAIL row"); // allow-unwrap
    assert!(
        fail_line.contains("body is text, expected JSON"),
        "fail line must name the body shape: {fail_line}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn equal_variant_value_mismatch_has_no_shape_note() {
    let dir = temp_dir("body-equal-value-mismatch");
    let path = write_body_doc(
        &dir,
        "a.test.yaml",
        "body:\n      a: 1",
        "",
        "count: 1\n    bodies:\n      - equals: {a: 2}",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let fail_line = out
        .lines()
        .find(|line| line.starts_with("FAIL"))
        .expect("FAIL row"); // allow-unwrap
    assert!(
        fail_line.contains("expected equals {\"a\":2}, got {\"a\":1}"),
        "fail line must carry the value mismatch: {fail_line}"
    );
    assert!(
        !fail_line.contains("body is JSON, expected text")
            && !fail_line.contains("body is text, expected JSON")
            && !fail_line.contains("body variant differs from expected"),
        "equal-variant value mismatch must carry no shape note: {fail_line}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn reply_text_equals_against_json_reply_names_shape() {
    let dir = temp_dir("reply-shape-text-vs-json");
    let path = write_body_doc(
        &dir,
        "a.test.yaml",
        "body:\n      a: 1",
        "expectReply:\n      body: '{\"a\":1}'",
        "",
    );
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(&[path], &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 1);
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let fail_line = out
        .lines()
        .find(|line| line.starts_with("FAIL") && line.contains("reply[0] direct:start"))
        .expect("reply FAIL row"); // allow-unwrap
    assert!(
        fail_line.contains("body is JSON, expected text"),
        "reply fail line must name the body shape: {fail_line}"
    );
}

/// Spec scenario "templated route file materializes in the unit tier
/// (routeFiles)": the route file carries only `templates:` and
/// `templated_routes:`, so a loader that boots zero routes makes every
/// send fail (`EndpointCreationFailed` → doc error → exit 2) — a vacuous
/// PASS is impossible.
#[tokio::test(flavor = "multi_thread")]
async fn templated_route_file_materializes_route_files_form() {
    let dir = temp_dir("templated-route-files");
    let route_file = dir.join("routes.yaml");
    fs::write(
        &route_file,
        r#"
routes: []
templates:
  - id: direct-mock
    parameters:
      - name: name
    routes:
      - id: "materialized-direct"
        from: "direct:{{name}}"
        steps:
          - to: "mock:{{name}}"
templated_routes:
  - route_template_ref: direct-mock
    route_id: "t1"
    parameters:
      name: t1
  - route_template_ref: direct-mock
    route_id: "t2"
    parameters:
      name: t2
"#,
    )
    .expect("write templated route file"); // allow-unwrap
    let doc_path = dir.join("x.test.yaml");
    fs::write(
        &doc_path,
        r#"
routeFiles: [routes.yaml]
inputs:
  - to: "direct:t1"
    body: "x"
  - to: "direct:t2"
    body: "x"
expects:
  mock:t1:
    count: 1
  mock:t2:
    count: 1
"#,
    )
    .expect("write templated routeFiles doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&doc_path), &mut out, &mut err).await;
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert_eq!(
        summary.exit_code, 0,
        "both materialized routes must run — out: {out} | err: {err}"
    );
    assert_eq!(summary.parse_errors, 0, "no document-error rows: {err}");
    assert_eq!(summary.failed, 0, "no failed rows: {out}");
    let expected_t1 = format!("PASS {}#t1", doc_path.display());
    let expected_t2 = format!("PASS {}#t2", doc_path.display());
    assert!(
        out.lines().any(|line| line == expected_t1.as_str()),
        "exact PASS t1 row required: {out}"
    );
    assert!(
        out.lines().any(|line| line == expected_t2.as_str()),
        "exact PASS t2 row required: {out}"
    );
    assert!(err.is_empty(), "no document-error lines: {err}");
}

/// Spec scenario "template and instantiation split across files
/// materialize (routeFilesFromRoot)": template in `routes/tpl.yaml`,
/// instantiations in `routes/inst.yaml`, doc at `tests/x.test.yaml`.
/// Materialization is document-wide (cross-file), not per-file.
#[tokio::test(flavor = "multi_thread")]
async fn templated_route_split_files_materializes_route_files_from_root_form() {
    let dir = temp_dir("templated-route-split");
    let camel_toml = dir.join("Camel.toml");
    fs::write(&camel_toml, "log_level = \"info\"\n").expect("write Camel.toml"); // allow-unwrap
    let routes_dir = dir.join("routes");
    let tests_dir = dir.join("tests");
    fs::create_dir_all(&routes_dir).expect("create routes dir"); // allow-unwrap
    fs::create_dir_all(&tests_dir).expect("create tests dir"); // allow-unwrap
    let tpl_file = routes_dir.join("tpl.yaml");
    fs::write(
        &tpl_file,
        r#"
routes: []
templates:
  - id: direct-mock
    parameters:
      - name: name
    routes:
      - id: "materialized-direct"
        from: "direct:{{name}}"
        steps:
          - to: "mock:{{name}}"
"#,
    )
    .expect("write template route file"); // allow-unwrap
    let inst_file = routes_dir.join("inst.yaml");
    fs::write(
        &inst_file,
        r#"
routes: []
templated_routes:
  - route_template_ref: direct-mock
    route_id: "t1"
    parameters:
      name: t1
  - route_template_ref: direct-mock
    route_id: "t2"
    parameters:
      name: t2
"#,
    )
    .expect("write instantiation route file"); // allow-unwrap
    let doc_path = tests_dir.join("x.test.yaml");
    fs::write(
        &doc_path,
        r#"
routeFilesFromRoot: [routes/tpl.yaml, routes/inst.yaml]
inputs:
  - to: "direct:t1"
    body: "x"
  - to: "direct:t2"
    body: "x"
expects:
  mock:t1:
    count: 1
  mock:t2:
    count: 1
"#,
    )
    .expect("write split routeFilesFromRoot doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&doc_path), &mut out, &mut err).await;
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert_eq!(
        summary.exit_code, 0,
        "cross-file materialization must boot both routes — out: {out} | err: {err}"
    );
    assert_eq!(summary.failed, 0, "no failed rows: {out}");
    let expected_t1 = format!("PASS {}#t1", doc_path.display());
    let expected_t2 = format!("PASS {}#t2", doc_path.display());
    assert!(
        out.lines().any(|line| line == expected_t1.as_str()),
        "exact PASS t1 row required: {out}"
    );
    assert!(
        out.lines().any(|line| line == expected_t2.as_str()),
        "exact PASS t2 row required: {out}"
    );
}

/// Spec scenario "instance materialization failure names file, template,
/// and route id": a `Number`-typed parameter with non-numeric value `soon`
/// exits 2 and the FIRST stderr line is the full document-prefixed
/// diagnostic (Q2 diagnostic pin).
#[tokio::test(flavor = "multi_thread")]
async fn materialization_failure_bad_param_exits_two_naming_route_id() {
    let dir = temp_dir("templated-bad-param");
    let route_file = dir.join("routes.yaml");
    fs::write(
        &route_file,
        r#"
routes: []
templates:
  - id: direct-mock
    parameters:
      - name: delay
        type: number
    routes:
      - id: "materialized-direct"
        from: "direct:start"
        steps:
          - delay: "{{delay}}"
          - to: "mock:out"
templated_routes:
  - route_template_ref: direct-mock
    route_id: "bad1"
    parameters:
      delay: soon
"#,
    )
    .expect("write bad-param route file"); // allow-unwrap
    let doc_path = dir.join("x.test.yaml");
    fs::write(
        &doc_path,
        r#"
routeFiles: [routes.yaml]
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    )
    .expect("write bad-param doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&doc_path), &mut out, &mut err).await;
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert_eq!(
        summary.exit_code, 2,
        "materialization failure must exit 2 — out: {out} | err: {err}"
    );
    let first_err = err.lines().next().unwrap_or_default();
    let expected = format!(
        "{}: {} (template 'direct-mock', route 'bad1'): parameter 'delay' declared type number but value 'soon' is not coercible",
        doc_path.display(),
        route_file.display()
    );
    assert_eq!(first_err, expected, "full first stderr line: {err}");
}

/// Spec scenario "document env fixture resolves a typed template
/// parameter (numeric and invalid)": mirrors the `envtyped_route_docs.rs`
/// typed-template shape plus a terminal producer and an explicit instance
/// id. Proves the load seam (route id override + numeric delay 1) and
/// execution for the numeric doc, and the full document-prefixed
/// diagnostic on the FIRST stderr line for the `soon` doc.
#[tokio::test(flavor = "multi_thread")]
async fn typed_env_param_numeric_materializes_and_soon_fails_full_diagnostic() {
    let dir = temp_dir("templated-typed-env");
    let route_file = dir.join("routes.yaml");
    fs::write(
        &route_file,
        r#"
routes: []
templates:
  - id: rc8-delay-tpl
    parameters:
      - name: delay
        type: number
    routes:
      - id: "rc8-delay-route"
        from: "direct:start"
        steps:
          - delay: "{{delay}}"
          - to: "mock:delayed"
templated_routes:
  - route_template_ref: rc8-delay-tpl
    route_id: typed-delay
    parameters:
      delay: "${env:T_MS}"
"#,
    )
    .expect("write typed-env route file"); // allow-unwrap
    let numeric_doc = dir.join("numeric.test.yaml");
    fs::write(
        &numeric_doc,
        r#"
routeFiles: [routes.yaml]
env:
  T_MS: "1"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:delayed:
    count: 1
"#,
    )
    .expect("write numeric typed-env doc"); // allow-unwrap
    let soon_doc = dir.join("soon.test.yaml");
    fs::write(
        &soon_doc,
        r#"
routeFiles: [routes.yaml]
env:
  T_MS: soon
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:delayed:
    count: 1
"#,
    )
    .expect("write soon typed-env doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![dir.clone()]);

    // Load seam: instance route_id override and numeric delay step value.
    let numeric = parse_doc_at(&numeric_doc);
    let defs = match runner::load_routes(&numeric, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("numeric typed-env load must succeed: {e}"),
    };
    assert_eq!(defs.len(), 1, "one materialized definition");
    assert_eq!(
        defs[0].route_id(),
        "typed-delay",
        "instance route_id override must apply to the materialized route"
    );
    let delay_ms = defs[0].steps().iter().find_map(|step| match step {
        camel_core::BuilderStep::Delay { config } => Some(config.delay_ms),
        _ => None,
    });
    assert_eq!(
        delay_ms,
        Some(1),
        "whole-node substitution must emit numeric delay 1"
    );

    // Driver execution: the exchange flows through the typed materialized route.
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&numeric_doc), &mut out, &mut err).await;
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert_eq!(
        summary.exit_code, 0,
        "numeric doc must run green — out: {out} | err: {err}"
    );
    let expected_row = format!("PASS {}#delayed", numeric_doc.display());
    assert!(
        out.lines().any(|line| line == expected_row.as_str()),
        "exact PASS delayed row required: {out}"
    );

    // Soon doc: full document-prefixed diagnostic on the FIRST stderr line.
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&soon_doc), &mut out, &mut err).await;
    let out = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let err = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert_eq!(
        summary.exit_code, 2,
        "non-numeric typed parameter must exit 2 — out: {out} | err: {err}"
    );
    let first_err = err.lines().next().unwrap_or_default();
    let expected = format!(
        "{}: {} (template 'rc8-delay-tpl', route 'typed-delay'): parameter 'delay' declared type number but value 'soon' is not coercible",
        soon_doc.display(),
        route_file.display()
    );
    assert_eq!(first_err, expected, "full first stderr line: {err}");
}

/// Inline `routes:` carrying a `templates:` key stays rejected by the
/// document schema at parse time: exit 2 with the existing lowercase
/// `UnknownField` message, no new error class.
#[tokio::test(flavor = "multi_thread")]
async fn inline_routes_with_templates_key_still_rejected_unknown_field() {
    let dir = temp_dir("inline-templates-rejected");
    let doc_path = dir.join("a.test.yaml");
    fs::write(
        &doc_path,
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:out"
templates: []
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    )
    .expect("write inline-routes plus templates doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![dir.clone()]);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&doc_path), &mut out, &mut err).await;
    assert_eq!(
        summary.exit_code, 2,
        "inline routes with templates key must stay a parse/document error"
    );
    let err_text = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    let first = err_text.lines().next().unwrap_or_default();
    assert!(
        first.contains("unknown field in test document"),
        "first stderr line must carry the existing UnknownField message: {err_text}"
    );
}

/// Template-free executable routes stay unchanged through the discovery
/// seam: exact route id, from URI, step set, and interpolated header value
/// on the load seam, plus a green driver run with the exact PASS rows.
#[tokio::test(flavor = "multi_thread")]
async fn template_free_file_routes_unchanged_through_discovery() {
    let dir = temp_dir("plain-file-routes");
    let route_file = dir.join("routes.yaml");
    fs::write(
        &route_file,
        r#"
routes:
  - id: plain-route
    from: "direct:start"
    steps:
      - set_header:
          key: X-Plain
          value: ${env:N:-plain}
      - to: "mock:result"
"#,
    )
    .expect("write template-free route file"); // allow-unwrap
    let doc_path = dir.join("a.test.yaml");
    fs::write(
        &doc_path,
        r#"
routeFiles: [routes.yaml]
inputs:
  - to: "direct:start"
    body: "x"
    expectReply:
      headers:
        X-Plain: plain
expects:
  mock:result:
    count: 1
"#,
    )
    .expect("write template-free route doc"); // allow-unwrap
    let _guard = CleanupPaths(vec![dir.clone()]);

    // Definition half (load seam): id, from, step set and interpolated value.
    let doc = parse_doc_at(&doc_path);
    let defs = match runner::load_routes(&doc, &dir).await {
        Ok(defs) => defs,
        Err(e) => panic!("template-free route load must succeed: {e}"),
    };
    assert_eq!(defs.len(), 1, "exactly one route definition");
    let def = &defs[0];
    assert_eq!(def.route_id(), "plain-route", "route id unchanged");
    assert_eq!(def.from_uri(), "direct:start", "from URI unchanged");
    assert_eq!(
        def.steps().len(),
        2,
        "step set unchanged: {:?}",
        def.steps()
    );
    let mut saw_header = false;
    let mut saw_to = false;
    for step in def.steps() {
        match step {
            camel_core::BuilderStep::DeclarativeSetHeader { key, value } => {
                assert_eq!(key, "X-Plain", "set_header key");
                assert_eq!(
                    value,
                    &camel_api::declarative::ValueSourceDef::Literal(serde_json::Value::String(
                        "plain".to_string()
                    )),
                    "set_header value must carry the interpolated default"
                );
                saw_header = true;
            }
            camel_core::BuilderStep::To(uri) => {
                assert_eq!(uri, "mock:result", "terminal mock URI");
                saw_to = true;
            }
            other => panic!("unexpected step in template-free route: {other:?}"),
        }
    }
    assert!(saw_header, "set_header step present");
    assert!(saw_to, "mock:result step present");

    // Execution half (driver run_tests): both verdict rows PASS at exit 0.
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&doc_path), &mut out, &mut err).await;
    let out_text = String::from_utf8(out).expect("out is utf-8"); // allow-unwrap
    let err_text = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    assert_eq!(
        summary.exit_code, 0,
        "template-free document must run green — out: {out_text} | err: {err_text}"
    );
    let result_row = format!("PASS {}#result", doc_path.display());
    let reply_row = format!("PASS {}#reply[0] direct:start", doc_path.display());
    assert!(
        out_text.lines().any(|line| line == result_row.as_str()),
        "exact PASS result row required: {out_text}"
    );
    assert!(
        out_text.lines().any(|line| line == reply_row.as_str()),
        "exact PASS reply row required: {out_text}"
    );
}

/// Byte-exact legacy compatibility pins for the three single-fault
/// document errors: missing route file, unresolved no-default env
/// placeholder, and malformed YAML — asserted on the FIRST stderr line.
#[tokio::test(flavor = "multi_thread")]
async fn legacy_single_fault_errors_exact_first_stderr_line() {
    let dir = temp_dir("legacy-fault-lines");
    let _guard = CleanupPaths(vec![dir.clone()]);
    let valid_tail =
        "inputs:\n  - to: \"direct:start\"\n    body: \"x\"\nexpects:\n  mock:out:\n    count: 1\n";

    // (a) Missing route file: legacy metadata pre-check io text + wrapper.
    let doc_a = dir.join("a.test.yaml");
    fs::write(&doc_a, format!("routeFiles: [nope.yaml]\n{valid_tail}"))
        .expect("write missing-file doc"); // allow-unwrap
    let nope = dir.join("nope.yaml");
    let os_err = fs::metadata(&nope)
        .expect_err("fixture route file must be absent") // allow-unwrap
        .to_string();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&doc_a), &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2, "missing route file must exit 2");
    let err_text = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    let first = err_text.lines().next().unwrap_or_default();
    let expected = format!(
        "{}: {}: IO error: Failed to read metadata of {}: {}",
        doc_a.display(),
        nope.display(),
        nope.display(),
        os_err
    );
    assert_eq!(
        first, expected,
        "missing-file first stderr line: {err_text}"
    );

    // (b) Unresolved no-default env placeholder.
    let doc_b = dir.join("b.test.yaml");
    fs::write(&doc_b, format!("routeFiles: [r.yaml]\n{valid_tail}")).expect("write env-hole doc"); // allow-unwrap
    let r_file = dir.join("r.yaml");
    fs::write(
        &r_file,
        "routes:\n  - id: r1\n    from: \"direct:start\"\n    steps:\n      - to: \"mock:${env:MISSING_X}\"\n",
    )
    .expect("write env-hole route file"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&doc_b), &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2, "unresolved env must exit 2");
    let err_text = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    let first = err_text.lines().next().unwrap_or_default();
    let expected = format!(
        "{}: {}: Route error: Environment variable 'MISSING_X' not set (required by {})",
        doc_b.display(),
        r_file.display(),
        r_file.display()
    );
    assert_eq!(
        first, expected,
        "unresolved-env first stderr line: {err_text}"
    );

    // (c) Malformed YAML: pinned prefix + parser tail shape + suffix.
    let doc_c = dir.join("c.test.yaml");
    fs::write(&doc_c, format!("routeFiles: [bad.yaml]\n{valid_tail}"))
        .expect("write malformed-yaml doc"); // allow-unwrap
    let bad_file = dir.join("bad.yaml");
    fs::write(&bad_file, "routes: [").expect("write malformed route file"); // allow-unwrap
    let mut out = Vec::new();
    let mut err = Vec::new();
    let summary = run_tests(std::slice::from_ref(&doc_c), &mut out, &mut err).await;
    assert_eq!(summary.exit_code, 2, "malformed YAML must exit 2");
    let err_text = String::from_utf8(err).expect("err is utf-8"); // allow-unwrap
    let first = err_text.lines().next().unwrap_or_default();
    let prefix = format!("{}: {}: Route error: ", doc_c.display(), bad_file.display());
    let suffix = format!(" (in {})", bad_file.display());
    assert!(
        first.starts_with(&prefix),
        "malformed-YAML first line must carry the pinned prefix '{prefix}': {err_text}"
    );
    assert!(
        first.ends_with(&suffix),
        "malformed-YAML first line must carry the pinned suffix '{suffix}': {err_text}"
    );
    let middle = first
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(&suffix))
        .unwrap_or_default();
    assert!(
        middle.contains("YAML parse error"),
        "malformed-YAML parser message tail required: {err_text}"
    );
}
