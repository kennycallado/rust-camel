//! `cargo xtask mutants` — run cargo-mutants scoped to this linked
//! worktree, with outputs isolated under `<worktree>/target-mutants/`.
//! Mutation testing is informational only (bd rc-eba8): survivor counts
//! never gate. Mirrors the `fuzz.rs` wrapper idiom: thin `run` + pure
//! helpers, tests on the helpers with synthetic paths.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

/// cargo-mutants version this wrapper is pinned to. The outcomes schema and
/// the exit-code table in `classify_exit` are only valid for this version;
/// a bump must update the pin, the parser, and the tests in one commit.
const PINNED_VERSION: &str = "27.1.0";

/// Install hint carried by every missing-tool / version-mismatch error.
const INSTALL_HINT: &str = "cargo install --locked cargo-mutants --version 27.1.0";

/// Wrapper flags, mirroring the clap fields of the `Mutants` command.
#[derive(Default)]
pub(crate) struct MutantsArgs {
    pub(crate) file: Option<String>,
    pub(crate) diff: bool,
    pub(crate) json: bool,
    pub(crate) features: Option<String>,
}

/// Mirror of `fuzz.rs::is_main_checkout` (kept local so fuzz.rs and its
/// tests stay untouched). True when `git_dir` and `git_common_dir` refer
/// to the same directory, i.e. the current checkout is the main checkout
/// rather than a linked worktree. Best-effort canonicalization: falls back
/// to the raw path when `fs::canonicalize` fails, so nonexistent test
/// paths still compare.
fn is_main_checkout(git_dir: &Path, git_common_dir: &Path) -> bool {
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(git_dir) == canon(git_common_dir)
}

/// Guard decision: `Some(message)` when this is the main checkout (cargo
/// xtask mutants must run in a linked worktree, so its `target-mutants/`
/// stays out of the shared main `target/`), `None` when allowed.
fn guard_error(git_dir: &Path, git_common_dir: &Path) -> Option<String> {
    is_main_checkout(git_dir, git_common_dir).then(|| {
        "refusing: cargo xtask mutants must run in a linked worktree, not the main checkout"
            .to_string()
    })
}

/// Error for an absent cargo-mutants installation.
fn missing_tool_error() -> String {
    format!("cargo-mutants missing — install with: {INSTALL_HINT}")
}

/// Worktree-local output root for mutation runs (never the shared main
/// `target/`).
fn target_dir(root: &Path) -> PathBuf {
    root.join("target-mutants")
}

/// cargo-mutants arguments: always isolate `--output` under the worktree;
/// `--file P` maps to `--no-config --file P` verbatim (bypasses the
/// baseline config's globs); `--diff` maps to `--in-diff`. The two source
/// selectors are mutually exclusive.
fn mutants_argv(root: &Path, args: &MutantsArgs) -> Result<Vec<String>, String> {
    if args.file.is_some() && args.diff {
        return Err(
            "usage: --file and --diff are mutually exclusive — pick one selector".to_string(),
        );
    }
    if let Some(features) = &args.features
        && features.trim().is_empty()
    {
        return Err(
            "usage: --features value is empty — a dropped feature flag silently disables the requested features".to_string(),
        );
    }
    let mut argv = vec![
        "mutants".to_string(),
        "--output".to_string(),
        target_dir(root).display().to_string(),
    ];
    if let Some(file) = &args.file {
        argv.push("--no-config".to_string());
        argv.push("--file".to_string());
        argv.push(file.clone());
    }
    if args.diff {
        argv.push("--in-diff".to_string());
    }
    if let Some(features) = &args.features {
        argv.push("--features".to_string());
        argv.push(features.trim().to_string());
    }
    Ok(argv)
}

/// Environment for the child process: exactly the worktree-local
/// `CARGO_TARGET_DIR`, nothing else added or removed.
fn target_env(root: &Path) -> Vec<(String, String)> {
    vec![(
        "CARGO_TARGET_DIR".to_string(),
        target_dir(root).display().to_string(),
    )]
}

/// Extract the version token from `cargo-mutants <semver> ...` output.
fn parse_version_output(output: &str) -> Result<String, String> {
    let mut parts = output.split_whitespace();
    let program = parts.next().unwrap_or_default();
    if program != "cargo-mutants" {
        return Err(format!(
            "unrecognized version output (expected `cargo-mutants <version>`): {output:?}"
        ));
    }
    parts
        .next()
        .map(str::to_string)
        .ok_or_else(|| format!("malformed version output (no version field): {output:?}"))
}

/// Presence-check decision: accept only the pinned version; a mismatch or
/// a parse failure fails loudly so schema and exit codes cannot drift
/// silently.
fn presence_check(version: Result<String, String>) -> Result<(), String> {
    match version {
        Ok(v) if v == PINNED_VERSION => Ok(()),
        Ok(found) => Err(format!(
            "cargo-mutants {found} found, but {PINNED_VERSION} is pinned (outcomes schema + exit codes) — install with: {INSTALL_HINT}"
        )),
        Err(e) => Err(format!("{e}; install with: {INSTALL_HINT}")),
    }
}

