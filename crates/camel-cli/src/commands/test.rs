//! `camel test <FILE|DIR>...` — run declarative tests from `*.test.yaml`
//! documents.
//!
//! Each unit-tier document boots a lean `CamelContext` in-process, loads
//! its routes, delivers `direct:` inputs (capturing replies for
//! `expectReply` assertions), settles traffic, and evaluates
//! expectations against the real mock component. Reply assertion rows
//! flow through the same per-endpoint `PASS`/`FAIL` path. Each
//! scenario-tier document runs through the embedded FULL-tier boot
//! (partners → layered environment → composition root → teardown) when
//! this build provisions its wire schemes (`integration-http`:
//! `http`/`direct`; otherwise `fake` only, no boot), one `PASS`/`FAIL`
//! row per action. Documents execute in CLI
//! argument order, sequentially; a document-level error is reported and
//! execution continues with the next document. Every executed document
//! carries a `[lean]`/`[full]` tier annotation line (`full*` for unit
//! documents that derive FULL but execute on the lean boot). Exit codes: 0 all
//! pass; 1 any verdict-class failure (expectation, settle timeout,
//! scenario `receive-timeout` / `validation-mismatch`); 2 misuse,
//! unreadable file, parse error, and apparatus-class failures
//! (`doc-validation`, `tier-filter-collision`,
//! `action-transport-failure`, `partner-startup-failure`,
//! `infra-unavailable`, `shutdown-failure`) — precedence 2 > 1 > 0.
//!
//! Spec: openspec/changes/mock-declarative-testkit (design D2, D7),
//! openspec/changes/integration-tier-contract (ADR-0069 sections 1, 7).

mod beans;
mod declared;
pub mod document;
pub mod filters;
pub mod runner;
mod scenario;
// JUnit report writer + report types (consumed by run_tests_full).
mod junit;

#[cfg(test)]
mod document_tests;

#[cfg(test)]
mod driver_tests;

use std::collections::HashMap;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use camel_dsl::discovery::is_test_document;
use camel_integration_test::{DocumentInputs, Tier, derive_tier};
use clap::Args;

use document::parse_document;
use filters::TierFilter;
use runner::run_test_doc_with_defs;

/// CLI args for `camel test`.
#[derive(Args, Debug)]
pub struct TestArgs {
    /// Paths to `*.test.yaml` documents or directories to expand, in order.
    #[arg(value_name = "FILE|DIR", required = true)]
    pub files: Vec<PathBuf>,
    /// Write a JUnit XML report to this path after the run.
    #[arg(long, value_name = "FILE")]
    pub junit: Option<PathBuf>,
    /// Keep only documents whose displayed path matches this glob
    /// (repeatable; `*` does not cross `/`, `**` does).
    #[arg(long = "filter-file", value_name = "GLOB")]
    pub filter_files: Vec<String>,
    /// Keep only documents whose `expects` keys contain this endpoint name
    /// (repeatable; exact match).
    #[arg(long = "filter-endpoint", value_name = "NAME")]
    pub filter_endpoints: Vec<String>,
    /// Run only documents deriving the lean tier (unit tier).
    #[arg(long)]
    pub unit: bool,
    /// Run only documents deriving the full tier (integration tier).
    #[arg(long)]
    pub integration: bool,
}

/// Configuration for a `camel test` run.
///
/// `Default` yields the no-flags config: all files, no JUnit report, no
/// filters. All fields are honored by `run_tests_full` (files, JUnit report
/// path, compiled file globs, endpoint names, tier filter). An empty config
/// behaves exactly like the historical `run_tests`.
#[derive(Debug, Default)]
pub struct TestRunConfig {
    /// Paths to `*.test.yaml` documents or directories to expand, in order.
    pub files: Vec<PathBuf>,
    /// JUnit report path; `None` writes no report.
    pub junit: Option<PathBuf>,
    /// File glob filters; empty means no file filtering.
    pub filter_files: Vec<glob::Pattern>,
    /// Endpoint name filters; empty means no endpoint filtering.
    pub filter_endpoints: Vec<String>,
    /// Tier filter (`--unit` / `--integration`); `None` runs every tier.
    pub tier: Option<TierFilter>,
}

