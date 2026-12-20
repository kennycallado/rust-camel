//! Corpus zero-false-positives gate for `camel lint`.
//!
//! Discovers every in-tree route file (`examples/**/*.{yaml,json}` and
//! `crates/**/tests/fixtures/**/*.{yaml,json}`), runs the production lint
//! catalog over each, and asserts that the set of emitted diagnostics exactly
//! matches the committed baseline (`fixtures/lint-corpus-baseline.ron`).
//!
//! Contract (Task 3.2 of `openspec/changes/add-camel-lint`):
//! - every emitted diagnostic MUST be in the baseline (a diagnostic outside
//!   the baseline is a false positive — the gate names the file + code);
//! - every baseline diagnostic MUST be emitted (a missing one is a regression
//!   — a real defect may have been fixed, or a rule weakened).
//!
//! The baseline contains ONLY agreed real defects and expected by-design
//! notes (e.g. `unverified-scheme` Info for components intentionally skipped
//! by `register_builtin_components_for_lint`). Suspected false positives are
//! reported, never baselined.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use camel_cli::commands::lint::{is_stagec_exempt_path, production_engine};
use camel_lint::DiagnosticCode;

/// (DiagnosticCode Display string, Severity Display string) per file.
type CodeSev = (String, String);
/// file-relative-path -> set of (code, severity).
type EmittedMap = BTreeMap<String, BTreeSet<CodeSev>>;

/// Whether a discovered path sits under a cargo `target/` directory (a
/// build-artifact tree, never a route file). See `discover_corpus` doc.
fn is_build_artifact(p: &Path) -> bool {
    p.components().any(|c| c.as_os_str() == "target")
}

/// Workspace root, resolved from this crate's manifest dir.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("workspace root canonicalizes")
}

/// Glob `pattern` (absolute) and append matches to `out`.
fn collect(pattern: &str, out: &mut BTreeSet<PathBuf>) {
    for entry in glob::glob(pattern).expect("glob pattern compiles") {
        match entry {
            Ok(p) => {
                out.insert(p);
            }
            Err(e) => panic!("glob iteration error on `{pattern}`: {e}"),
        }
    }
}

/// Discover + dedup the corpus, returning (relative_path_string, full_path).
///
/// Globs (per Task 3.2): `examples/**/*.{yaml,json}` and
/// `crates/**/tests/fixtures/**/*.{yaml,json}`, deduplicated. The crates
/// glob is scoped to `tests/fixtures` so non-route files (schema JSON,
/// template routes, example data) stay out of the gate.
///
/// `examples/validator/schemas/` is also excluded: those YAML/JSON files are
/// JSON-Schema payload definitions for the validator component (they carry
/// top-level `type`/`properties`/`required`), not route definitions, so
/// linting them as routes would emit spurious R-SCHEMA errors.
///
/// Reserved-document files (`*.test.yaml`, `*.job.yaml` and their `.yml`
/// twins) are excluded too: test documents belong to the declarative
/// mock testkit (`routeFiles`/`inputs`/`expects` keys) and job documents
/// to `camel job` — neither is a route definition, and linting them as
/// routes would emit spurious R-SCHEMA errors the same way. The
/// exclusion uses `camel_dsl::discovery::is_reserved_document`, the same
/// predicate `camel lint` and route discovery apply, so the gate cannot
/// drift from the runtime skip.
///
/// Paths under any `target/` directory are excluded: nested guest crates
/// (`examples/*/guest`, `crates/**/tests/fixtures/*-guest`) are built with
/// `cargo build --target wasm32-wasip2`, which leaves gitignored `target/`
/// dirs whose fingerprint `*.json` files match the corpus globs but are
/// build artifacts, not route files (rc-l4tc). Route files never live under
/// a cargo `target/` directory, so the component test cannot over-match.
fn discover_corpus() -> Vec<(String, PathBuf)> {
    let root = workspace_root();
    let mut found = BTreeSet::new();
    for ext in ["yaml", "yml", "json"] {
        let pat = root
            .join("examples")
            .join("**")
            .join(format!("*.{ext}"))
            .to_string_lossy()
            .into_owned();
        collect(&pat, &mut found);
        let pat = root
            .join("crates")
            .join("**")
            .join("tests")
            .join("fixtures")
            .join("**")
            .join(format!("*.{ext}"))
            .to_string_lossy()
            .into_owned();
        collect(&pat, &mut found);
    }
    // Exclude non-route payload schemas and camel-test documents (see
    // function doc). The test-document predicate is shared with discovery
    // and `camel lint`.
    let excluded = root.join("examples").join("validator").join("schemas");
    found
        .into_iter()
        .filter(|p| !p.starts_with(&excluded))
        .filter(|p| !camel_dsl::discovery::is_reserved_document(p))
        .filter(|p| !is_build_artifact(p))
        .map(|p| {
            let rel = p
                .strip_prefix(&root)
                .unwrap_or_else(|_| panic!("corpus path {p:?} not under workspace root {root:?}"))
                .to_string_lossy()
                .into_owned();
            (rel, p)
        })
        .collect()
}