/// Classification of a finished cargo-mutants run, derived from the exit
/// code together with the outcomes evidence (completion is evidence, not an
/// exit code alone).
#[derive(Debug, PartialEq, Eq)]
enum ExitClass {
    AllCaught,
    Survivors,
    CompletedWithTimeouts,
}

/// Completion evidence from `mutants.out/outcomes.json` (pinned
/// cargo-mutants 27.1.0): `finalized` is true when the root `end_time` is
/// present and non-null; `timed_out` counts `.summary == "Timeout"` entries
/// carrying a `.scenario.Mutant` object.
#[derive(Debug, PartialEq, Eq)]
struct OutcomesEvidence {
    finalized: bool,
    timed_out: usize,
}

/// Classify a cargo-mutants exit code using outcomes evidence. Pinned to
/// cargo-mutants 27.1.0: 0 = all mutants caught (or the zero-mutant no-op
/// when `outcomes.json` is absent), 2 = survivors found (informational
/// success, never an error), 3 = a timeout occurred. Exit 3 is a partial
/// success ONLY when the finalized outcomes name at least one timed-out
/// mutant. Every other shape is a did-not-complete (partial or absent
/// evidence) or an operational failure, including the contradictory
/// exit-3-with-no-timeout case and any code outside the pinned table.
/// `None` means the child was killed by a signal.
fn classify_exit(
    code: Option<i32>,
    evidence: Option<OutcomesEvidence>,
) -> Result<ExitClass, String> {
    match code {
        Some(0) => match evidence {
            None => Ok(ExitClass::AllCaught),
            Some(e) if e.finalized => Ok(ExitClass::AllCaught),
            Some(_) => Err(
                "cargo-mutants did not complete: exit 0 with partial outcomes (end_time missing)"
                    .to_string(),
            ),
        },
        Some(2) => match evidence {
            Some(e) if e.finalized => Ok(ExitClass::Survivors),
            _ => Err(
                "cargo-mutants did not complete: exit 2 without finalized outcomes".to_string(),
            ),
        },
        Some(3) => match evidence {
            Some(e) if e.finalized && e.timed_out >= 1 => Ok(ExitClass::CompletedWithTimeouts),
            Some(e) if e.finalized => Err(
                "cargo-mutants contradictory evidence: exit 3 but outcomes name no timed-out mutant"
                    .to_string(),
            ),
            _ => Err(
                "cargo-mutants did not complete: exit 3 without finalized outcomes".to_string(),
            ),
        },
        Some(c @ (1 | 4 | 5 | 6 | 70)) => {
            Err(format!("cargo-mutants operational failure (exit code {c})"))
        }
        None => Err("cargo-mutants terminated by signal (no exit code)".to_string()),
        Some(other) => Err(format!(
            "cargo-mutants operational failure (unknown exit code {other})"
        )),
    }
}

/// Derive completion evidence from `mutants.out/outcomes.json` bytes
/// (pinned cargo-mutants 27.1.0 schema). `finalized` is the root `end_time`
/// marker; `timed_out` comes from the single Timeout parser
/// (`timeout_entries`), so there is one parser and one verdict. A parseable
/// file whose Timeout entries carry malformed Mutant shapes therefore fails
/// early as schema drift — a strictly more accurate verdict than the
/// classifier's "contradictory" for such shapes.
fn outcomes_evidence(bytes: &[u8]) -> Result<OutcomesEvidence, String> {
    let root: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("malformed outcomes JSON: {e}"))?;
    let finalized = root.get("end_time").is_some_and(|value| !value.is_null());
    let timed_out = timeout_entries(bytes)?.len();
    Ok(OutcomesEvidence {
        finalized,
        timed_out,
    })
}

/// Read completion evidence from `path`. Only `io::ErrorKind::NotFound` is
/// the zero-mutant no-op shape; every other read failure is operational and
/// must never be mapped to the no-op. A present file that fails to parse
/// propagates the schema-drift error before classification.
fn read_outcomes_evidence(path: &Path) -> Result<Option<OutcomesEvidence>, String> {
    match fs::read(path) {
        Ok(bytes) => outcomes_evidence(&bytes).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(
            "failed to read {}: {e} (operational failure)",
            path.display()
        )),
    }
}