/// Build a `TestRunConfig` from parsed CLI args.
///
/// Compiles each `--filter-file` glob once. An invalid pattern, or both
/// tier flags together, is a misuse error: the dispatch prints it to
/// stderr and exits 2 before any document runs and before any report
/// path is touched.
pub fn config_from_args(args: &TestArgs) -> Result<TestRunConfig, String> {
    if args.unit && args.integration {
        return Err(filters::both_flags_message());
    }
    let tier = if args.unit {
        Some(TierFilter::Unit)
    } else if args.integration {
        Some(TierFilter::Integration)
    } else {
        None
    };
    let mut filter_files = Vec::with_capacity(args.filter_files.len());
    for glob in &args.filter_files {
        let pattern = glob::Pattern::new(glob)
            .map_err(|e| format!("invalid --filter-file pattern {glob}: {e}"))?;
        filter_files.push(pattern);
    }
    Ok(TestRunConfig {
        files: args.files.clone(),
        junit: args.junit.clone(),
        filter_files,
        filter_endpoints: args.filter_endpoints.clone(),
        tier,
    })
}

/// Outcome of a multi-document `camel test` run.
pub struct TestRunSummary {
    /// Process exit code: 0 all pass, 1 any failure, 2 any parse error.
    pub exit_code: i32,
    /// Number of endpoints that passed.
    pub passed: usize,
    /// Number of endpoints that failed.
    pub failed: usize,
    /// Number of parse-class entries (documents and expansion entries)
    /// skipped before producing rows; never counted in `passed` or
    /// `failed`.
    pub parse_errors: usize,
    /// Declared cases that produced no verdict row.
    pub not_run: usize,
}

/// Directory names skipped during expansion, at any depth.
const EXCLUDED_DIR_NAMES: [&str; 3] = ["target", ".git", "node_modules"];

/// Expand CLI path arguments into test documents, the explicitly named
/// subset, and structured errors.
///
/// File arguments pass through verbatim and are recorded in the
/// returned explicit set (canonicalized keys, raw-path fallback), so a
/// tier filter can distinguish a nonmatching document named on the
/// command line (`tier-filter-collision`, exit 2) from one found
/// through directory expansion (silent exclusion). Directory arguments
/// expand to the test documents found recursively, skipping `target`,
/// `.git`, and `node_modules` at any depth. Within one directory
/// argument the documents are byte-sorted; across arguments, CLI order
/// is preserved. Duplicates collapse to the first occurrence via
/// `canonicalize` (raw-path fallback when canonicalization fails). A
/// directory with no test documents yields an error naming it. Symlinked
/// directories are not followed during the walk (cycle safety);
/// non-directory entries whose name matches the test suffix are
/// collected regardless of file type.
///
/// Errors are `(path, message)` pairs carrying the bare message (no path
/// prefix); the print site formats `{path}: {message}`.
fn expand_test_paths(args: &[PathBuf]) -> (Vec<PathBuf>, HashSet<PathBuf>, Vec<(PathBuf, String)>) {
    let mut documents = Vec::new();
    let mut explicit = HashSet::new();
    let mut errors = Vec::new();
    let mut seen = HashSet::new();

    for arg in args {
        if arg.is_dir() {
            let mut found = Vec::new();
            collect_test_documents(arg, &mut found, &mut errors);
            found.sort_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
            if found.is_empty() {
                errors.push((arg.clone(), "no test documents found".to_string()));
            }
            for path in found {
                push_unique(path, &mut documents, &mut seen);
            }
        } else {
            let key = match std::fs::canonicalize(arg) {
                Ok(canonical) => canonical,
                Err(_) => arg.clone(),
            };
            explicit.insert(key);
            push_unique(arg.clone(), &mut documents, &mut seen);
        }
    }
    (documents, explicit, errors)
}