/// Run the engine over the whole corpus, returning the emitted map.
async fn run_corpus() -> EmittedMap {
    let engine = production_engine()
        .await
        .expect("production engine builds for corpus gate");
    let corpus = discover_corpus();
    assert!(
        !corpus.is_empty(),
        "corpus glob found zero files — discovery is broken"
    );

    let mut emitted: EmittedMap = BTreeMap::new();
    for (rel, full) in &corpus {
        let source = std::fs::read_to_string(full)
            .unwrap_or_else(|e| panic!("read corpus file {full:?}: {e}"));
        // Mirror the CLI's Stage C fixture-path exemption: component test
        // fixtures under a `tests/fixtures/` pair have their R-MOCK
        // diagnostics suppressed (they legitimately send to `mock:`).
        let exempt = is_stagec_exempt_path(full);
        for diag in engine.lint(&source) {
            if exempt && diag.code == DiagnosticCode::RMock {
                continue;
            }
            emitted
                .entry(rel.clone())
                .or_default()
                .insert((diag.code.to_string(), diag.severity.to_string()));
        }
    }
    emitted
}

/// Parse the baseline RON into an EmittedMap.
fn load_baseline() -> EmittedMap {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lint-corpus-baseline.ron");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read baseline {path:?}: {e}"));
    let list: Vec<(String, Vec<CodeSev>)> =
        ron::from_str(&text).unwrap_or_else(|e| panic!("parse baseline RON: {e}"));
    let mut map: EmittedMap = BTreeMap::new();
    for (file, codes) in list {
        for cs in codes {
            map.entry(file.clone()).or_default().insert(cs);
        }
    }
    map
}

/// Compare emitted against baseline. Returns the list of failures (empty on
/// match). Two failure kinds: false-positive (emitted not in baseline) and
/// missing-regression (baseline not emitted).
fn compare(emitted: &EmittedMap, baseline: &EmittedMap) -> Vec<String> {
    let mut failures = Vec::new();

    // False positives: emitted \ baseline.
    for (file, codes) in emitted {
        let base = baseline.get(file);
        for cs in codes {
            if !base.is_some_and(|b| b.contains(cs)) {
                failures.push(format!(
                    "FALSE-POSITIVE: {file} emits {}({}) not in baseline",
                    cs.0, cs.1
                ));
            }
        }
    }

    // Missing regressions: baseline \ emitted.
    for (file, codes) in baseline {
        let got = emitted.get(file);
        for cs in codes {
            if !got.is_some_and(|g| g.contains(cs)) {
                failures.push(format!(
                    "MISSING-REGRESSION: {file} baseline {}({}) not emitted",
                    cs.0, cs.1
                ));
            }
        }
    }

    failures
}

#[tokio::test]
async fn corpus_zero_false_positives() {
    let emitted = run_corpus().await;
    let baseline = load_baseline();
    let failures = compare(&emitted, &baseline);
    if !failures.is_empty() {
        panic!(
            "corpus gate failed ({} mismatch(es)):\n  - {}\n\n\
             If these are real defects, add them to \
             tests/fixtures/lint-corpus-baseline.ron with a justification.\n\
             If they are suspected false positives, report them — do NOT \
             baseline.",
            failures.len(),
            failures.join("\n  - ")
        );
    }
}