/// Render survivor JSON lines from `mutants.out/outcomes.json` bytes
/// (pinned cargo-mutants 27.1.0 schema): root object, outcomes at
/// `.outcomes[]`; a survivor is an entry with `.summary == "MissedMutant"`
/// and a `.scenario.Mutant` object. Each line carries file / function /
/// mutation / status; `function` renders as null when the mutated
/// construct has no owning function. Schema drift fails loudly.
fn survivor_lines(outcomes_json: &[u8]) -> Result<Vec<String>, String> {
    let root: Value = serde_json::from_slice(outcomes_json)
        .map_err(|e| format!("malformed outcomes JSON: {e}"))?;
    let outcomes = root
        .get("outcomes")
        .ok_or_else(|| "outcomes schema drift: missing `outcomes` array".to_string())?
        .as_array()
        .ok_or_else(|| "outcomes schema drift: `outcomes` is not an array".to_string())?;
    let mut lines = Vec::new();
    for entry in outcomes {
        let summary = entry
            .get("summary")
            .and_then(Value::as_str)
            .ok_or_else(|| "outcomes schema drift: entry missing string `summary`".to_string())?;
        if summary != "MissedMutant" {
            // Caught / timeout / baseline outcomes are not survivors; they
            // may legitimately carry other scenario shapes, so they are
            // skipped regardless of their scenario.
            continue;
        }
        let Some(mutant) = entry.get("scenario").and_then(|s| s.get("Mutant")) else {
            // A MissedMutant entry MUST carry a Mutant scenario; its
            // absence is schema drift and must fail loudly.
            return Err(
                "outcomes schema drift: MissedMutant entry missing `scenario.Mutant`".to_string(),
            );
        };
        let file = mutant.get("file").and_then(Value::as_str).ok_or_else(|| {
            "outcomes schema drift: scenario.Mutant missing string `file`".to_string()
        })?;
        let name = mutant.get("name").and_then(Value::as_str).ok_or_else(|| {
            "outcomes schema drift: scenario.Mutant missing string `name`".to_string()
        })?;
        let function = mutant
            .pointer("/function/function_name")
            .and_then(Value::as_str);
        lines.push(
            json!({
                "file": file,
                "function": function,
                "mutation": name,
                "status": summary,
            })
            .to_string(),
        );
    }
    Ok(lines)
}

/// A timed-out mutant named by an outcomes Timeout entry: file, optional
/// owning function, and mutation name.
#[derive(Debug, PartialEq, Eq)]
struct TimeoutRef {
    file: String,
    function: Option<String>,
    mutation: String,
}

/// Parse Timeout outcomes from `mutants.out/outcomes.json` bytes (pinned
/// cargo-mutants 27.1.0 schema), mirroring `survivor_lines`: entries with
/// `.summary == "Timeout"` and a `.scenario.Mutant` object; `function` comes
/// from `/function/function_name` and is nullable. A Timeout entry without a
/// Mutant scenario is schema drift and fails loudly, never skipped.
fn timeout_entries(outcomes_json: &[u8]) -> Result<Vec<TimeoutRef>, String> {
    let root: Value = serde_json::from_slice(outcomes_json)
        .map_err(|e| format!("malformed outcomes JSON: {e}"))?;
    let outcomes = root
        .get("outcomes")
        .ok_or_else(|| "outcomes schema drift: missing `outcomes` array".to_string())?
        .as_array()
        .ok_or_else(|| "outcomes schema drift: `outcomes` is not an array".to_string())?;
    let mut entries = Vec::new();
    for entry in outcomes {
        let summary = entry
            .get("summary")
            .and_then(Value::as_str)
            .ok_or_else(|| "outcomes schema drift: entry missing string `summary`".to_string())?;
        if summary != "Timeout" {
            // Caught / missed / baseline outcomes are not timeouts and may
            // legitimately carry other scenario shapes, so they are skipped.
            continue;
        }
        let Some(mutant) = entry
            .get("scenario")
            .and_then(|s| s.get("Mutant"))
            .filter(|m| m.is_object())
        else {
            // A Timeout entry MUST carry a Mutant scenario; its absence is
            // schema drift and must fail loudly.
            return Err(
                "outcomes schema drift: Timeout entry missing `scenario.Mutant`".to_string(),
            );
        };
        let file = mutant.get("file").and_then(Value::as_str).ok_or_else(|| {
            "outcomes schema drift: scenario.Mutant missing string `file`".to_string()
        })?;
        let mutation = mutant.get("name").and_then(Value::as_str).ok_or_else(|| {
            "outcomes schema drift: scenario.Mutant missing string `name`".to_string()
        })?;
        let function = mutant
            .pointer("/function/function_name")
            .and_then(Value::as_str)
            .map(str::to_string);
        entries.push(TimeoutRef {
            file: file.to_string(),
            function,
            mutation: mutation.to_string(),
        });
    }
    Ok(entries)
}

/// Render the stderr summary line naming every timed-out mutant. `None` for
/// an empty slice; otherwise one `; `-separated line with a null function
/// rendered as `?`.
fn timeout_summary_line(entries: &[TimeoutRef]) -> Option<String> {
    if entries.is_empty() {
        return None;
    }
    let rendered: Vec<String> = entries
        .iter()
        .map(|entry| {
            format!(
                "{} {} {}",
                entry.file,
                entry.function.as_deref().unwrap_or("?"),
                entry.mutation
            )
        })
        .collect();
    Some(format!(
        "mutants: run completed with {} timed-out mutant(s): {}",
        entries.len(),
        rendered.join("; ")
    ))
}