/// The canonicalized identity of a path, matching the keys
/// [`expand_test_paths`] records for explicitly named files.
fn explicit_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Recursively collect test documents under `dir` into `found`.
///
/// Directory entries named `target`, `.git`, or `node_modules` are skipped.
/// Symlinked directories are not followed (cycle safety); non-directory entries
/// whose name matches the test suffix are collected regardless of file type.
/// Unreadable entries push a `(path, message)` error pair naming the path.
fn collect_test_documents(
    dir: &Path,
    found: &mut Vec<PathBuf>,
    errors: &mut Vec<(PathBuf, String)>,
) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            errors.push((dir.to_path_buf(), e.to_string()));
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                errors.push((dir.to_path_buf(), e.to_string()));
                continue;
            }
        };
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(e) => {
                errors.push((path.clone(), e.to_string()));
                continue;
            }
        };
        if file_type.is_dir() {
            let name = entry.file_name();
            if !EXCLUDED_DIR_NAMES.iter().any(|excluded| name == *excluded) {
                collect_test_documents(&path, found, errors);
            }
        } else if is_test_document(&path) {
            found.push(path);
        }
    }
}

/// Push `path` unless a canonicalized duplicate was seen before.
///
/// `canonicalize` failure (e.g. a nonexistent file argument) falls back to
/// the raw path for dedup; it is not an error here — the runner's read step
/// owns nonexistent-file errors.
fn push_unique(path: PathBuf, documents: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>) {
    let key = match std::fs::canonicalize(&path) {
        Ok(canonical) => canonical,
        Err(_) => path.clone(),
    };
    if seen.insert(key) {
        documents.push(path);
    }
}

/// The 1-based ordinals of the discovered documents for namespace
/// minting, in byte-sorted order.
///
/// The ordinal is the position in the deterministic sorted
/// discovered-document list (ADR-0069 §4) — deliberately independent of
/// the EXECUTION list, which keeps the expansion contract (byte-sorted
/// within a directory, CLI order across arguments). The input slice is
/// not modified. More than
/// [`camel_integration_test::namespace::MAX_DOCUMENTS`] documents is a
/// load error naming the count.
fn namespace_ordinals(documents: &[PathBuf]) -> Result<Vec<(PathBuf, usize)>, String> {
    let mut sorted = documents.to_vec();
    sorted.sort_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
    camel_integration_test::namespace::check_discovery_cap(sorted.len())?;
    Ok(sorted
        .into_iter()
        .enumerate()
        .map(|(index, path)| (path, index + 1))
        .collect())
}

/// Keyed form of [`namespace_ordinals`] output: the canonicalized path
/// (raw-path fallback), the same identity [`push_unique`] deduplicates
/// on.
fn ordinal_map(ordinals: &[(PathBuf, usize)]) -> HashMap<PathBuf, usize> {
    ordinals
        .iter()
        .map(|(path, ordinal)| (explicit_key(path), *ordinal))
        .collect()
}

/// Mints one parsed scenario document's declared namespaces into its
/// harness layer (`minted_namespaces`) from the invocation run id and the
/// document's discovered-list ordinal.
///
/// The ordinal comes from [`namespace_ordinals`], never from the
/// execution loop position, so tier and endpoint filters cannot shift
/// it.
fn mint_scenario_namespaces(
    doc: &mut camel_integration_test::ScenarioDocument,
    path: &Path,
    run_id: &str,
    ordinals: &HashMap<PathBuf, usize>,
) -> Result<(), String> {
    let ordinal = ordinals
        .get(&explicit_key(path))
        .copied()
        .ok_or_else(|| format!("no discovered-document ordinal for {}", path.display()))?;
    camel_integration_test::namespace::apply_namespaces(
        &mut doc.minted_namespaces,
        &doc.namespaces,
        run_id,
        ordinal,
    )
}