#[tokio::test]
async fn corpus_gate_detects_false_positive() {
    // Self-contained probe: run the real corpus, then inject a sentinel
    // diagnostic that the production catalog never emits, and assert the
    // gate's "emitted ⊄ baseline" branch fires and names the file + code.
    // This does NOT pollute the real gate (no permanent rule/rule injection).
    let mut emitted = run_corpus().await;
    let baseline = load_baseline();

    // Pick any corpus file; inject a sentinel code guaranteed absent from the
    // baseline (the catalog never emits `LINT-GATE-PROBE`).
    let probe_file = emitted
        .keys()
        .next()
        .cloned()
        .expect("corpus non-empty for FP probe");
    emitted
        .entry(probe_file.clone())
        .or_default()
        .insert(("LINT-GATE-PROBE".to_string(), "error".to_string()));

    let failures = compare(&emitted, &baseline);
    assert!(
        !failures.is_empty(),
        "gate must FAIL when an unbasetined diagnostic is emitted"
    );
    let named = failures
        .iter()
        .any(|f| f.contains(&probe_file) && f.contains("LINT-GATE-PROBE"));
    assert!(
        named,
        "gate failure must name the file + code; got:\n  - {}",
        failures.join("\n  - ")
    );
}

#[test]
fn build_artifact_paths_are_excluded() {
    use std::path::Path;

    // Guest-crate build trees (rc-l4tc): fingerprint JSON under a nested
    // cargo `target/` dir must not enter the corpus.
    assert!(is_build_artifact(Path::new(
        "/ws/examples/wasm-source-webhook/guest/target/wasm32-wasip2/release/deps/foo.json"
    )));
    assert!(is_build_artifact(Path::new(
        "/ws/crates/components/camel-component-wasm/tests/fixtures/conflicting-bind-guest/target/debug/.fingerprint/x.json"
    )));
    // Real corpus files (no `target` path component) stay in.
    assert!(!is_build_artifact(Path::new(
        "/ws/examples/wasm-source-webhook/routes/webhook.yaml"
    )));
    assert!(!is_build_artifact(Path::new(
        "/ws/crates/camel-cli/tests/fixtures/lint-corpus-baseline.ron"
    )));
}

#[tokio::test]
async fn corpus_contains_no_build_artifacts() {
    let corpus = discover_corpus();
    let leaked: Vec<_> = corpus
        .iter()
        .filter(|(_, p)| is_build_artifact(p))
        .map(|(rel, _)| rel.clone())
        .collect();
    assert!(
        leaked.is_empty(),
        "corpus must not contain target/ build artifacts; leaked: {leaked:?}"
    );
}

/// Lock for the plain `ws://` route (rc-32bti, rc-zjdqk): the fixture must
/// emit **zero** diagnostics from the production engine.
///
/// Catches a regression of rc-zjdqk's `default = ""` on the camel-ws
/// `subprotocols` URI option: reverting that default makes the option
/// required metadata again, so `R-URI-known:missing-required-option` fires on
/// the plain URI (no query options) and this assertion fails with the
/// observed diagnostics.
///
/// Act B is a non-vacuity control: the same engine on a `?unknownopt=1`
/// variant must emit `R-URI-known:unknown-option`, proving the catalog and
/// ws metadata registration are live, so Act A cannot pass through a
/// silently-broken catalog.
#[tokio::test]
async fn ws_plain_uri_emits_no_diagnostics() {
    let path =
        workspace_root().join("crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml");
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read ws plain-uri fixture {path:?}: {e}"));
    let engine = production_engine()
        .await
        .expect("production engine builds for ws lock test");

    // Act A (the lock): raw engine output, no R-MOCK filtering.
    let diags = engine.lint(&source);
    assert!(
        diags.is_empty(),
        "plain ws:// route must emit no diagnostics after rc-zjdqk; got: {diags:?}"
    );

    // Act B (non-vacuity control): an unknown query option must still be
    // reported, proving ws metadata is registered and the rule is live.
    let control = "routes:\n  - id: ws-control\n    from: \"ws://localhost:8080/path?unknownopt=1\"\n    steps:\n      - log: \"ready\"\n";
    let control_diags = engine.lint(control);
    assert!(
        control_diags
            .iter()
            .any(|d| d.code.to_string() == "R-URI-known:unknown-option"),
        "ws control route must emit R-URI-known:unknown-option; got: {control_diags:?}"
    );
}

