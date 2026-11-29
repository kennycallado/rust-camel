//! CLI-level coverage for the `lint-doc-links` exit contract.
//!
//! Both scratch workspaces satisfy `find_workspace_root_from`, so each run
//! reaches the lint itself: one with a dangling relative link (exit 1), one
//! without `docs/src` at all (fail-closed exit 2).

use std::path::Path;
use std::process::{Command, Output};

/// Create a scratch workspace root: a `Cargo.toml` with `[workspace]` plus
/// the `bridges/` sentinel `find_workspace_root_from` requires.
fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary dir");
    let root = dir.path();
    std::fs::write(root.join("Cargo.toml"), "[workspace]\n").expect("write Cargo.toml");
    std::fs::create_dir(root.join("bridges")).expect("create bridges/");
    dir
}

fn run(root: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["lint-doc-links"])
        .current_dir(root)
        .output()
        .expect("run lint-doc-links")
}

#[test]
fn lint_doc_links_cli_reports_findings() {
    let dir = workspace();
    let page = dir.path().join("docs/src/index.md");
    std::fs::create_dir_all(page.parent().expect("page has a parent")).expect("create docs/src");
    std::fs::write(&page, "# Index\n\n[x](missing.md)\n").expect("write index.md");

    let output = run(dir.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(
        output.status.code(),
        Some(1),
        "violations must exit 1; stdout: {stdout} stderr: {stderr}"
    );
    assert!(
        stdout.contains("DOC-LINK VIOLATIONS (1 found)"),
        "stdout must print the violation count: {stdout}"
    );
    assert!(
        stdout.contains("docs/src/index.md:3"),
        "stdout must name file and line: {stdout}"
    );
    assert!(
        stdout.contains("missing-file: missing.md"),
        "stdout must name the dangling target: {stdout}"
    );
    assert!(
        stderr.contains("lint-doc-links: FAILED"),
        "stderr must carry the failure line: {stderr}"
    );
}

#[test]
fn lint_doc_links_cli_exits_2_without_docs_src() {
    let dir = workspace();

    let output = run(dir.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(
        output.status.code(),
        Some(2),
        "a missing docs/src must exit 2; stdout: {stdout} stderr: {stderr}"
    );
    assert!(
        stderr.contains("lint-doc-links error:"),
        "stderr must carry the error prefix: {stderr}"
    );
    assert!(
        stderr.contains("cannot walk"),
        "stderr must name the walk failure: {stderr}"
    );
    assert!(
        stderr.contains("docs/src"),
        "stderr must name the missing root: {stderr}"
    );
}