/// The executed half of one parsed document: unit documents keep their
/// loaded route definitions for the run (loaded once, reused by the
/// runner); scenario documents keep the scenario itself.
enum LoadedDoc {
    /// Unit-tier document plus its loaded route definitions.
    Unit(
        Box<document::TestDocument>,
        Vec<camel_core::RouteDefinition>,
    ),
    /// Full-tier scenario document plus its resolved boot root: the
    /// nearest ancestor `Camel.toml` directory (the document's own
    /// directory is not enough for a nested document).
    Scenario(Box<camel_integration_test::ScenarioDocument>, PathBuf),
}

/// Derive the tier of one already-parsed unit-tier document from its
/// loaded route definitions: intercept map (verbatim keys, exact
/// `skipTo` subtractions) and the schemes its `inputs` and `expects`
/// name (`direct:` and the `mock:` scheme the parser normalizes away).
fn unit_tier(doc: &document::TestDocument, defs: &[camel_core::RouteDefinition]) -> Tier {
    let intercepts: Vec<(String, camel_core::intercept::InterceptAction)> = doc
        .intercepts
        .as_ref()
        .map(|map| {
            map.iter()
                .map(|(source, action)| (source.clone(), action.to_core_action()))
                .collect()
        })
        .unwrap_or_default();
    // `expects` keys are normalized to bare names; their scheme is
    // `mock:` by the parser's own validation.
    let mut unit_schemes: Vec<String> = vec!["mock".to_string(); doc.expects.len()];
    for input in &doc.inputs {
        unit_schemes.push(
            input
                .to
                .split_once(':')
                .map(|(head, _)| head.to_string())
                .unwrap_or_else(|| input.to.clone()),
        );
    }
    let inputs = DocumentInputs {
        has_scenario: false,
        intercepts: &intercepts,
        unit_schemes: &unit_schemes,
    };
    derive_tier(defs, &inputs)
}

/// The tier annotation label: `lean` for lean-derived documents, `full`
/// for scenario documents, and `full*` for unit documents that derive
/// FULL but execute on the lean registry — honest advertisement, since
/// the lean set is pinned by ADR-0064 and is not grown for unit
/// documents.
fn tier_label(unit: bool, tier: Tier) -> &'static str {
    match (unit, tier) {
        (true, Tier::Lean) => "lean",
        (true, Tier::Full) => "full*",
        _ => "full",
    }
}