/// Corpus-membership proof (rc-32bti): `discover_corpus()` must return the
/// plain-ws fixture.
///
/// `run_corpus` records diagnostics, so a zero-diagnostic fixture proves
/// nothing about discovery by itself; if discovery ever skipped this file,
/// the zero-diagnostics lock would silently lose its witness.
#[test]
fn ws_plain_uri_fixture_is_discovered() {
    let expected = "crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml";
    let rels: Vec<String> = discover_corpus().into_iter().map(|(rel, _)| rel).collect();
    assert!(
        rels.iter().any(|rel| rel == expected),
        "corpus discovery must include `{expected}`; discovered: {rels:?}"
    );
}

/// Lock for the REST `response.headers` fixture (bd rc-sy2zg, rc-ni8qu): the
/// fixture must emit **zero** diagnostics from the production engine.
///
/// `response.headers` is a free-form map (arbitrary header names -> values),
/// so the R-URI-known walk must treat the whole map as an OPAQUE leaf. Before
/// rc-ni8qu, header entries named `uri`/`to`/`endpoints` were walked as DSL
/// keys: `uri: "timer:foo?frequency=1s"` was misread as a timer endpoint and
/// its unknown `frequency` option flagged.
///
/// Act B is a non-vacuity control: mutating only the operation-level `to:`
/// to `timer:foo?frequency=1s` must emit exactly ONE
/// `R-URI-known:unknown-option` diagnostic, anchored at the `frequency`
/// option inside the mutated operation-level assignment (the opaque header
/// copy stays silent — a leak would add a second diagnostic).
#[tokio::test]
async fn rest_response_headers_fixture_emits_no_diagnostics() {
    let path = workspace_root()
        .join("crates/camel-cli/tests/fixtures/lint-corpus/rest-response-headers.yaml");
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read rest response-headers fixture {path:?}: {e}"));
    let engine = production_engine()
        .await
        .expect("production engine builds for rest response-headers lock test");

    // Act A (the lock): raw engine output, no R-MOCK filtering.
    let diags = engine.lint(&source);
    assert!(
        diags.is_empty(),
        "response.headers fixture must emit no diagnostics after rc-ni8qu; got: {diags:?}"
    );

    // Act B (non-vacuity control): an unknown query option on the
    // operation-level `to:` must still be reported, proving the catalog and
    // rule are live, while the opaque header copy stays silent.
    let mutated = "to: \"timer:foo?frequency=1s\"";
    let control = source.replace("to: \"direct:ok\"", mutated);
    assert_ne!(control, source, "control mutation must apply");
    let op = control
        .find(mutated)
        .expect("mutated operation to: present");
    let expected = op + mutated.find("frequency").expect("frequency in mutated to:");
    let unknown: Vec<_> = engine
        .lint(&control)
        .into_iter()
        .filter(|d| d.code.to_string() == "R-URI-known:unknown-option")
        .collect();
    assert_eq!(
        unknown.len(),
        1,
        "control must emit exactly one R-URI-known:unknown-option (header copy opaque); got: {unknown:?}"
    );
    assert_eq!(
        unknown[0].span.start, expected,
        "diagnostic must anchor at operation-level `frequency`; got span {:?}",
        unknown[0].span
    );
}

/// Corpus-membership proof (bd rc-sy2zg): `discover_corpus()` must return
/// the REST response-headers fixture.
///
/// `run_corpus` records diagnostics, so a zero-diagnostic fixture proves
/// nothing about discovery by itself; if discovery ever skipped this file,
/// the zero-diagnostics lock would silently lose its witness.
#[test]
fn rest_response_headers_fixture_is_discovered() {
    let expected = "crates/camel-cli/tests/fixtures/lint-corpus/rest-response-headers.yaml";
    let rels: Vec<String> = discover_corpus().into_iter().map(|(rel, _)| rel).collect();
    assert!(
        rels.iter().any(|rel| rel == expected),
        "corpus discovery must include `{expected}`; discovered: {rels:?}"
    );
}