/// Run `git <args>` in `root` and return trimmed stdout. Mirror of
/// `fuzz.rs::git_output` (kept local so fuzz.rs stays untouched).
fn git_output(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Stream `reader`'s bytes to `sink` live. Each chunk is decoded with
/// `String::from_utf8_lossy` and written immediately, so invalid UTF-8 is
/// replaced rather than dropped and output order is preserved. Chunk
/// boundaries are line-agnostic: the child's output is relayed as it
/// arrives instead of being buffered until the process exits.
///
/// Blessed limitation: a multi-byte UTF-8 sequence split across the 8 KiB
/// chunk boundary decodes as two replacement chars. Display-only stderr
/// diagnostics, accepted per the blessed spec scenario (single-byte invalid
/// case).
fn relay_child_stdout<R: io::Read, W: io::Write>(mut reader: R, sink: &mut W) -> io::Result<()> {
    let mut buf = [0u8; 8192];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let chunk = String::from_utf8_lossy(&buf[..n]);
        sink.write_all(chunk.as_bytes())?;
        sink.flush()?;
    }
}

/// Run cargo-mutants inside this linked worktree. Refuses the main
/// checkout and a missing / version-drifted cargo-mutants before any run
/// starts. Exit 0/2/3 runs are classified from `mutants.out/outcomes.json`
/// evidence read in BOTH modes: all caught (including the zero-mutant no-op
/// when the file is absent), survivors, or completed-with-timeouts. The last
/// class is a partial success whose summary line names every timed-out
/// mutant on stderr in both modes. Everything else is a did-not-complete,
/// contradictory-evidence, or operational failure. With `json`, stdout
/// carries only this wrapper's survivor JSONL — the child's stdout is
/// streamed to stderr by `relay_child_stdout` as it arrives, and the child's
/// stderr is inherited.
pub fn run(root: &Path, args: &MutantsArgs) -> Result<(), String> {
    let git_dir = git_output(root, &["rev-parse", "--git-dir"])?;
    let git_common_dir = git_output(root, &["rev-parse", "--git-common-dir"])?;
    let to_abs = |raw: &str| -> PathBuf {
        let p = Path::new(raw);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            root.join(p)
        }
    };
    if let Some(msg) = guard_error(&to_abs(&git_dir), &to_abs(&git_common_dir)) {
        return Err(msg);
    }

    // Version probe pinned to PINNED_VERSION so the outcomes schema and the
    // exit-code table cannot drift silently.
    let probe = Command::new("cargo")
        .args(["mutants", "--version"])
        .current_dir(root)
        .output()
        .map_err(|_| missing_tool_error())?;
    if !probe.status.success() {
        return Err(missing_tool_error());
    }
    presence_check(parse_version_output(
        String::from_utf8_lossy(&probe.stdout).trim(),
    ))?;

    let mut command = Command::new("cargo");
    command.args(mutants_argv(root, args)?).current_dir(root);
    for (key, value) in target_env(root) {
        command.env(key, value);
    }

    let exit_code = if args.json {
        // STDOUT OWNERSHIP: in JSON mode the child's stdout is piped and
        // relayed to this wrapper's stderr as it arrives, and the child's
        // stderr is inherited, so stdout carries only this wrapper's JSONL
        // and `tee` sees a clean, parseable stream.
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("failed to spawn cargo mutants: {e}"))?;
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("internal: child stdout was set to Stdio::piped above".to_string());
        };
        if let Err(e) = relay_child_stdout(&mut stdout, &mut io::stderr()) {
            // Reap the child before bailing out; an abandoned child keeps
            // building and its exit status is never collected.
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("failed to relay cargo mutants stdout: {e}"));
        }
        child
            .wait()
            .map_err(|e| format!("failed to wait for cargo mutants: {e}"))?
            .code()
    } else {
        command
            .status()
            .map_err(|e| format!("failed to spawn cargo mutants: {e}"))?
            .code()
    };

    // Completion is evidence, not an exit code. Codes 0/2/3 read the
    // outcomes file in BOTH modes; a missing file is the zero-mutant no-op,
    // while a malformed / drifted / unreadable file is operational and
    // propagates before classification. Other codes ignore evidence.
    let outcomes = target_dir(root).join("mutants.out").join("outcomes.json");
    let evidence = if matches!(exit_code, Some(0) | Some(2) | Some(3)) {
        read_outcomes_evidence(&outcomes)?
    } else {
        None
    };

    match classify_exit(exit_code, evidence)? {
        ExitClass::AllCaught => {}
        ExitClass::Survivors => {
            if args.json {
                let bytes = fs::read(&outcomes)
                    .map_err(|e| format!("failed to read {}: {e}", outcomes.display()))?;
                // An Err here on a successful run is itself an operational
                // failure: the pinned outcomes schema drifted.
                for line in survivor_lines(&bytes)? {
                    println!("{line}");
                }
            }
        }
        ExitClass::CompletedWithTimeouts => {
            // A completed run may carry both missed and timed-out mutants:
            // json mode still prints survivor JSONL to stdout, while the
            // timeout summary line is the sole timeout surface and goes to
            // stderr in BOTH modes.
            let bytes = fs::read(&outcomes)
                .map_err(|e| format!("failed to read {}: {e}", outcomes.display()))?;
            if args.json {
                for line in survivor_lines(&bytes)? {
                    println!("{line}");
                }
            }
            let entries = timeout_entries(&bytes)?;
            if let Some(line) = timeout_summary_line(&entries) {
                eprintln!("{line}");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutants_guard_error_main_checkout() {
        let msg = guard_error(Path::new("/r/.git"), Path::new("/r/.git")).unwrap(); // allow-unwrap
        assert!(msg.contains("main checkout"));
        assert!(msg.contains("worktree"));
        // A linked worktree has differing git_dir / git_common_dir paths.
        assert_eq!(
            guard_error(Path::new("/r/.git/worktrees/w"), Path::new("/r/.git")),
            None
        );
    }

    #[test]
    fn mutants_missing_tool_error_contains_hint() {
        assert!(missing_tool_error().contains("cargo install --locked cargo-mutants"));
    }

    #[test]
    fn mutants_argv_default_run() {
        let argv = mutants_argv(Path::new("/wt"), &MutantsArgs::default()).unwrap(); // allow-unwrap
        assert!(argv.contains(&"--output".to_string()));
        assert!(argv.contains(&"/wt/target-mutants".to_string()));
        assert!(!argv.contains(&"--file".to_string()));
        assert!(!argv.contains(&"--no-config".to_string()));
        assert!(!argv.contains(&"--in-diff".to_string()));
    }

    #[test]
    fn mutants_argv_file_maps_verbatim() {
        let args = MutantsArgs {
            file: Some("crates/components/camel-http/src/lib.rs".to_string()),
            ..MutantsArgs::default()
        };
        let argv = mutants_argv(Path::new("/wt"), &args).unwrap(); // allow-unwrap
        assert!(argv.contains(&"--no-config".to_string()));
        assert!(argv.contains(&"--file".to_string()));
        // The path is forwarded verbatim, no rewriting.
        assert!(argv.contains(&"crates/components/camel-http/src/lib.rs".to_string()));
        assert!(!argv.contains(&"--in-diff".to_string()));
        // --output unchanged.
        assert!(argv.contains(&"--output".to_string()));
        assert!(argv.contains(&"/wt/target-mutants".to_string()));
    }

    #[test]
    fn mutants_argv_diff_maps() {
        let args = MutantsArgs {
            diff: true,
            ..MutantsArgs::default()
        };
        let argv = mutants_argv(Path::new("/wt"), &args).unwrap(); // allow-unwrap
        assert!(argv.contains(&"--in-diff".to_string()));
        assert!(!argv.contains(&"--file".to_string()));
        assert!(!argv.contains(&"--no-config".to_string()));
    }

    #[test]
    fn mutants_argv_rejects_combined_flags() {
        let args = MutantsArgs {
            file: Some("p".to_string()),
            diff: true,
            ..MutantsArgs::default()
        };
        let err = mutants_argv(Path::new("/wt"), &args).unwrap_err(); // allow-unwrap
        assert!(err.contains("usage"));
    }

    #[test]
    fn mutants_argv_passes_features_through() {
        let args = MutantsArgs {
            file: Some("crates/camel-dsl/src/route_ast.rs".to_string()),
            features: Some("schema".to_string()),
            ..MutantsArgs::default()
        };
        let argv = mutants_argv(Path::new("/wt"), &args).unwrap(); // allow-unwrap
        assert!(argv.contains(&"--features".to_string()));
        assert!(argv.contains(&"schema".to_string()));
        // Selector and isolation flags unchanged alongside the feature flag.
        assert!(argv.contains(&"--no-config".to_string()));
        assert!(argv.contains(&"--file".to_string()));
        assert!(argv.contains(&"crates/camel-dsl/src/route_ast.rs".to_string()));
        assert!(argv.contains(&"--output".to_string()));
        assert!(argv.contains(&"/wt/target-mutants".to_string()));
    }

    #[test]
    fn mutants_argv_omits_features_when_unset() {
        let argv = mutants_argv(Path::new("/wt"), &MutantsArgs::default()).unwrap(); // allow-unwrap
        assert!(!argv.contains(&"--features".to_string()));
    }

    #[test]
    fn mutants_argv_rejects_empty_features() {
        for features in ["   ", ""] {
            let args = MutantsArgs {
                features: Some(features.to_string()),
                ..MutantsArgs::default()
            };
            let err = mutants_argv(Path::new("/wt"), &args).unwrap_err(); // allow-unwrap
            assert!(err.contains("usage"));
            assert!(err.contains("empty"));
        }
    }

    #[test]
    fn mutants_argv_features_compose_with_diff() {
        let args = MutantsArgs {
            diff: true,
            features: Some("schema".to_string()),
            ..MutantsArgs::default()
        };
        let argv = mutants_argv(Path::new("/wt"), &args).unwrap(); // allow-unwrap
        assert!(argv.contains(&"--features".to_string()));
        assert!(argv.contains(&"schema".to_string()));
        assert!(argv.contains(&"--in-diff".to_string()));
        assert!(!argv.contains(&"--file".to_string()));
    }

    #[test]
    fn mutants_target_dir_derivation() {
        assert_eq!(
            target_env(Path::new("/wt")),
            vec![(
                "CARGO_TARGET_DIR".to_string(),
                "/wt/target-mutants".to_string()
            )]
        );
    }

    #[test]
    fn survivor_lines_renders_missed_only() {
        let fixture = br#"{"outcomes":[
            {"summary":"CaughtMutant","scenario":{"Mutant":{"file":"crates/x/src/lib.rs","name":"eq_true","function":{"function_name":"parse"}}}},
            {"summary":"MissedMutant","scenario":{"Mutant":{"file":"crates/y/src/conf.rs","name":"replace_or_with_and","function":{"function_name":"validate"}}}},
            {"summary":"MissedMutant","scenario":{"Mutant":{"file":"crates/z/src/lib.rs","name":"eq_true","function":{}}}}
        ]}"#;
        let lines = survivor_lines(fixture).unwrap(); // allow-unwrap
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0],
            r#"{"file":"crates/y/src/conf.rs","function":"validate","mutation":"replace_or_with_and","status":"MissedMutant"}"#
        );
        // A mutated construct with no owning function renders function:null.
        assert_eq!(
            lines[1],
            r#"{"file":"crates/z/src/lib.rs","function":null,"mutation":"eq_true","status":"MissedMutant"}"#
        );
    }

    #[test]
    fn survivor_lines_rejects_malformed() {
        // Invalid JSON bytes.
        let err = survivor_lines(b"not json").unwrap_err(); // allow-unwrap
        assert!(err.contains("malformed"));
        // Valid JSON of an unknown shape: no `outcomes` array.
        let err = survivor_lines(br#"{"foo": 1}"#).unwrap_err(); // allow-unwrap
        assert!(err.contains("schema drift"));
        // An outcome entry whose Mutant scenario is missing `file`.
        let fixture = br#"{"outcomes":[{"summary":"MissedMutant","scenario":{"Mutant":{"name":"eq_true","function":{"function_name":"f"}}}}]}"#;
        let err = survivor_lines(fixture).unwrap_err(); // allow-unwrap
        assert!(err.contains("schema drift"));
        assert!(err.contains("file"));
        // A MissedMutant entry with no Mutant scenario at all is schema
        // drift and must fail loudly rather than be skipped.
        let fixture = br#"{"outcomes":[{"summary":"MissedMutant","scenario":{"Baseline":{"duration_secs":1.0}}}]}"#;
        let err = survivor_lines(fixture).unwrap_err(); // allow-unwrap
        assert!(err.contains("schema drift"));
        assert!(err.contains("scenario.Mutant"));
    }

    #[test]
    fn json_mode_relay_preserves_bytes() {
        let source = b"line one\nline two\n\xFFpartial";
        let mut sink = Vec::new();
        assert!(relay_child_stdout(&source[..], &mut sink).is_ok());
        // Lossy conversion, not a raw byte copy: the invalid 0xFF byte is
        // replaced, and no byte is dropped or reordered.
        let expected = String::from_utf8_lossy(source);
        assert_eq!(sink, expected.as_bytes());
    }

    #[test]
    fn classify_exit_truth_table() {
        let partial = || OutcomesEvidence {
            finalized: false,
            timed_out: 0,
        };
        let finalized = || OutcomesEvidence {
            finalized: true,
            timed_out: 0,
        };
        let finalized_timeout = || OutcomesEvidence {
            finalized: true,
            timed_out: 1,
        };

        // Ok rows of the D1 matrix.
        assert_eq!(classify_exit(Some(0), None), Ok(ExitClass::AllCaught));
        assert_eq!(
            classify_exit(Some(0), Some(finalized())),
            Ok(ExitClass::AllCaught)
        );
        assert_eq!(
            classify_exit(Some(2), Some(finalized())),
            Ok(ExitClass::Survivors)
        );
        assert_eq!(
            classify_exit(Some(3), Some(finalized_timeout())),
            Ok(ExitClass::CompletedWithTimeouts)
        );

        // Partial / absent evidence behind 0/2/3 is did-not-complete.
        for (code, evidence) in [
            (Some(0), Some(partial())),
            (Some(2), None),
            (Some(2), Some(partial())),
            (Some(3), None),
            (Some(3), Some(partial())),
        ] {
            let evidence_debug = format!("{evidence:?}");
            let err = classify_exit(code, evidence).unwrap_err(); // allow-unwrap
            assert!(
                err.contains("did not complete"),
                "exit {code:?} with {evidence_debug} must be did-not-complete: {err}"
            );
        }

        // Exit 3 + finalized outcomes naming zero timeouts is contradictory.
        let err = classify_exit(Some(3), Some(finalized())).unwrap_err(); // allow-unwrap
        assert!(
            err.contains("contradictory"),
            "exit 3 with no timed-out outcomes must be contradictory: {err}"
        );

        // Named operational codes ignore the evidence entirely.
        for code in [1, 4, 5, 6, 70] {
            for evidence in [None, Some(finalized())] {
                let err = classify_exit(Some(code), evidence).unwrap_err(); // allow-unwrap
                assert!(
                    err.contains("operational"),
                    "exit {code} must be an operational error: {err}"
                );
            }
        }

        // Killed by a signal, evidence ignored.
        for evidence in [None, Some(finalized())] {
            let err = classify_exit(None, evidence).unwrap_err(); // allow-unwrap
            assert!(
                err.contains("signal"),
                "signal errors must say signal: {err}"
            );
        }

        // Codes outside the pinned table are operational failures too.
        for evidence in [None, Some(finalized())] {
            let err = classify_exit(Some(101), evidence).unwrap_err(); // allow-unwrap
            assert!(
                err.contains("operational"),
                "unknown code must be operational: {err}"
            );
            assert!(
                err.contains("unknown"),
                "unknown code must say unknown: {err}"
            );
        }
    }

    #[test]
    fn outcomes_evidence_finalization_and_count() {
        let finalized = br#"{"outcomes":[{"summary":"Timeout","scenario":{"Mutant":{"file":"f.rs","name":"m"}}}],"end_time":"2026-12-06T00:00:00Z"}"#;
        assert_eq!(
            outcomes_evidence(finalized).unwrap(), // allow-unwrap
            OutcomesEvidence {
                finalized: true,
                timed_out: 1,
            }
        );
        let partial = br#"{"outcomes":[{"summary":"Timeout","scenario":{"Mutant":{"file":"f.rs","name":"m"}}}],"end_time":null}"#;
        assert_eq!(
            outcomes_evidence(partial).unwrap(), // allow-unwrap
            OutcomesEvidence {
                finalized: false,
                timed_out: 1,
            }
        );
    }

    #[test]
    fn outcomes_evidence_rejects_malformed_and_drift() {
        let err = outcomes_evidence(b"not json").unwrap_err(); // allow-unwrap
        assert!(
            err.contains("malformed"),
            "invalid JSON must be loud: {err}"
        );

        // A Timeout outcome must carry a Mutant scenario; its absence is
        // schema drift, not something to silently undercount.
        let drift = br#"{"outcomes":[{"summary":"Timeout","scenario":{"Baseline":{"duration_secs":1.0}}}],"end_time":"2026-12-06T00:00:00Z"}"#;
        let err = outcomes_evidence(drift).unwrap_err(); // allow-unwrap
        assert!(err.contains("schema drift"), "drift must be loud: {err}");

        // A present-but-null `Mutant` is not a Mutant OBJECT, so the single
        // parser rejects it: the evidence read fails as schema drift rather
        // than quietly excluding the entry.
        let null_mutant = br#"{"outcomes":[
            {"summary":"Timeout","scenario":{"Mutant":{"file":"f.rs","name":"m"}}},
            {"summary":"Timeout","scenario":{"Mutant":null}}
        ],"end_time":"2026-12-06T00:00:00Z"}"#;
        let err = outcomes_evidence(null_mutant).unwrap_err(); // allow-unwrap
        assert!(
            err.contains("schema drift"),
            "null Mutant must be drift: {err}"
        );
    }

    #[test]
    fn read_outcomes_evidence_missing_vs_malformed_vs_unreadable() {
        // No outcomes file at all is the zero-mutant no-op shape.
        let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
        let missing = dir.path().join("outcomes.json");
        assert_eq!(read_outcomes_evidence(&missing), Ok(None));

        // A present file that does not parse is schema drift.
        let malformed_dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
        let malformed = malformed_dir.path().join("outcomes.json");
        fs::write(&malformed, b"not json").expect("write fixture"); // allow-unwrap
        let err = read_outcomes_evidence(&malformed).unwrap_err(); // allow-unwrap
        assert!(err.contains("malformed"), "malformed fixture: {err}");

        // Reading a directory fails with a non-NotFound io error: that is
        // operational, never the no-op shape.
        let err = read_outcomes_evidence(dir.path()).unwrap_err(); // allow-unwrap
        assert!(
            err.contains("operational"),
            "directory read must be operational: {err}"
        );
        assert!(
            !err.contains("did not complete"),
            "directory read is not did-not-complete: {err}"
        );
    }

    #[test]
    fn timeout_entries_renders_and_rejects_drift() {
        let fixture = br#"{"outcomes":[
            {"summary":"CaughtMutant","scenario":{"Mutant":{"file":"a.rs","name":"caught","function":{"function_name":"f"}}}},
            {"summary":"MissedMutant","scenario":{"Mutant":{"file":"b.rs","name":"missed","function":{"function_name":"g"}}}},
            {"summary":"Timeout","scenario":{"Mutant":{"file":"c.rs","name":"t1","function":{"function_name":"h"}}}},
            {"summary":"Timeout","scenario":{"Mutant":{"file":"d.rs","name":"t2","function":{}}}}
        ]}"#;
        let entries = timeout_entries(fixture).unwrap(); // allow-unwrap
        assert_eq!(
            entries,
            vec![
                TimeoutRef {
                    file: "c.rs".to_string(),
                    function: Some("h".to_string()),
                    mutation: "t1".to_string(),
                },
                TimeoutRef {
                    file: "d.rs".to_string(),
                    function: None,
                    mutation: "t2".to_string(),
                },
            ]
        );

        // A Timeout entry without a Mutant scenario is loud schema drift.
        let drift = br#"{"outcomes":[{"summary":"Timeout","scenario":{"Baseline":{"duration_secs":1.0}}}]}"#;
        let err = timeout_entries(drift).unwrap_err(); // allow-unwrap
        assert!(err.contains("schema drift"), "drift must be loud: {err}");
        assert!(
            err.contains("scenario.Mutant"),
            "drift must name scenario.Mutant: {err}"
        );

        // A present-but-null Mutant is not the required Mutant OBJECT: it
        // takes the same loud drift path, never the missing-field path.
        let null_mutant = br#"{"outcomes":[{"summary":"Timeout","scenario":{"Mutant":null}}]}"#;
        let err = timeout_entries(null_mutant).unwrap_err(); // allow-unwrap
        assert!(
            err.contains("schema drift"),
            "null Mutant must be drift: {err}"
        );
        assert!(
            err.contains("scenario.Mutant"),
            "drift must name scenario.Mutant: {err}"
        );
    }

    #[test]
    fn timeout_summary_line_names_mutants() {
        let entries = vec![
            TimeoutRef {
                file: "a.rs".to_string(),
                function: Some("f1".to_string()),
                mutation: "m1".to_string(),
            },
            TimeoutRef {
                file: "b.rs".to_string(),
                function: None,
                mutation: "m2".to_string(),
            },
        ];
        assert_eq!(
            timeout_summary_line(&entries),
            Some(
                "mutants: run completed with 2 timed-out mutant(s): a.rs f1 m1; b.rs ? m2"
                    .to_string()
            )
        );
    }

    #[test]
    fn timeout_summary_line_empty_is_none() {
        assert_eq!(timeout_summary_line(&[]), None);
    }

    #[test]
    fn mixed_missed_and_timeout_both_reported() {
        let fixture = br#"{"outcomes":[
            {"summary":"MissedMutant","scenario":{"Mutant":{"file":"a.rs","name":"missed","function":{"function_name":"f"}}}},
            {"summary":"Timeout","scenario":{"Mutant":{"file":"b.rs","name":"slow","function":{"function_name":"g"}}}}
        ],"end_time":"2026-12-06T00:00:00Z"}"#;

        let survivors = survivor_lines(fixture).unwrap(); // allow-unwrap
        assert_eq!(survivors.len(), 1);
        assert!(survivors[0].contains("\"status\":\"MissedMutant\""));

        let entries = timeout_entries(fixture).unwrap(); // allow-unwrap
        assert_eq!(
            timeout_summary_line(&entries).unwrap(), // allow-unwrap
            "mutants: run completed with 1 timed-out mutant(s): b.rs g slow"
        );

        // The evidence the classifier consumes agrees with both surfaces.
        assert_eq!(
            outcomes_evidence(fixture).unwrap(), // allow-unwrap
            OutcomesEvidence {
                finalized: true,
                timed_out: 1,
            }
        );
    }

    #[test]
    fn mutants_version_probe_accepts_only_27_1_0() {
        assert_eq!(
            parse_version_output("cargo-mutants 27.1.0 (...)").unwrap(), // allow-unwrap
            "27.1.0"
        );
        assert!(
            presence_check(parse_version_output("cargo-mutants 27.1.0 (...)")).is_ok(),
            "the pinned version must be accepted"
        );
        let err = presence_check(parse_version_output("cargo-mutants 26.0.0 (...)")).unwrap_err(); // allow-unwrap
        assert!(err.contains("26.0.0"));
        assert!(err.contains("cargo install --locked cargo-mutants"));
        let err = presence_check(parse_version_output("oops")).unwrap_err(); // allow-unwrap
        assert!(err.contains("version output"));
    }

    #[test]
    fn mutants_baseline_globs_pinned() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.cargo/mutants.toml");
        let raw = fs::read_to_string(path).unwrap(); // allow-unwrap
        let parsed: toml::Value = toml::from_str(&raw).unwrap(); // allow-unwrap
        let globs = parsed.get("examine_globs").unwrap(); // allow-unwrap
        let globs: Vec<String> = globs
            .as_array()
            .unwrap() // allow-unwrap
            .iter()
            .map(|v| v.as_str().unwrap().to_string()) // allow-unwrap
            .collect();
        assert_eq!(
            globs,
            vec![
                "crates/camel-api/src/ssrf.rs",
                "crates/components/camel-mqtt/src/config.rs",
                "crates/components/camel-jms/src/config.rs",
            ]
        );
    }
}