/// Run every test document in CLI argument order, sequentially.
///
/// A document-level error (unreadable file, parse error, boot failure)
/// is reported to `err` and execution continues with the next document.
/// Per endpoint (unit tier) or per scenario action (full tier), one
/// `PASS`/`FAIL` line is written to `out`, preceded by one tier
/// annotation line per executed document. Exit precedence when classes
/// mix: any parse-error, misuse, or apparatus class ⇒ 2, else any
/// verdict failure ⇒ 1, else 0. Apparatus classes are the ADR-0069
/// section 7 failures (`action-transport-failure`,
/// `partner-startup-failure`, `shutdown-failure`, `infra-unavailable`)
/// plus `doc-validation` and `tier-filter-collision`.
///
/// `config.filter_files` narrows the expanded set before any document
/// is read (glob semantics: `*` does not cross `/`); the tier filter
/// (`--unit` / `--integration`) applies after parsing and tier
/// derivation — necessarily, since the tier is content-derived: a
/// nonmatching expanded document is excluded silently, a nonmatching
/// explicitly named document fails with `tier-filter-collision` and
/// exit 2. `config.filter_endpoints` narrows file-admitted documents
/// to those whose `expects` keys contain a given name (scenario
/// documents declare no `expects`, so an endpoint filter excludes
/// them). A filter set with no surviving document is misuse: a stderr
/// error naming the filters, exit 2. `config.junit` writes a JUnit
/// report after the summary line; a write failure is a stderr message
/// and exit 2. An empty config behaves exactly like the historical
/// `run_tests`.
pub async fn run_tests_full(
    config: &TestRunConfig,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> TestRunSummary {
    let mut passed = 0usize;
    let mut failed = 0usize;
    // Document-level failures that produced no rows: unit documents and
    // scenario documents whose boot fails flow through this same channel.
    let mut parse_error_names: Vec<String> = Vec::new();
    let mut had_apparatus = false;
    let mut had_misuse = false;
    let mut any_survivor = false;

    let (documents, explicit, expansion_errors) = expand_test_paths(&config.files);
    // Discovery-time document cap (ADR-0069 §4): more than 9999 discovered
    // documents is a load error reported before any document is parsed.
    if let Err(message) = camel_integration_test::namespace::check_discovery_cap(documents.len()) {
        return discovery_cap_failure(err, message);
    }
    // Namespace ordinals read the byte-sorted discovered list only; the
    // execution list below keeps the expansion order contract.
    let ordinals = match namespace_ordinals(&documents) {
        Ok(ordinals) => ordinals,
        Err(message) => return discovery_cap_failure(err, message),
    };
    let ordinal_by_key = ordinal_map(&ordinals);
    // One run id per invocation, shared by every document (ADR-0069 §4).
    let run_id = camel_integration_test::namespace::generate_run_id();
    // Every expansion error becomes one `ExpansionReport` (name = displayed
    // path, error = bare message) consumed by the JUnit writer after the loop.
    let mut expansion_reports: Vec<junit::ExpansionReport> = Vec::new();
    for (path, message) in &expansion_errors {
        parse_error_names.push(path.display().to_string());
        let _ = writeln!(err, "{}: {message}", path.display());
        expansion_reports.push(junit::ExpansionReport {
            name: path.display().to_string(),
            error: message.clone(),
        });
    }

    // File filter: applied after expansion, before any document is read.
    // A document is admitted iff its ENTIRE displayed-path string matches
    // any pattern; `*` does not cross `/` (require_literal_separator).
    let any_filter = !config.filter_files.is_empty()
        || !config.filter_endpoints.is_empty()
        || config.tier.is_some();
    let mut admitted: Vec<&PathBuf> = Vec::new();
    if config.filter_files.is_empty() {
        admitted.extend(documents.iter());
    } else {
        let options = glob::MatchOptions {
            require_literal_separator: true,
            ..glob::MatchOptions::new()
        };
        for path in &documents {
            let displayed = path.display().to_string();
            if config
                .filter_files
                .iter()
                .any(|pattern| pattern.matches_with(&displayed, options))
            {
                admitted.push(path);
            }
        }
    }

    let mut doc_reports: Vec<junit::DocReport> = Vec::new();
    for path in admitted {
        let parent_dir = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => {
                parse_error_names.push(path.display().to_string());
                any_survivor = true;
                let _ = writeln!(err, "{}: {e}", path.display());
                doc_reports.push(junit::DocReport {
                    path: path.clone(),
                    rows: Vec::new(),
                    doc_error: Some(e.to_string()),
                    tier: None,
                    declared: Vec::new(),
                });
                continue;
            }
        };
        let parsed = parse_document(path, &text).and_then(|mut doc| {
            // Scenario documents carry the harness-minted namespaces from
            // the invocation run id and their discovered-list ordinal,
            // independent of every filter and of the execution position.
            if let document::ParsedDocument::Scenario(scenario) = &mut doc {
                mint_scenario_namespaces(scenario, path, &run_id, &ordinal_by_key)?;
            }
            Ok(doc)
        });
        let doc = match parsed {
            Ok(doc) => doc,
            Err(e) => {
                parse_error_names.push(path.display().to_string());
                any_survivor = true;
                let _ = writeln!(err, "{}: {e}", path.display());
                doc_reports.push(junit::DocReport {
                    path: path.clone(),
                    rows: Vec::new(),
                    doc_error: Some(e),
                    tier: None,
                    declared: Vec::new(),
                });
                continue;
            }
        };
        // Declared labels are computed once here, before the parsed
        // document is consumed by the tier-load match: the later branch
        // sites can no longer borrow it.
        let declared = declared::declared_labels(&doc);
        // Tier derivation: scenario documents are FULL unconditionally;
        // unit documents need their route source loaded (the same load
        // the runner performs, done once here and reused for the run).
        let loaded_tier = match doc {
            document::ParsedDocument::Scenario(scenario) => {
                // The scenario boot anchors its sealed config and
                // `routeFilesFromRoot` at the nearest ancestor
                // `Camel.toml` directory — the same strict walk the
                // LEAN tier uses for `routeFilesFromRoot`. No ancestor
                // means the document cannot boot: the same named,
                // per-document exit-2 failure an unreadable document
                // gets (rc-jjzy5).
                match runner::find_camel_toml_root(&parent_dir) {
                    Some(root) => Ok((Tier::Full, LoadedDoc::Scenario(scenario, root))),
                    None => {
                        parse_error_names.push(path.display().to_string());
                        any_survivor = true;
                        let message = format!(
                            "no Camel.toml ancestor for scenario document {}",
                            path.display()
                        );
                        let _ = writeln!(err, "{message}");
                        doc_reports.push(junit::DocReport {
                            path: path.clone(),
                            rows: Vec::new(),
                            doc_error: Some(message),
                            tier: None,
                            declared,
                        });
                        continue;
                    }
                }
            }
            document::ParsedDocument::Unit(unit_doc) => runner::load_routes(&unit_doc, &parent_dir)
                .await
                .map(|defs| (unit_tier(&unit_doc, &defs), LoadedDoc::Unit(unit_doc, defs))),
        };
        let (tier, loaded) = match loaded_tier {
            Ok(pair) => pair,
            Err(e) => {
                parse_error_names.push(path.display().to_string());
                any_survivor = true;
                let _ = writeln!(err, "{}: {e}", path.display());
                doc_reports.push(junit::DocReport {
                    path: path.clone(),
                    rows: Vec::new(),
                    doc_error: Some(e),
                    tier: None,
                    declared,
                });
                continue;
            }
        };
        let unit = matches!(&loaded, LoadedDoc::Unit(..));
        let label = tier_label(unit, tier);
        // The honesty predicate, computed once: FULL-derived unit
        // documents execute on the lean registry (ADR-0064) and get the
        // `full*` label, the advisory, and the failure hint.
        let full_star = unit && matches!(tier, Tier::Full);
        // Tier filter: a nonmatching explicitly named document collides
        // (exit 2); a nonmatching expanded document is excluded silently
        // (no stdout, no counts, no junit rows).
        if let Some(filter) = config.tier
            && !filter.selects(tier)
        {
            if explicit.contains(&explicit_key(path)) {
                parse_error_names.push(path.display().to_string());
                any_survivor = true;
                let message = filters::collision_message(filter, label);
                let _ = writeln!(err, "{}: {message}", path.display());
                doc_reports.push(junit::DocReport {
                    path: path.clone(),
                    rows: Vec::new(),
                    doc_error: Some(message),
                    tier: Some(label),
                    // A collision document declares nothing (design D8).
                    declared: Vec::new(),
                });
            }
            continue;
        }
        // Endpoint filter: run iff `expects` keys contain any given
        // name; filtered-out documents produce no rows, no counts, no
        // DocReport. Scenario documents declare no `expects`, so any
        // endpoint filter excludes them.
        if !config.filter_endpoints.is_empty() {
            let matches = match &loaded {
                LoadedDoc::Unit(unit_doc, _) => config
                    .filter_endpoints
                    .iter()
                    .any(|name| unit_doc.expects.contains_key(name)),
                LoadedDoc::Scenario(..) => false,
            };
            if !matches {
                continue;
            }
        }
        any_survivor = true;
        if let LoadedDoc::Unit(unit_doc, _) = &loaded
            && let Some(stubs) = unit_doc.repository_stubs()
        {
            let pairs: Vec<String> = stubs
                .stub_pairs()
                .iter()
                .map(|(kind, name)| format!("{kind}={name}"))
                .collect();
            if !pairs.is_empty() {
                let _ = writeln!(
                    err,
                    "R-REPOSITORY-STUB: {} stubbed as memory; backend semantics not exercised (cache: prefix purge, TTL/stale timing, disk offload, stats; idempotent/claim-check: persistence; all: backend failure) — cover them in the integration tier",
                    pairs.join(" ")
                );
            }
        }
        // Tier annotation: one line per executed document.
        let _ = writeln!(out, "{} [{label}]", path.display());
        // Honest advertisement (ADR-0064): a unit document that derives
        // FULL still executes on the lean registry; name the gap before
        // the run.
        if full_star {
            let _ = writeln!(
                err,
                "R-UNIT-FULL: derived full, executed on the lean registry (direct, log, mock, seda, timer — ADR-0064); components outside the lean set need a scenario document"
            );
        }
        match loaded {
            LoadedDoc::Scenario(scenario, root) => {
                let result = scenario::run_scenario_doc(&scenario, &root).await;
                if let Some(doc_error) = result.doc_error {
                    had_apparatus = true;
                    parse_error_names.push(path.display().to_string());
                    let _ = writeln!(err, "{}: {doc_error}", path.display());
                    doc_reports.push(junit::DocReport {
                        path: path.clone(),
                        rows: Vec::new(),
                        doc_error: Some(doc_error),
                        tier: Some(label),
                        declared,
                    });
                    continue;
                }
                if result.apparatus {
                    had_apparatus = true;
                }
                for row in &result.action_results {
                    match &row.outcome {
                        Ok(()) => {
                            passed += 1;
                            let _ = writeln!(out, "PASS {}#{}", path.display(), row.endpoint);
                        }
                        Err(detail) => {
                            failed += 1;
                            let _ = writeln!(
                                out,
                                "FAIL {}#{} — {detail}",
                                path.display(),
                                row.endpoint
                            );
                        }
                    }
                }
                doc_reports.push(junit::DocReport {
                    path: path.clone(),
                    rows: result.action_results,
                    doc_error: None,
                    tier: Some(label),
                    declared,
                });
            }
            LoadedDoc::Unit(unit_doc, defs) => {
                let result = run_test_doc_with_defs(&unit_doc, &parent_dir, defs).await.0;
                if let Some(doc_error) = result.doc_error {
                    parse_error_names.push(path.display().to_string());
                    // Actionable lean miss (ADR-0064): a FULL-derived unit
                    // document's doc-level failure carries the registry
                    // truth and the scenario alternative — tier-derived
                    // only, no error-text matching.
                    let doc_error = if full_star {
                        format!(
                            "{doc_error} — unit documents execute on the lean registry (direct, log, mock, seda, timer); use a scenario document for wasm and other full-boot components"
                        )
                    } else {
                        doc_error
                    };
                    let _ = writeln!(err, "{}: {doc_error}", path.display());
                    doc_reports.push(junit::DocReport {
                        path: path.clone(),
                        rows: Vec::new(),
                        doc_error: Some(doc_error),
                        tier: Some(label),
                        declared,
                    });
                    continue;
                }
                for er in &result.endpoint_results {
                    match &er.outcome {
                        Ok(()) => {
                            passed += 1;
                            match &er.detail {
                                Some(d) => {
                                    let _ = writeln!(
                                        out,
                                        "PASS {}#{} — {d}",
                                        path.display(),
                                        er.endpoint
                                    );
                                }
                                None => {
                                    let _ =
                                        writeln!(out, "PASS {}#{}", path.display(), er.endpoint);
                                }
                            }
                        }
                        Err(detail) => {
                            failed += 1;
                            let _ =
                                writeln!(out, "FAIL {}#{} — {detail}", path.display(), er.endpoint);
                        }
                    }
                }
                doc_reports.push(junit::DocReport {
                    path: path.clone(),
                    rows: result.endpoint_results,
                    doc_error: None,
                    tier: Some(label),
                    declared,
                });
            }
        }
    }
    if any_filter && !any_survivor {
        // A non-survivor is a document that was not file-admitted, or
        // parsed but excluded by the endpoint or tier filter; read/parse
        // failures of file-admitted documents count as survivors.
        had_misuse = true;
        let _ = writeln!(err, "{}", filter_misuse_message(config));
    }

    // Declared-vs-produced accounting for the summary segment: attempted
    // documents, those that ran to completion, declared cases across all
    // reports, and declared cases with no verdict row.
    let attempted = doc_reports.len();
    let completed = doc_reports
        .iter()
        .filter(|report| report.doc_error.is_none())
        .count();
    let total_declared: usize = doc_reports.iter().map(|report| report.declared.len()).sum();
    let not_run: usize = doc_reports
        .iter()
        .filter(|report| !report.declared.is_empty())
        .map(|report| declared::not_run_deficit(&report.declared, &report.rows))
        .sum();

    // Derived: every parse-class site records its name; see parse_error_names.
    let had_parse_error = !parse_error_names.is_empty();
    let mut exit_code = if had_parse_error || had_misuse || had_apparatus {
        2
    } else if failed > 0 {
        1
    } else {
        0
    };
    let n = parse_error_names.len();
    if n > 0 {
        let noun = if n == 1 { "doc" } else { "docs" };
        let _ = writeln!(
            err,
            "{n} parse-error {noun} (skipped): {}",
            parse_error_names.join(", ")
        );
    }
    let mut summary_line = format!("{passed} passed, {failed} failed");
    if not_run > 0 {
        summary_line.push_str(&format!(", {not_run} not run"));
    }
    if n > 0 {
        let noun = if n == 1 { "doc" } else { "docs" };
        summary_line.push_str(&format!(", {n} parse-error {noun} (skipped)"));
    }
    if not_run > 0 {
        summary_line.push_str(&format!(" — {total_declared} cases"));
        if attempted > completed {
            summary_line.push_str(&format!(" in {attempted} docs"));
        }
    }
    let _ = writeln!(out, "{summary_line}");
    // JUnit report: written on exit-0/1/2 runs alike, after the human
    // summary line. A write failure is stderr + exit 2 (raise only).
    if let Some(path) = &config.junit
        && let Err(e) = junit::write_report(path, &expansion_reports, &doc_reports)
    {
        let _ = writeln!(err, "failed to write {}: {e}", path.display());
        if exit_code < 2 {
            exit_code = 2;
        }
    }
    TestRunSummary {
        exit_code,
        passed,
        failed,
        parse_errors: parse_error_names.len(),
        not_run,
    }
}

/// Reports a discovery-cap load error to `err` and returns the exit-2
/// summary, before any document is read, parsed, or filtered.
fn discovery_cap_failure(err: &mut dyn Write, message: String) -> TestRunSummary {
    let _ = writeln!(err, "{message}");
    TestRunSummary {
        exit_code: 2,
        passed: 0,
        failed: 0,
        parse_errors: 1,
        not_run: 0,
    }
}

/// Render the zero-survivors misuse error naming the given filters.
///
/// Lists only the kinds that were given, values space-separated in CLI
/// order: `no test documents matched --filter-file {f1} {f2}
/// --filter-endpoint {e1}`.
fn filter_misuse_message(config: &TestRunConfig) -> String {
    let mut message = String::from("no test documents matched");
    if let Some(filter) = config.tier {
        message.push(' ');
        message.push_str(filter.flag_name());
    }
    if !config.filter_files.is_empty() {
        message.push_str(" --filter-file");
        for pattern in &config.filter_files {
            message.push(' ');
            message.push_str(pattern.as_str());
        }
    }
    if !config.filter_endpoints.is_empty() {
        message.push_str(" --filter-endpoint");
        for name in &config.filter_endpoints {
            message.push(' ');
            message.push_str(name);
        }
    }
    message
}

/// Run every test document in CLI argument order, sequentially, with no
/// filters and no JUnit report (the historical entry point).
pub async fn run_tests(
    files: &[PathBuf],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> TestRunSummary {
    let config = TestRunConfig {
        files: files.to_vec(),
        ..Default::default()
    };
    run_tests_full(&config, out, err).await
}
