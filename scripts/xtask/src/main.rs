mod changelog;
mod fuzz;
mod lint_cancel_tokens;
mod lint_component_deps;
mod lint_context_citations;
mod lint_doc_links;
mod lint_gate_forwarding;
mod lint_gate_parity;
mod lint_metric_labels;
mod lint_no_deprecated;
mod lint_no_env_mutation_unguarded;
mod lint_no_free_port;
mod lint_no_raw_http_test_server;
mod lint_publish_registration;
mod lint_single_source;
mod lint_test_sleep;
mod lint_unbounded_wait;
mod mutants;
mod scan_state;
// Shared fail-closed walk helper, consumed by the lint modules via `crate::walk`.
mod walk;

use xtask::archive;
use xtask::bridge_versions;

use std::path::{Path, PathBuf};
use std::process::Command;

use clap::{Parser, Subcommand};

const GRAALVM_IMAGE: &str = "quay.io/quarkus/ubi9-quarkus-graalvmce-builder-image:jdk-25";
const EXPECTED_BINARY: &str = "build/native/jms-bridge";
const EXPECTED_BINARY_XML: &str = "build/native/xml-bridge";
const EXPECTED_BINARY_CXF: &str = "build/native/cxf-bridge";

#[derive(Parser)]
#[command(name = "xtask", about = "rust-camel build tasks")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
#[allow(clippy::enum_variant_names)]
enum Commands {
    /// Build the JMS bridge native binary using Docker (GraalVM CE)
    BuildJmsBridge {
        /// Version tag to pass to build-native.sh (e.g. 0.2.0)
        #[arg(long)]
        version: Option<String>,
        /// Clear Gradle cache before building
        #[arg(long)]
        no_cache: bool,
    },
    /// Build the XML bridge native binary using Docker (GraalVM CE)
    BuildXmlBridge {
        /// Version tag to pass to build-native.sh (e.g. 0.2.0)
        #[arg(long)]
        version: Option<String>,
        /// Clear Gradle cache before building
        #[arg(long)]
        no_cache: bool,
    },
    /// Build the CXF bridge native binary using Docker (GraalVM CE)
    BuildCxfBridge {
        /// Version tag to pass to build-native.sh (e.g. 0.2.0)
        #[arg(long)]
        version: Option<String>,
        /// Clear Gradle cache before building
        #[arg(long)]
        no_cache: bool,
    },
    /// Build a bridge native binary directly (no Docker) for macOS/Windows CI
    BuildBridgeNative {
        /// Bridge name: jms, xml, or cxf
        #[arg(long)]
        bridge: String,
        /// Version tag
        #[arg(long)]
        version: Option<String>,
        /// Target platform: macos-x86_64, macos-aarch64, windows-x86_64
        #[arg(long)]
        target: String,
    },
    /// Generate canonical route spec artifacts (JSON Schema, TypeScript types)
    Schema {
        /// Check on-disk schemas match freshly-regenerated ones. Exit non-zero on drift.
        #[arg(long)]
        check: bool,
    },
    /// Scan production source files for .unwrap() and .expect( calls.
    /// Exits non-zero if any violations are found.
    /// Escape hatch: append `// allow-unwrap` to the line.
    LintUnwrap,
    /// Enforce ADR-0091 §4: every `unsafe { ... }` block and `unsafe fn`
    /// carries a `// SAFETY:` justification stating why safe Rust cannot do
    /// the operation. Test scope is exempt. Exits non-zero on violations.
    LintUnsafeSafety,
    /// Enforce ADR-0091: no glob imports (`use path::*;`) outside test
    /// scope. `use super::*`, `pub use` re-exports, and an explicit
    /// third-party prelude allow-list remain permitted. Exits non-zero on
    /// violations.
    LintGlobImports,
    /// Scan source files for potential credential leakage in format macros
    /// and tracing macro structured fields.
    /// Exits non-zero if any violations are found.
    /// Escape hatch: append `// allow-secret` to the line.
    LintSecrets,
    /// Ratchet-count production `CancellationToken::new()` under
    /// `crates/components/*/src/**` against a monotone ceiling in
    /// `scripts/xtask/ratchet-cancel-tokens.max` (bd rc-pu2s, rc-ibwa).
    /// Consumer-lifetime tokens must come from `ConsumerContext::cancel_token()`;
    /// per-request work derives via `.child_token()`. Exits non-zero only
    /// when the count exceeds the ratchet ceiling.
    LintCancelTokens,
    /// Scan source files for error!() calls without a required
    /// `// log-policy:` annotation on the preceding line.
    /// See ADR-0012 for the convention.
    /// Escape hatches: append `// allow-log-levels` on the same line,
    /// or list `<relative path>:<line>` in
    /// `scripts/xtask/allowlist-log-levels.txt`.
    LintLogLevels,
    /// Enforce ADR-0076 log redaction (audit 2026-08-31 R2 / rc-sn7i5):
    /// tracing/log calls embedding url/uri/config values must pass them
    /// through a `redact*` helper. Exits non-zero on violations.
    /// Escape hatches: append `// allow-log-redaction` to the line, or
    /// list `<relative path>:<line>` in
    /// `scripts/xtask/allowlist-log-redaction.txt`.
    LintLogRedaction,
    /// Enforce ADR-0049: pub enums in the contract crates must be
    /// `#[non_exhaustive]` or carry a `/// exhaustive-by-contract: <rationale>`
    /// rustdoc note. Exits non-zero on violations.
    LintNonExhaustive,
    /// Enforce ADR-0054: every `#[ignore]` must carry a reason string from a
    /// closed vocabulary. Exits non-zero on violations.
    LintIgnore,
    /// Validate CONTEXT.md and CONTEXT-MAP.md citation hygiene: path
    /// existence, anchor resolution, and (later) symbol validation against
    /// the workspace's own crate definitions. Exits non-zero on violations.
    LintContextCitations,
    /// Check every relative Markdown link, anchor, and SUMMARY entry under
    /// `docs/src`. Exits 1 on a violation.
    LintDocLinks,
    /// Ratchet-count sleep calls in test function bodies
    /// (`tokio::time::sleep`, `std::thread::sleep`) against a monotone
    /// ceiling in `scripts/xtask/ratchet-test-sleep.max`
    /// (bd rc-c9r6w, mirror of lint-cancel-tokens). Exits non-zero only
    /// when the unadjudicated count exceeds the ratchet ceiling.
    /// Escape hatch: append `// allow-test-sleep:` followed by a
    /// non-empty reason to the finding line — marked sites never count.
    LintTestSleep,
    /// Ratchet-count free-port probe `fn` definitions and call sites
    /// (`free_port`, `find_free_port`, `prealloc_port`,
    /// `reserve_local_port`, `closed_port`, ...) against a monotone
    /// ceiling in `scripts/xtask/ratchet-no-free-port.max`
    /// (bd rc-d70up, mission 401; whole-name anchored syn AST scan,
    /// mirror of lint-test-sleep). Exits non-zero only when the
    /// unadjudicated count exceeds the ratchet ceiling.
    /// Escape hatch: put `// allow-free-port:` followed by a non-empty
    /// reason on the line immediately above a definition or call site —
    /// marked sites never count and a def marker does not cover its
    /// call sites.
    LintNoFreePort,
    /// Enforce the canonical `EnvGuard` for test-scope `std::env::set_var`
    /// / `remove_var` calls (mission 403 task 7.1). Test-scope means a
    /// path under `tests/`, a `*_tests.rs` / `test_*.rs` file, or a source
    /// containing `#[cfg(test)]`. Exits non-zero on any unmarked site and
    /// on any per-file count mismatch against the seeded ledger at
    /// `scripts/xtask/lint-no-env-mutation-unguarded.ledger`.
    /// Escape hatch: put `// env-guard-exception: <reason>` on the nearest
    /// line above a site; one marker authorizes exactly one site.
    LintNoEnvMutationUnguarded,
    /// Ratchet-count raw HTTP/1.x response literals in test scope
    /// (hand-written `HTTP/1.1 200 OK` wire bytes) against a monotone
    /// ceiling in `scripts/xtask/ratchet-raw-http-test-server.max`
    /// (bd rc-nhoh8, mission 402). A literal is compliant only when it
    /// carries a structurally valid `Connection: close` header; tests
    /// should serve responses through `test_support::http` instead.
    /// Exits non-zero only when the unadjudicated count exceeds the
    /// ratchet ceiling; a missing ratchet file is an error (fail-closed).
    /// Escape hatch: put `// allow-raw-http:` followed by a non-empty
    /// reason on the line immediately above a literal.
    LintNoRawHttpTestServer,
    /// Ratchet-count unbounded waits in test function bodies
    /// (`recv`/`lock`/`acquire`/`wait`/`join_next`/`connect` awaits,
    /// `blocking_recv`, spawn-task and spawned-handle awaits, and
    /// await-carrying loops without a deadline) against a monotone
    /// ceiling in `scripts/xtask/ratchet-unbounded-wait.max`
    /// (bd rc-3lx2, ADR-0069 §13.2 R1; structural syn AST scan, mirror
    /// of lint-test-sleep). A wait bounded by
    /// `tokio::time::timeout(..)`/`timeout_at(..)` — future argument
    /// containment, or a per-iteration deadline inside a loop — is not
    /// counted. Exits non-zero only when the unadjudicated count
    /// exceeds the ratchet ceiling.
    /// Escape hatch: append `// allow-test-wait:` followed by a
    /// non-empty reason to a line spanned by the finding.
    LintUnboundedWait,
    /// Enforce closed label sets on metric emission calls
    /// (`record_counter`, `record_histogram`,
    /// `record_component_operation`, `increment_retry_attempt`):
    /// string-valued arguments must be literals, enum-derived, or
    /// annotated `// allow-open-label <bd-ref>`. Exits non-zero on
    /// violations.
    LintMetricLabels,
    /// Enforce bundle gate forwarding: every workspace crate depending on
    /// `camel-bundles` must forward the bundle gates it names, and boot
    /// consumers must forward all of them. Exits non-zero on violations.
    LintGateForwarding,
    /// Enforce parity between the `AGENTS.md ## QUALITY GATES` registry and
    /// the workflow steps that mirror its checked gates (`clippy`,
    /// `doc-build`, `lint-doc-links`): same statements, same effective
    /// environment. Exits non-zero on drift.
    LintGateParity,
    /// Enforce ADR-0090: the pre-1.0 policy is delete, not hide — no
    /// `#[deprecated]` attributes (including `#[cfg_attr(.., deprecated)]`
    /// forms) anywhere in workspace Rust sources. An `#[allow(deprecated)]`
    /// or `#[expect(deprecated)]` suppression (including `cfg_attr` forms)
    /// is a violation unless a line comment `// allow-deprecated: <reason>`
    /// with a non-empty reason sits on the attribute's first source line or
    /// on the comment-only line directly above it. One marker line belongs
    /// to one suppression. A suppression takes the marker on its own line
    /// first. The marked count must equal the value in
    /// `scripts/xtask/ratchet-allow-deprecated.max` (a missing or malformed
    /// ratchet file is an error). Exits non-zero on violations.
    LintNoDeprecated,
    /// Scan component crate source for `UriOption::new` calls outside
    /// `#[cfg(test)]` modules. Enforces the single-source-of-truth
    /// invariant: metadata MUST be macro-derived, not hand-written.
    LintSingleSource,
    /// Enforce hexagonal invariant: no `camel_core::` references in
    /// component crate source outside `#[cfg(test)]`. Components must
    /// depend on ports (camel-component-api), not concrete adapters.
    LintComponentDeps,
    /// Enforce the ADR-0091 §5 rustdoc ratchet: each public-API crate's
    /// `missing_docs` warning count may not increase above its baseline in
    /// `scripts/xtask/missing_docs_baselines.toml`. Counts may fall freely.
    /// Exits non-zero only when a measured count exceeds its baseline.
    LintMissingDocsRatchet,
    /// Lint bridge versions: parse the flat `bridges/versions.toml` registry,
    /// compare it with the registered `BRIDGE_VERSION` constants, and reject
    /// bridge versions in the live documentation set. With `--tag`, verify a
    /// release tag against the registry before running both checks.
    LintBridgeVersions {
        /// Release tag to verify against the registry (for example
        /// `cxf-bridge-v0.8.4`).
        #[arg(long)]
        tag: Option<String>,
        /// Check the GitHub release registry for every declared
        /// bridge version. Network; fail-closed on transport and non-404 errors.
        #[arg(long)]
        check_releases: bool,
    },
    /// Atomically bump one bridge version in `bridges/versions.toml` and its
    /// registered `BRIDGE_VERSION` constants, then run the bridge-version lint.
    /// Any failure restores every target byte-for-byte.
    BumpBridge {
        /// Bridge to bump: `cxf`, `jms`, or `xml`.
        bridge: String,
        /// New semantic version (for example `0.8.5`).
        version: String,
    },
    /// Enforce trustpub registration manifest drift against the
    /// workspace publish order. Offline by default; `--online` adds an
    /// explicit crates.io crate-existence observation for
    /// non-`registered` entries and fails closed on any status other
    /// than 200/404 or any transport/timeout error.
    LintPublishRegistration {
        /// Query crates.io for crate-level existence to classify
        /// non-`registered` manifest entries. Offline by default.
        #[arg(long)]
        online: bool,
    },
    /// Enforce publish-topology invariants: no cyclic dev/build-dependencies
    /// on publishable crates, and no publishable crate depends on camel-test
    /// (the publish-order leaf sink).
    LintPublishCycles,
    /// Compute the correct publish order for workspace crates by performing
    /// a topological sort over normal (non-dev) internal dependencies.
    /// Outputs shell commands suitable for publish-crates.sh.
    PublishOrder {
        /// Output as publish_crate lines for scripts/publish-crates.sh
        #[arg(long)]
        shell: bool,
    },
    /// Publish all workspace crates to crates.io in topological order.
    /// Skips crates already published and those with publish = false.
    Publish {
        /// Don't actually publish, just show what would be done
        #[arg(long)]
        dry_run: bool,
        /// Print the no_verify set and broken weak edges from the
        /// SCC-accurate cycle detector without publishing anything
        /// or mutating any Cargo.toml.
        #[arg(long)]
        show_cycles: bool,
    },
    /// Print the artifact hash for an OpenSpec change directory.
    /// Used by /bless to compute the hash shown to the expert, and by
    /// /apply to detect drift between blessed and current artifacts.
    HashArtifacts {
        /// Directory of the OpenSpec change.
        #[arg(long)]
        change_dir: String,
    },
    /// Generate categorized release notes from Conventional Commits.
    ///
    /// Writes Markdown to stdout (for the GitHub Release body) and
    /// diagnostics (warnings + SemVer recommendation) to stderr.
    /// Defaults to `<latest vX.Y.Z tag>..HEAD`.
    Changelog {
        /// Starting tag or SHA (exclusive). Defaults to the latest core tag.
        #[arg(long)]
        from: Option<String>,
        /// Ending ref. Defaults to HEAD.
        #[arg(long)]
        to: Option<String>,
        /// CI gate mode: exit non-zero if any commit mentions breaking
        /// without the `!:` subject marker. Used by `lint-commits` gate.
        #[arg(long)]
        check: bool,
    },
    /// Run a cargo-fuzz target in this worktree only
    Fuzz {
        /// Fuzz target name (e.g. dsl_yaml)
        target: String,
        /// Max total fuzzing time in seconds
        #[arg(long, default_value_t = 60)]
        time: u64,
    },
    /// Run cargo-mutants in this worktree only (informational, never a gate)
    Mutants {
        /// Mutate only this file (bypasses .cargo/mutants.toml globs)
        #[arg(long)]
        file: Option<String>,
        /// Mutate only code touched by the diff against the merge base
        #[arg(long)]
        diff: bool,
        /// Emit survivor JSON lines on stdout (child output goes to stderr)
        #[arg(long)]
        json: bool,
        /// Space or comma separated feature list forwarded to cargo-mutants
        #[arg(long)]
        features: Option<String>,
    },
    /// Archive an OpenSpec change, pre-syncing scenario rename/drop
    /// directives into the canonical specs first (archengine design §3).
    Archive {
        /// Change name under openspec/changes/
        change: String,
        /// Run the guard matrix and print verdicts without writing anything
        #[arg(long)]
        check: bool,
    },
}

fn main() {
    // ADR-0106: xtask's ureq TLS path rides the process default installed
    // here; rustls 0.23.48 + ureq 3.6.0 landed as tls-pq-pair (bd rc-nzz4t).
    let _ = camel_component_api::tls_provider::install_process_default();
    let cli = Cli::parse();
    match cli.command {
        Commands::BuildJmsBridge { version, no_cache } => {
            if let Err(e) = build_jms_bridge(version, no_cache) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Commands::BuildXmlBridge { version, no_cache } => {
            if let Err(e) = build_xml_bridge(version, no_cache) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Commands::BuildCxfBridge { version, no_cache } => {
            if let Err(e) = build_cxf_bridge(version, no_cache) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Commands::BuildBridgeNative {
            bridge,
            version,
            target,
        } => {
            if let Err(e) = build_bridge_native(&bridge, version.as_deref(), &target) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Commands::Schema { check } => {
            if let Err(e) = run_schema_generation(check) {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        }
        Commands::LintUnwrap => {
            let workspace_root = workspace_root_or_exit();
            match lint_unwrap(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-unwrap: OK (no violations)");
                }
                Ok(violations) => {
                    println!("UNWRAP VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                    }
                    eprintln!("\nlint-unwrap: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-unwrap error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintUnsafeSafety => {
            let workspace_root = workspace_root_or_exit();
            match lint_unsafe_safety(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-unsafe-safety: OK (no violations)");
                }
                Ok(violations) => {
                    println!("UNSAFE-SAFETY VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                        println!(
                            "    remedy: add `// SAFETY: <why the operation is sound and why safe Rust cannot do it>` on the preceding line or as the first line inside the block (ADR-0091 §4)."
                        );
                    }
                    eprintln!("\nlint-unsafe-safety: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-unsafe-safety error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintGlobImports => {
            let workspace_root = workspace_root_or_exit();
            match lint_glob_imports(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-glob-imports: OK (no violations)");
                }
                Ok(violations) => {
                    println!("GLOB-IMPORT VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                    }
                    eprintln!("\nlint-glob-imports: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-glob-imports error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintSecrets => {
            let workspace_root = workspace_root_or_exit();
            match lint_secrets(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-secrets: OK (no violations)");
                }
                Ok(violations) => {
                    println!("SECRET LEAKAGE VIOLATIONS ({} found):", violations.len()); // allow-secret
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                        println!("    rule: {}", v.rule);
                    }
                    eprintln!("\nlint-secrets: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-secrets error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintCancelTokens => {
            let workspace_root = workspace_root_or_exit();
            match lint_cancel_tokens::lint_cancel_tokens(&workspace_root) {
                Ok(report) if report.sites.len() > report.max => {
                    println!(
                        "CANCEL-TOKENS RATCHET EXCEEDED ({} sites > max {}):",
                        report.sites.len(),
                        report.max
                    );
                    for site in &report.sites {
                        println!("  {}:{}  {}", site.file, site.line, site.snippet);
                        println!("    remedy: {}", site.remedy);
                    }
                    println!(
                        "  fix the sites above, or lower scripts/xtask/{} — never raise it without review justification.",
                        lint_cancel_tokens::RATCHET_FILE
                    );
                    eprintln!("\nlint-cancel-tokens: FAILED");
                    std::process::exit(1);
                }
                Ok(report) if report.sites.len() < report.max => {
                    println!(
                        "lint-cancel-tokens: OK ({} sites < max {})",
                        report.sites.len(),
                        report.max
                    );
                    println!(
                        "  ratchet headroom: lower scripts/xtask/{} to {}.",
                        lint_cancel_tokens::RATCHET_FILE,
                        report.sites.len()
                    );
                }
                Ok(report) => {
                    println!(
                        "lint-cancel-tokens: OK ({} sites = max {})",
                        report.sites.len(),
                        report.max
                    );
                }
                Err(e) => {
                    eprintln!("lint-cancel-tokens error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintLogLevels => {
            let workspace_root = workspace_root_or_exit();
            match lint_log_levels(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-log-levels: OK (strict mode — 0 violations)");
                }
                Ok(violations) => {
                    println!("LOG-LEVEL VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                        println!(
                            "    remedy: add one of `// log-policy: system-broken | outside-contract | handler-owned`"
                        );
                        println!("            on the preceding line. See ADR-0012.");
                    }
                    eprintln!("\nlint-log-levels: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-log-levels error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintLogRedaction => {
            let workspace_root = workspace_root_or_exit();
            match lint_log_redaction(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-log-redaction: OK (0 violations)");
                }
                Ok(violations) => {
                    println!("LOG-REDACTION VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                        println!(
                            "    remedy: wrap the value in a redact_* helper (ADR-0076), e.g. url = %redact_url(&u)"
                        );
                    }
                    eprintln!("\nlint-log-redaction: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-log-redaction error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintContextCitations => {
            let workspace_root = workspace_root_or_exit();
            match lint_context_citations::lint_context_citations(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-context-citations: OK (0 violations)");
                }
                Ok(violations) => {
                    println!("CONTEXT-CITATION VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                    }
                    eprintln!("\nlint-context-citations: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-context-citations error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintDocLinks => {
            let workspace_root = workspace_root_or_exit();
            match lint_doc_links::lint_doc_links(&workspace_root) {
                Ok(report) if report.violations.is_empty() => {
                    println!(
                        "lint-doc-links: OK ({} relative links in {} pages)",
                        report.links, report.pages
                    );
                }
                Ok(report) => {
                    println!("DOC-LINK VIOLATIONS ({} found):", report.violations.len());
                    for v in &report.violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                    }
                    eprintln!("\nlint-doc-links: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-doc-links error: {e}");
                    std::process::exit(2);
                }
            }
        }
        Commands::LintTestSleep => {
            let workspace_root = workspace_root_or_exit();
            match lint_test_sleep::run(&workspace_root) {
                Ok(report) if report.findings.len() > report.max => {
                    println!(
                        "TEST-SLEEP RATCHET EXCEEDED ({} findings > max {}):",
                        report.findings.len(),
                        report.max
                    );
                    for (file, finding) in &report.findings {
                        println!("  {}:{}", file.display(), finding.line);
                        println!(
                            "    remedy: use wait_until or a deadline instead of a bare sleep (suppress with an allow-test-sleep marker comment if the sleep is the behavior under test)"
                        );
                    }
                    println!(
                        "  fix the sites above, or lower scripts/xtask/{} — never raise it without review justification.",
                        lint_test_sleep::RATCHET_FILE
                    );
                    eprintln!("\nlint-test-sleep: FAILED");
                    std::process::exit(1);
                }
                Ok(report) if report.findings.len() < report.max => {
                    println!(
                        "lint-test-sleep: OK ({} findings < max {})",
                        report.findings.len(),
                        report.max
                    );
                    println!(
                        "  ratchet headroom: lower scripts/xtask/{} to {}.",
                        lint_test_sleep::RATCHET_FILE,
                        report.findings.len()
                    );
                }
                Ok(report) => {
                    println!(
                        "lint-test-sleep: OK ({} findings = max {})",
                        report.findings.len(),
                        report.max
                    );
                }
                Err(e) => {
                    eprintln!("lint-test-sleep error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintNoFreePort => {
            let workspace_root = workspace_root_or_exit();
            match lint_no_free_port::run(&workspace_root) {
                Ok(report) if report.findings.len() > report.max => {
                    println!(
                        "FREE-PORT RATCHET EXCEEDED ({} findings > max {}):",
                        report.findings.len(),
                        report.max
                    );
                    for (file, finding) in &report.findings {
                        println!("  {}:{} — {}", file.display(), finding.line, finding.ident);
                    }
                    println!(
                        "  fix the sites above (stage a held listener or use a bounded retry), or lower scripts/xtask/{} — never raise it without review justification. Adjudicate an individual site with a `// allow-free-port: <reason>` marker on the line immediately above it.",
                        lint_no_free_port::RATCHET_FILE
                    );
                    eprintln!("\nlint-no-free-port: FAILED");
                    std::process::exit(1);
                }
                Ok(report) if report.findings.len() < report.max => {
                    println!(
                        "lint-no-free-port: OK ({} findings < max {})",
                        report.findings.len(),
                        report.max
                    );
                    println!(
                        "  ratchet headroom: lower scripts/xtask/{} to {}.",
                        lint_no_free_port::RATCHET_FILE,
                        report.findings.len()
                    );
                }
                Ok(report) => {
                    println!(
                        "lint-no-free-port: OK ({} findings = max {})",
                        report.findings.len(),
                        report.max
                    );
                }
                Err(e) => {
                    eprintln!("lint-no-free-port error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintNoEnvMutationUnguarded => {
            let workspace_root = workspace_root_or_exit();
            match lint_no_env_mutation_unguarded::run(&workspace_root) {
                Ok(report) if !report.is_ok() => {
                    if !report.violations.is_empty() {
                        println!(
                            "UNGUARDED TEST-SCOPE ENV MUTATION ({} sites):",
                            report.violations.len()
                        );
                        for (file, violation) in &report.violations {
                            println!(
                                "  {}:{} — {}",
                                file.display(),
                                violation.line,
                                violation.kind.remedy()
                            );
                        }
                    }
                    if !report.mismatches.is_empty() {
                        println!("ENV-GUARD LEDGER MISMATCH ({}):", report.mismatches.len());
                        for mismatch in &report.mismatches {
                            println!("  {}", mismatch.message());
                        }
                    }
                    println!(
                        "  migrate the site to camel_component_api::test_support::EnvGuard, or lower scripts/xtask/{} — never raise it without review justification. Adjudicate a genuine residual with a `// env-guard-exception: <reason>` marker on the nearest line above it.",
                        lint_no_env_mutation_unguarded::LEDGER_FILE
                    );
                    eprintln!("\nlint-no-env-mutation-unguarded: FAILED");
                    std::process::exit(1);
                }
                Ok(report) => {
                    println!(
                        "lint-no-env-mutation-unguarded: OK ({} marked sites = seeded {})",
                        report.actual_total(),
                        report.seeded_total()
                    );
                    print!("{}", report.summary());
                }
                Err(e) => {
                    eprintln!("lint-no-env-mutation-unguarded error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintNoRawHttpTestServer => {
            let workspace_root = workspace_root_or_exit();
            match lint_no_raw_http_test_server::run(&workspace_root) {
                Ok(report) if report.findings.len() > report.max => {
                    println!(
                        "RAW-HTTP-TEST-SERVER RATCHET EXCEEDED ({} findings > max {}):",
                        report.findings.len(),
                        report.max
                    );
                    for finding in &report.findings {
                        println!("  {}:{}", finding.file.display(), finding.line);
                    }
                    print_raw_http_markers(&report);
                    println!(
                        "  fix the sites above (serve responses through test_support::http so Connection: close is injected), or lower scripts/xtask/{} — never raise it without review justification. Adjudicate an individual site with a `// allow-raw-http: <reason>` marker on the line immediately above it.",
                        lint_no_raw_http_test_server::RATCHET_FILE
                    );
                    eprintln!("\nlint-no-raw-http-test-server: FAILED");
                    std::process::exit(1);
                }
                Ok(report) if report.findings.len() < report.max => {
                    println!(
                        "lint-no-raw-http-test-server: OK ({} findings < max {})",
                        report.findings.len(),
                        report.max
                    );
                    print_raw_http_markers(&report);
                    println!(
                        "  ratchet headroom: lower scripts/xtask/{} to {}.",
                        lint_no_raw_http_test_server::RATCHET_FILE,
                        report.findings.len()
                    );
                }
                Ok(report) => {
                    println!(
                        "lint-no-raw-http-test-server: OK ({} findings = max {})",
                        report.findings.len(),
                        report.max
                    );
                    print_raw_http_markers(&report);
                }
                Err(e) => {
                    eprintln!("lint-no-raw-http-test-server error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintUnboundedWait => {
            let workspace_root = workspace_root_or_exit();
            match lint_unbounded_wait::run(&workspace_root) {
                Ok(report) if report.findings.len() > report.max => {
                    println!(
                        "UNBOUNDED-WAIT RATCHET EXCEEDED ({} findings > max {}):",
                        report.findings.len(),
                        report.max
                    );
                    for (file, finding) in &report.findings {
                        println!("  {}:{}", file.display(), finding.line);
                        println!(
                            "    remedy: wrap the wait in tokio::time::timeout(..), use a bounded helper, or adjudicate with an allow-test-wait marker"
                        );
                    }
                    println!(
                        "  fix the sites above, or lower scripts/xtask/{} — never raise it without review justification.",
                        lint_unbounded_wait::RATCHET_FILE
                    );
                    eprintln!("\nlint-unbounded-wait: FAILED");
                    std::process::exit(1);
                }
                Ok(report) if report.findings.len() < report.max => {
                    println!(
                        "lint-unbounded-wait: OK ({} findings < max {})",
                        report.findings.len(),
                        report.max
                    );
                    println!(
                        "  ratchet headroom: lower scripts/xtask/{} to {}.",
                        lint_unbounded_wait::RATCHET_FILE,
                        report.findings.len()
                    );
                }
                Ok(report) => {
                    println!(
                        "lint-unbounded-wait: OK ({} findings = max {})",
                        report.findings.len(),
                        report.max
                    );
                }
                Err(e) => {
                    eprintln!("lint-unbounded-wait error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintMetricLabels => {
            let workspace_root = workspace_root_or_exit();
            match lint_metric_labels::lint_metric_labels(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-metric-labels: OK (0 violations)");
                }
                Ok(violations) => {
                    println!("METRIC-LABEL VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                        println!(
                            "    remedy: use a literal/enum-derived value, or annotate `// allow-open-label <bd-ref>`"
                        );
                    }
                    eprintln!("\nlint-metric-labels: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-metric-labels error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintGateForwarding => {
            let workspace_root = workspace_root_or_exit();
            match lint_gate_forwarding::lint_gate_forwarding(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-gate-forwarding: OK (0 violations)");
                }
                Ok(violations) => {
                    for v in &violations {
                        println!("{v}");
                    }
                    eprintln!("lint-gate-forwarding: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-gate-forwarding error: {e}");
                    std::process::exit(2);
                }
            }
        }
        Commands::LintGateParity => {
            let workspace_root = workspace_root_or_exit();
            match lint_gate_parity::lint_gate_parity(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!(
                        "lint-gate-parity: OK ({} gates in parity)",
                        lint_gate_parity::parity_gate_count()
                    );
                }
                Ok(violations) => {
                    for v in &violations {
                        println!("{v}");
                    }
                    eprintln!("lint-gate-parity: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-gate-parity error: {e}");
                    std::process::exit(2);
                }
            }
        }
        Commands::LintNoDeprecated => {
            let workspace_root = workspace_root_or_exit();
            match lint_no_deprecated::lint_no_deprecated(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-no-deprecated: OK (no violations)");
                }
                Ok(violations) => {
                    println!(
                        "lint-no-deprecated VIOLATIONS ({} found):",
                        violations.len()
                    );
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                    }
                    eprintln!("\nlint-no-deprecated: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-no-deprecated error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintSingleSource => {
            let workspace_root = workspace_root_or_exit();
            match lint_single_source::lint_single_source(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-single-source: OK (no violations)");
                }
                Ok(violations) => {
                    println!("SINGLE-SOURCE VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                    }
                    eprintln!("\nlint-single-source: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-single-source error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintComponentDeps => {
            let workspace_root = workspace_root_or_exit();
            match lint_component_deps::lint_component_deps(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-component-deps: OK (no violations)");
                }
                Ok(violations) => {
                    println!("COMPONENT-DEPS VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                    }
                    eprintln!("\nlint-component-deps: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-component-deps error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintMissingDocsRatchet => {
            let workspace_root = workspace_root_or_exit();
            match lint_missing_docs_ratchet(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-missing-docs-ratchet: OK (all crates at or below baseline)");
                }
                Ok(violations) => {
                    println!(
                        "MISSING-DOCS RATCHET VIOLATIONS ({} found):",
                        violations.len()
                    );
                    for v in &violations {
                        println!(
                            "  {}: {} missing-docs warnings, baseline {} (+{} over)",
                            v.crate_name, v.actual, v.baseline, v.overage
                        );
                    }
                    eprintln!("\nlint-missing-docs-ratchet: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-missing-docs-ratchet error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintBridgeVersions {
            tag,
            check_releases,
        } => {
            let workspace_root = workspace_root_or_exit();
            let outcome =
                match bridge_versions::lint_with(&workspace_root, tag.as_deref(), check_releases) {
                    Ok(outcome) => outcome,
                    Err(e) => {
                        eprintln!("lint-bridge-versions error: {e}");
                        std::process::exit(1);
                    }
                };

            if let Some(error) = &outcome.tag_error {
                eprintln!("{error}");
                std::process::exit(1);
            }

            for line in outcome.lines() {
                println!("{line}");
            }

            if !outcome.findings.is_empty() {
                eprintln!(
                    "\nlint-bridge-versions: FAILED ({} findings)",
                    outcome.findings.len()
                );
            }
            if !outcome.release_findings.is_empty() {
                eprintln!(
                    "\nlint-bridge-versions: FAILED ({} release findings)",
                    outcome.release_findings.len()
                );
            }
            if !outcome.findings.is_empty() || !outcome.release_findings.is_empty() {
                std::process::exit(1);
            }

            println!("lint-bridge-versions: OK (no findings)");
        }
        Commands::BumpBridge { bridge, version } => {
            let workspace_root = workspace_root_or_exit();
            match bridge_versions::bump::bump_bridge(&workspace_root, &bridge, &version) {
                Ok(report) => {
                    println!("bumped {bridge} to {version}:");
                    for path in &report.changed {
                        println!("{}", path.display());
                    }
                }
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintPublishRegistration { online } => {
            let workspace_root = workspace_root_or_exit();
            let base_url = lint_publish_registration::base_url_from_env();
            match lint_publish_registration::run(&workspace_root, online, &base_url) {
                Ok(outcome) if outcome.findings.is_empty() => {
                    // Online observations target every publishable crate
                    // the manifest does not assert as `registered`
                    // (non-`registered` entries and names missing from
                    // the manifest alike); each observation produces a
                    // Case A/B finding, so a clean run implies zero
                    // online queries.
                    println!("lint-publish-registration: OK (0 findings)");
                }
                Ok(outcome) => {
                    for finding in &outcome.findings {
                        println!("publish-registration: {}", finding.message);
                    }
                    eprintln!(
                        "\nlint-publish-registration: FAILED ({} findings)",
                        outcome.findings.len()
                    );
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-publish-registration error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintPublishCycles => {
            let workspace_root = workspace_root_or_exit();
            if let Err(e) = lint_publish_cycles(&workspace_root) {
                eprintln!("lint-publish-cycles error: {e}");
                std::process::exit(1);
            }
            println!("lint-publish-cycles: OK (0 violations)");
        }
        Commands::LintNonExhaustive => {
            let workspace_root = workspace_root_or_exit();
            match lint_non_exhaustive(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-non-exhaustive: OK (no violations)");
                }
                Ok(violations) => {
                    println!("NON-EXHAUSTIVE VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                    }
                    eprintln!("\nlint-non-exhaustive: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-non-exhaustive error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::LintIgnore => {
            let workspace_root = workspace_root_or_exit();
            match lint_ignore(&workspace_root) {
                Ok(violations) if violations.is_empty() => {
                    println!("lint-ignore: OK (no violations)");
                }
                Ok(violations) => {
                    println!("IGNORE-POLICY VIOLATIONS ({} found):", violations.len());
                    for v in &violations {
                        println!("  {}:{}  {}", v.file, v.line, v.snippet.trim());
                    }
                    eprintln!("\nlint-ignore: FAILED");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("lint-ignore error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::PublishOrder { shell } => {
            let workspace_root = workspace_root_or_exit();
            if let Err(e) = publish_order(&workspace_root, shell) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Commands::Publish {
            dry_run,
            show_cycles: show_cycles_flag,
        } => {
            let workspace_root = workspace_root_or_exit();
            if show_cycles_flag {
                if let Err(e) = show_cycles(&workspace_root, &mut std::io::stdout()) {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
                return;
            }
            if let Err(e) = publish_crates(&workspace_root, dry_run) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Commands::HashArtifacts { change_dir } => match artifact_hash::compute(&change_dir) {
            Ok(hash) => println!("{hash}"),
            Err(e) => {
                eprintln!("hash-artifacts: FAIL — {e}");
                std::process::exit(1);
            }
        },
        Commands::Changelog { from, to, check } => {
            if let Err(e) = changelog::run(from, to, check) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Commands::Fuzz { target, time } => {
            let root = workspace_root_or_exit();
            if let Err(msg) = fuzz::run(&root, &target, time) {
                eprintln!("error: {msg}");
                std::process::exit(1);
            }
        }
        Commands::Mutants {
            file,
            diff,
            json,
            features,
        } => {
            let root = workspace_root_or_exit();
            let args = mutants::MutantsArgs {
                file,
                diff,
                json,
                features,
            };
            if let Err(msg) = mutants::run(&root, &args) {
                eprintln!("error: {msg}");
                std::process::exit(1);
            }
        }
        Commands::Archive { change, check } => {
            let workspace_root = workspace_root_or_exit();
            let code = archive::run(&workspace_root, &change, check);
            if code != 0 {
                std::process::exit(code);
            }
        }
    }
}

fn validate_version(v: &str) -> Result<(), String> {
    let re = regex::Regex::new(r"^(dev|[0-9]+\.[0-9]+\.[0-9]+(-[a-zA-Z0-9.]+)?)$").unwrap(); // allow-unwrap
    if !re.is_match(v) {
        return Err(format!(
            "Invalid version '{v}' — must be 'dev' or semver pattern MAJOR.MINOR.PATCH[-PRERELEASE]"
        ));
    }
    Ok(())
}

fn build_jms_bridge(version: Option<String>, no_cache: bool) -> Result<(), String> {
    build_bridge("JMS", "jms", EXPECTED_BINARY, version, no_cache)
}

fn build_xml_bridge(version: Option<String>, no_cache: bool) -> Result<(), String> {
    build_bridge("XML", "xml", EXPECTED_BINARY_XML, version, no_cache)
}

fn build_cxf_bridge(version: Option<String>, no_cache: bool) -> Result<(), String> {
    build_bridge("CXF", "cxf", EXPECTED_BINARY_CXF, version, no_cache)
}

fn build_bridge(
    bridge_name: &str,
    bridge_dir_name: &str,
    expected_binary: &str,
    version: Option<String>,
    no_cache: bool,
) -> Result<(), String> {
    // Validate version early to prevent path traversal or malformed filenames
    if let Some(ref v) = version {
        validate_version(v)?;
    }

    // 1. Locate workspace root
    let workspace_root = workspace_root()?;

    let bridge_dir = workspace_root.join("bridges").join(bridge_dir_name);

    // 2. Check Docker
    let docker_ok = Command::new("docker")
        .args(["info"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !docker_ok {
        return Err("Docker is required but not running. Start Docker and retry.".to_string());
    }

    // Stale-class guard (rc-oztv): every bridge build starts from a clean
    // Gradle build/ directory, in-container and native alike.
    wipe_gradle_build_dir(&bridge_dir);

    // 3. Optional: clear Gradle cache
    if no_cache {
        let cache_dir = bridge_dir.join(".gradle-docker-cache");
        if cache_dir.exists() {
            std::fs::remove_dir_all(&cache_dir)
                .map_err(|e| format!("Failed to clear Gradle cache: {e}"))?;
            println!("Cleared Gradle cache at {}", cache_dir.display());
        }
    }

    // 4. Ensure the Gradle cache dir and build dir exist.
    let cache_dir = bridge_dir.join(".gradle-docker-cache");
    if !cache_dir.exists() {
        std::fs::create_dir_all(&cache_dir)
            .map_err(|e| format!("Failed to create Gradle cache dir: {e}"))?;
    }
    #[cfg(unix)]
    {
        let build_dir = bridge_dir.join("build");
        if !build_dir.exists() {
            std::fs::create_dir_all(&build_dir)
                .map_err(|e| format!("Failed to create build dir: {e}"))?;
        }
        use std::os::unix::fs::PermissionsExt;
        for dir in &[&build_dir, &cache_dir] {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o777))
                .map_err(|e| format!("Failed to chmod {}: {e}", dir.display()))?;
        }
    }

    // 5. Build docker run args
    // Run as root — the GraalVM CE image sets USER 1001 but we need /lib
    // write access for the musl loader symlink. cleanup_permissions trap
    // in build-native.sh fixes ownership on exit.
    let mut args = vec![
        "run".to_string(),
        "--rm".to_string(),
        "--user=0:0".to_string(),
        "--network=host".to_string(),
        format!("--volume={}:/project:z", bridge_dir.display()),
        "--workdir=/project".to_string(),
        "--env=GRADLE_USER_HOME=/project/.gradle-docker-cache".to_string(),
        // Native Image compiles and executes C helper probes in /tmp.
        // Keep /tmp executable on hosted runners with restrictive defaults.
        "--tmpfs=/tmp:rw,exec".to_string(),
        "--entrypoint".to_string(),
        "bash".to_string(),
    ];

    args.push(GRAALVM_IMAGE.to_string());

    // build-native.sh args
    args.push("./build-native.sh".to_string());
    args.push("--in-container".to_string());
    if let Some(ref v) = version {
        args.push("--version".to_string());
        args.push(v.clone());
    }

    println!("Building {bridge_name} bridge native image...");
    println!("  Image:     {GRAALVM_IMAGE}");
    println!("  Source:    {}", bridge_dir.display());
    if let Some(ref v) = version {
        println!("  Version:   {v}");
    }
    println!();

    let status = Command::new("docker")
        .args(&args)
        .status()
        .map_err(|e| format!("Failed to start docker: {e}"))?;

    if !status.success() {
        return Err(format!(
            "Docker build failed with exit code: {}",
            status.code().unwrap_or(-1)
        ));
    }

    // 5. Verify binary exists
    let binary_path = bridge_dir.join(expected_binary);
    if !binary_path.exists() {
        return Err(format!(
            "Build succeeded but binary not found at expected path: {}",
            binary_path.display()
        ));
    }

    // 6. On NixOS, patch the glibc-linked binary so it uses the Nix-store
    //    linker and libraries. This makes the binary runnable without
    //    enabling nix-ld at the system level.
    //    Skip for statically linked binaries (no dynamic interpreter to patch).
    #[cfg(target_os = "linux")]
    {
        if is_static_binary(&binary_path) {
            println!("Binary is statically linked — skipping NixOS patchelf.");
        } else {
            patchelf_for_nixos(&binary_path)?;
        }
    }

    // 7. Print summary
    let metadata =
        std::fs::metadata(&binary_path).map_err(|e| format!("Cannot stat binary: {e}"))?;
    let size_mb = metadata.len() as f64 / 1_048_576.0;

    let bytes =
        std::fs::read(&binary_path).map_err(|e| format!("Cannot read binary for SHA256: {e}"))?;
    let sha256 = sha256_hex(&bytes);

    println!("Build complete!");
    println!("  Path:   {}", binary_path.display());
    println!("  Size:   {:.1} MB", size_mb);
    println!("  SHA256: {sha256}");

    Ok(())
}

/// Wipe the bridge Gradle `build/` directory before a rebuild.
///
/// Gradle incremental cache can serve a stale compiled class to Quarkus
/// augmentation even when compileJava reports "executed" (observed:
/// NativeImageReflectionRegistrations shipping an old reflection list).
/// A clean `build/` makes every native bridge build reproducible from
/// source (rc-oztv).
fn wipe_gradle_build_dir(bridge_dir: &std::path::Path) {
    let build_dir = bridge_dir.join("build");
    match std::fs::remove_dir_all(&build_dir) {
        Ok(()) => println!("  Wiped {}", build_dir.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => println!("  Warning: could not wipe {}: {e}", build_dir.display()),
    }
}

fn build_bridge_native(bridge: &str, version: Option<&str>, target: &str) -> Result<(), String> {
    let (bridge_name, bridge_dir, binary_name, extra_gradle_args) = match bridge {
        "jms" => ("JMS", "jms", "jms-bridge", ""),
        "xml" => ("XML", "xml", "xml-bridge", ""),
        "cxf" => (
            "CXF",
            "cxf",
            "cxf-bridge",
            "-x spotlessJavaCheck -x spotlessCheck",
        ),
        other => return Err(format!("Unknown bridge: {other}. Use jms, xml, or cxf.")),
    };

    let ver = version.unwrap_or("dev");
    validate_version(ver)?;

    // Validate target matches host OS/arch to prevent mislabeled artifacts
    let host_os = std::env::consts::OS;
    let host_arch = std::env::consts::ARCH;
    let target_os = if target.contains("linux") {
        "linux"
    } else if target.contains("macos") {
        "macos"
    } else if target.contains("windows") {
        "windows"
    } else {
        return Err(format!("Unknown target OS in: {target}"));
    };
    let target_arch = if target.contains("x86_64") {
        "x86_64"
    } else if target.contains("aarch64") {
        "aarch64"
    } else {
        return Err(format!("Unknown target arch in: {target}"));
    };
    if target_os != host_os || target_arch != host_arch {
        return Err(format!(
            "Target '{target}' does not match host '{host_os}-{host_arch}'. Cross-compilation is not supported."
        ));
    }

    let workspace_root = workspace_root()?;

    let bridge_path = workspace_root.join("bridges").join(bridge_dir);

    // Stale-class guard (rc-oztv): every native bridge build starts from
    // a clean Gradle build/ directory.
    wipe_gradle_build_dir(&bridge_path);

    println!("Building {bridge_name} bridge native image (native, no Docker)...");
    println!("  Bridge:  {bridge}");
    println!("  Target:  {target}");
    println!("  Version: {ver}");
    println!();

    // Use gradlew script if available, otherwise invoke java with wrapper jar
    let gradle_cmd = if cfg!(windows) {
        "gradlew.bat"
    } else {
        "gradlew"
    };
    let gradle_script = bridge_path.join(gradle_cmd);

    let (cmd, initial_args) = if gradle_script.exists() {
        (gradle_script, Vec::new())
    } else {
        let jar_path = bridge_path
            .join("gradle")
            .join("wrapper")
            .join("gradle-wrapper.jar");
        if !jar_path.exists() {
            return Err(format!(
                "Gradle wrapper not found (tried {} and {})",
                gradle_script.display(),
                jar_path.display()
            ));
        }
        let args = vec![
            "-cp".to_string(),
            jar_path
                .to_str()
                .ok_or("Non-UTF-8 path to gradle-wrapper.jar")?
                .to_string(),
            "org.gradle.wrapper.GradleWrapperMain".to_string(),
        ];
        (PathBuf::from("java"), args)
    };

    let mut args = initial_args;
    args.extend([
        "build".to_string(),
        "-Dquarkus.package.jar.enabled=false".to_string(),
        "-Dquarkus.native.enabled=true".to_string(),
        format!("-Pversion={ver}"),
        "--no-daemon".to_string(),
    ]);

    if !extra_gradle_args.is_empty() {
        args.extend(extra_gradle_args.split_whitespace().map(String::from));
    }

    // Native-image args: windows/macos get ONLY the platform-neutral list from
    // native-build-args.env (the same single source of truth the linux/docker
    // build-native.sh sources, where it additionally appends --static/--libc=musl).
    // musl/static args are linux-only and must NOT reach windows/macos.
    //
    // We pass them via the env var (comma form) rather than application.yml so
    // there is exactly ONE source: setting additional-build-args in YAML *and*
    // the env var makes SmallRye prioritize the indexed YAML form and silently
    // drop these args.
    let neutral_args = read_neutral_native_build_args(&bridge_path)?;
    // Optional per-bridge charset opt-in (only xml declares it). linux/docker
    // needs no propagation: build-native.sh sources the whole env file.
    let add_all_charsets = read_add_all_charsets_flag(&bridge_path)?;

    let mut command = Command::new(&cmd);
    command
        .args(&args)
        .current_dir(&bridge_path)
        .env("GRADLE_USER_HOME", bridge_path.join(".gradle-local-cache"))
        .env("QUARKUS_NATIVE_ADDITIONAL_BUILD_ARGS", &neutral_args);
    if let Some(flag) = add_all_charsets {
        command.env("QUARKUS_NATIVE_ADD_ALL_CHARSETS", flag);
    }
    let status = command
        .status()
        .map_err(|e| format!("Failed to run Gradle: {e}"))?;

    if !status.success() {
        return Err(format!(
            "Gradle build failed with exit code: {}",
            status.code().unwrap_or(-1)
        ));
    }

    let runner = locate_native_runner(&bridge_path, binary_name, ver)?;

    let final_binary = bridge_path.join("build").join("native").join(binary_name);
    if runner != final_binary {
        let parent = final_binary
            .parent()
            .ok_or_else(|| format!("Cannot resolve parent of {}", final_binary.display()))?;
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create native dir: {e}"))?;
        std::fs::copy(&runner, &final_binary).map_err(|e| format!("Cannot copy binary: {e}"))?;
    }

    let metadata =
        std::fs::metadata(&final_binary).map_err(|e| format!("Cannot stat binary: {e}"))?;
    let size_mb = metadata.len() as f64 / 1_048_576.0;

    let bytes = std::fs::read(&final_binary).map_err(|e| format!("Cannot read binary: {e}"))?;
    let sha256 = sha256_hex(&bytes);

    println!("Build complete!");
    println!("  Path:   {}", final_binary.display());
    println!("  Size:   {:.1} MB", size_mb);
    println!("  SHA256: {sha256}");

    package_release(&final_binary, binary_name, ver, target, &bridge_path)?;

    Ok(())
}

/// Read the platform-neutral native-image build args from a bridge's
/// `native-build-args.env` file (the single source of truth shared with
/// `build-native.sh`).
///
/// The file defines a single shell-style assignment:
/// `NATIVE_BUILD_ARGS_NEUTRAL="arg1,arg2,..."`. We extract the quoted value and
/// return it verbatim for use as `QUARKUS_NATIVE_ADDITIONAL_BUILD_ARGS`.
fn read_neutral_native_build_args(bridge_path: &Path) -> Result<String, String> {
    let file = bridge_path.join("native-build-args.env");
    let contents = std::fs::read_to_string(&file)
        .map_err(|e| format!("Cannot read {}: {e}", file.display()))?;

    for line in contents.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("NATIVE_BUILD_ARGS_NEUTRAL=") {
            // Strip surrounding double quotes if present.
            let value = rest
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(rest);
            if value.is_empty() {
                return Err(format!(
                    "NATIVE_BUILD_ARGS_NEUTRAL is empty in {}",
                    file.display()
                ));
            }
            return Ok(value.to_string());
        }
    }

    Err(format!(
        "NATIVE_BUILD_ARGS_NEUTRAL not defined in {}",
        file.display()
    ))
}

/// Read the optional `QUARKUS_NATIVE_ADD_ALL_CHARSETS` export from a bridge's
/// `native-build-args.env` file.
///
/// The env file is shared by the jms, cxf and xml bridges, and only xml declares
/// this line: absence is valid and yields `Ok(None)`. Malformed forms fail
/// closed: a value other than `true`/`false`, the unexported assignment form
/// (a shell-local that silently never reaches Gradle on linux), or the variable
/// declared more than once (`bash` `source` keeps the last assignment, so
/// duplicate declarations could silently diverge between platforms).
fn read_add_all_charsets_flag(bridge_path: &Path) -> Result<Option<String>, String> {
    const VAR: &str = "QUARKUS_NATIVE_ADD_ALL_CHARSETS=";

    let file = bridge_path.join("native-build-args.env");
    let contents = std::fs::read_to_string(&file)
        .map_err(|e| format!("Cannot read {}: {e}", file.display()))?;

    // The `export` keyword must be followed by one or more whitespace
    // characters (spaces or tabs); `export` glued to the variable is not the
    // exported form.
    fn export_value(line: &str) -> Option<&str> {
        line.strip_prefix("export").and_then(|rest| {
            rest.starts_with([' ', '\t'])
                .then(|| rest.trim_start_matches([' ', '\t']).strip_prefix(VAR))
                .flatten()
        })
    }

    let mut declaration: Option<&str> = None;
    for line in contents.lines() {
        let line = line.trim();
        if export_value(line).is_none() && !line.starts_with(VAR) {
            continue;
        }
        if declaration.is_some() {
            return Err(format!(
                "QUARKUS_NATIVE_ADD_ALL_CHARSETS declared more than once in {}; use a single declaration",
                file.display()
            ));
        }
        declaration = Some(line);
    }

    let Some(line) = declaration else {
        return Ok(None);
    };

    if let Some(rest) = export_value(line) {
        // Strip surrounding double quotes if present.
        let value = rest
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(rest);
        if value == "true" || value == "false" {
            return Ok(Some(value.to_string()));
        }
        return Err(format!(
            "QUARKUS_NATIVE_ADD_ALL_CHARSETS must be \"true\" or \"false\" (got {value:?}) in {}",
            file.display()
        ));
    }

    Err(format!(
        "QUARKUS_NATIVE_ADD_ALL_CHARSETS in {} must use the exported form (`export {VAR}...`)",
        file.display()
    ))
}

fn locate_native_runner(
    bridge_path: &Path,
    binary_name: &str,
    version: &str,
) -> Result<PathBuf, String> {
    let build_dir = bridge_path.join("build");

    let canonical = build_dir.join("native").join(binary_name);
    if canonical.is_file() {
        return Ok(canonical);
    }

    let runner_name = format!("{binary_name}-{version}-runner");
    if let Ok(entries) = std::fs::read_dir(&build_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.contains(&runner_name)
                && !name_str.ends_with(".jar")
                && entry.path().is_file()
            {
                return Ok(entry.path());
            }
        }
    }

    let source_jar_dir = build_dir.join(format!("{binary_name}-{version}-native-image-source-jar"));
    let runner_in_source = source_jar_dir.join(format!("{binary_name}-{version}-runner"));
    if runner_in_source.is_file() {
        return Ok(runner_in_source);
    }

    Err(format!(
        "Native runner not found. Searched:\n  {}\n  build/*{runner_name}*\n  {}",
        canonical.display(),
        runner_in_source.display()
    ))
}

fn package_release(
    binary_path: &Path,
    binary_name: &str,
    version: &str,
    target: &str,
    bridge_dir: &Path,
) -> Result<(), String> {
    let is_windows = target.contains("windows");
    let dist_name = format!("{binary_name}-{version}-{target}");
    let build_dir = bridge_dir.join("build").join("release");
    let bin_dir = build_dir.join(&dist_name).join("bin");

    std::fs::create_dir_all(&bin_dir).map_err(|e| format!("Cannot create release dir: {e}"))?;

    let dest_binary = if is_windows {
        bin_dir.join(format!("{binary_name}.exe"))
    } else {
        bin_dir.join(binary_name)
    };

    std::fs::copy(binary_path, &dest_binary)
        .map_err(|e| format!("Cannot copy binary to release dir: {e}"))?;

    if is_windows {
        let archive_path = build_dir.join(format!("{dist_name}.zip"));
        let file =
            std::fs::File::create(&archive_path).map_err(|e| format!("Cannot create zip: {e}"))?;
        let mut zip_writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        let dist_root = build_dir.join(&dist_name);
        for entry in crate::walk::propagate_walk_errors(
            &dist_root,
            walkdir::WalkDir::new(&dist_root).into_iter(),
        ) {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(&build_dir)
                .map_err(|e| format!("strip_prefix: {e}"))?;
            let rel_str = rel
                .to_str()
                .ok_or_else(|| format!("Non-UTF-8 path: {}", rel.display()))?;
            zip_writer
                .start_file(rel_str, options)
                .map_err(|e| format!("zip start_file: {e}"))?;
            let mut f = std::fs::File::open(entry.path())
                .map_err(|e| format!("open {}: {e}", entry.path().display()))?;
            std::io::copy(&mut f, &mut zip_writer).map_err(|e| format!("zip write: {e}"))?;
        }
        zip_writer
            .finish()
            .map_err(|e| format!("zip finish: {e}"))?;
        let sha = sha256_hex(&std::fs::read(&archive_path).map_err(|e| format!("read zip: {e}"))?);
        println!("Archive: {}", archive_path.display());
        println!("SHA256:  {sha}");
    } else {
        let archive_path = build_dir.join(format!("{dist_name}.tar.gz"));
        let status = Command::new("tar")
            .args([
                "-czf",
                archive_path.to_str().ok_or("Non-UTF-8 archive path")?,
                "-C",
                build_dir.to_str().ok_or("Non-UTF-8 build dir")?,
                &dist_name,
            ])
            .status()
            .map_err(|e| format!("tar failed: {e}"))?;
        if !status.success() {
            return Err("tar command failed".to_string());
        }
        let sha =
            sha256_hex(&std::fs::read(&archive_path).map_err(|e| format!("read tarball: {e}"))?);
        println!("Tarball: {}", archive_path.display());
        println!("SHA256:  {sha}");
    }

    Ok(())
}

/// Check if a binary is statically linked by looking for the absence of
/// a dynamic interpreter (`Requesting program interpreter`) in its ELF
/// program headers. Static binaries have no interpreter segment.
#[cfg(target_os = "linux")]
fn is_static_binary(binary: &Path) -> bool {
    let output = Command::new("readelf")
        .args(["-l", binary.to_str().unwrap_or_default()])
        .output();
    match output {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            !stdout.contains("Requesting program interpreter")
        }
        Err(_) => {
            eprintln!("Warning: readelf failed, assuming dynamic binary");
            false
        }
    }
}

/// On NixOS, the native binary is linked against glibc with
/// interpreter `/lib64/ld-linux-x86-64.so.2`, which does not exist
/// unless `nix-ld` is enabled at the system level.
///
/// This function detects NixOS, resolves the glibc store path via
/// `nix eval`, and calls `patchelf` to rewrite the interpreter and
/// rpath so the binary can run directly in a `nix develop` shell.
///
/// On non-NixOS Linux, this is a no-op. Errors are non-fatal warnings.
#[cfg(target_os = "linux")]
fn patchelf_for_nixos(binary: &Path) -> Result<(), String> {
    // Detect NixOS by reading /etc/os-release
    let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let is_nixos = os_release.lines().any(|l| l == "ID=nixos");
    if !is_nixos {
        return Ok(());
    }

    println!("NixOS detected — patching binary ELF interpreter and rpath...");

    // Check patchelf is available
    let has_patchelf = Command::new("patchelf")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !has_patchelf {
        println!(
            "  warning: patchelf not found — binary may not run on this NixOS host.\n\
             Add patchelf to your devShell packages or install it with `nix-env -iA nixpkgs.patchelf`."
        );
        return Ok(());
    }

    // Resolve glibc store path: `nix eval --raw nixpkgs#glibc.outPath`
    let glibc_out = Command::new("nix")
        .args(["eval", "--raw", "nixpkgs#glibc.outPath"])
        .output()
        .map_err(|e| format!("Failed to run `nix eval`: {e}"))?;
    if !glibc_out.status.success() {
        println!(
            "  warning: could not resolve glibc via `nix eval` — skipping ELF patch.\n\
             Binary may not run on this NixOS host unless nix-ld is enabled."
        );
        return Ok(());
    }
    let glibc_store = String::from_utf8_lossy(&glibc_out.stdout)
        .trim()
        .to_string();

    // Resolve zlib store path: `nix eval --raw nixpkgs#zlib.outPath`
    let zlib_out = Command::new("nix")
        .args(["eval", "--raw", "nixpkgs#zlib.outPath"])
        .output()
        .map_err(|e| format!("Failed to run `nix eval` for zlib: {e}"))?;
    let zlib_rpath = if zlib_out.status.success() {
        let zlib_store = String::from_utf8_lossy(&zlib_out.stdout).trim().to_string();
        format!(":{zlib_store}/lib")
    } else {
        String::new() // zlib missing from nix store — skip
    };

    let interpreter = format!("{glibc_store}/lib/ld-linux-x86-64.so.2");
    let rpath = format!("{glibc_store}/lib{zlib_rpath}");

    // Ensure binary is writable. The file is often owned by the Docker
    // container uid (e.g. quarkus/1001). Use sudo chmod if needed.
    let is_writable = std::fs::OpenOptions::new().write(true).open(binary).is_ok();
    if !is_writable {
        let status = Command::new("sudo")
            .args(["chmod", "a+w", binary.to_str().unwrap()]) // allow-unwrap
            .status()
            .map_err(|e| format!("sudo chmod failed: {e}"))?;
        if !status.success() {
            return Err(
                "sudo chmod a+w failed — cannot make binary writable for patchelf".to_string(),
            );
        }
    }

    // patchelf --set-interpreter
    let status = Command::new("patchelf")
        .args(["--set-interpreter", &interpreter, binary.to_str().unwrap()]) // allow-unwrap
        .status()
        .map_err(|e| format!("patchelf --set-interpreter failed: {e}"))?;
    if !status.success() {
        return Err(format!(
            "patchelf --set-interpreter exited with code {}",
            status.code().unwrap_or(-1)
        ));
    }

    // patchelf --set-rpath (so libz.so.1 and libc.so.6 are found)
    let status = Command::new("patchelf")
        .args(["--set-rpath", &rpath, binary.to_str().unwrap()]) // allow-unwrap
        .status()
        .map_err(|e| format!("patchelf --set-rpath failed: {e}"))?;
    if !status.success() {
        return Err(format!(
            "patchelf --set-rpath exited with code {}",
            status.code().unwrap_or(-1)
        ));
    }

    println!("  Interpreter: {interpreter}");
    println!("  Rpath:       {rpath}");

    Ok(())
}

/// Walk up from `start` looking for a `Cargo.toml` containing `[workspace]`
/// with a `bridges/` directory as sentinel. Returns the workspace root.
pub fn find_workspace_root_from(start: &Path) -> Option<PathBuf> {
    let mut current = start.to_path_buf();
    for _ in 0..10 {
        let cargo_toml = current.join("Cargo.toml");
        if cargo_toml.exists()
            && std::fs::read_to_string(&cargo_toml)
                .map(|contents| contents.contains("[workspace]"))
                .unwrap_or(false)
            && current.join("bridges").exists()
        {
            return Some(current);
        }
        if !current.pop() {
            break;
        }
    }
    None
}

/// Locate the workspace root using the runtime CWD, not the compile-time
/// `CARGO_MANIFEST_DIR`. The compile-time macro is baked into the binary
/// and goes stale when a shared target dir reuses an xtask binary compiled
/// in a different worktree.
fn workspace_root() -> Result<PathBuf, String> {
    let start =
        std::env::current_dir().map_err(|e| format!("Cannot determine current directory: {e}"))?;
    find_workspace_root_from(&start).ok_or_else(|| {
        "Cannot locate workspace root with bridges/ — are you running from the rust-camel workspace?".to_string()
    })
}

/// Render the adjudicated marker report for the raw-HTTP lint:
/// every suppressed site's marker location and the total marker count.
fn print_raw_http_markers(report: &lint_no_raw_http_test_server::Report) {
    println!(
        "  adjudicated markers: {} (allow-raw-http)",
        report.markers.len()
    );
    for marker in &report.markers {
        println!("    {}:{}", marker.file.display(), marker.line);
    }
}

/// Same as `workspace_root()` but prints the error and exits on failure.
fn workspace_root_or_exit() -> PathBuf {
    workspace_root().unwrap_or_else(|e| {
        eprintln!("error: {e}");
        std::process::exit(1);
    })
}

/// Hand-authored schemas are not generated from Rust types, so `--check`
/// cannot diff them against a generator. Compile them and execute validation
/// against known-invalid instances; a parse-only check would pass a schema
/// that rejects nothing.
fn validate_handwritten_schemas(workspace_root: &Path) -> Result<(), String> {
    validate_jms_pool_health_schema(&workspace_root.join("schemas/jms-pool-health-config.json"))
}

fn validate_jms_pool_health_schema(path: &Path) -> Result<(), String> {
    const PROPERTIES: [&str; 4] = [
        "health_timeout_ms",
        "health_failure_threshold",
        "health_broker_probe_mode",
        "health_check_interval_ms",
    ];

    let raw = std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let schema: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;

    let properties = schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| format!("{}: missing object `properties`", path.display()))?;
    for name in PROPERTIES {
        if !properties.contains_key(name) {
            return Err(format!(
                "{}: missing required property `{name}`",
                path.display()
            ));
        }
    }
    if properties.len() != PROPERTIES.len() {
        return Err(format!(
            "{}: expected exactly {} scoped properties, found {}",
            path.display(),
            PROPERTIES.len(),
            properties.len()
        ));
    }
    if schema.get("additionalProperties") != Some(&serde_json::Value::Bool(true)) {
        return Err(format!(
            "{}: `additionalProperties` must be true",
            path.display()
        ));
    }

    let validator = jsonschema::validator_for(&schema)
        .map_err(|e| format!("{}: schema does not compile: {e}", path.display()))?;

    let invalid_instances = [
        (
            "health_timeout_ms",
            serde_json::json!({ "health_timeout_ms": 0 }),
        ),
        (
            "health_failure_threshold",
            serde_json::json!({ "health_failure_threshold": 0 }),
        ),
        (
            "health_broker_probe_mode",
            serde_json::json!({ "health_broker_probe_mode": "probe" }),
        ),
        (
            "health_check_interval_ms",
            serde_json::json!({ "health_check_interval_ms": 0 }),
        ),
    ];
    for (property, instance) in invalid_instances {
        let paths: Vec<String> = validator
            .iter_errors(&instance)
            .map(|e| e.instance_path().as_str().to_string())
            .collect();
        if paths.is_empty() {
            return Err(format!(
                "{}: schema accepted known-invalid instance for `{property}`",
                path.display()
            ));
        }
        if !paths
            .iter()
            .any(|path| path.split('/').any(|segment| segment == property))
        {
            return Err(format!(
                "{}: rejection of invalid `{property}` did not name the property (paths: {paths:?})",
                path.display()
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod handwritten_schema_tests {
    use super::*;

    const VALID_SCHEMA: &str = r#"{
        "type": "object",
        "properties": {
            "health_timeout_ms": { "type": "integer", "minimum": 1 },
            "health_failure_threshold": { "type": "integer", "minimum": 1 },
            "health_broker_probe_mode": { "type": "string", "enum": ["reuse", "skip"] },
            "health_check_interval_ms": { "type": "integer", "minimum": 1 }
        },
        "additionalProperties": true
    }"#;

    fn write_schema(root: &Path, contents: &str) {
        let schemas = root.join("schemas");
        std::fs::create_dir_all(&schemas).expect("create schemas dir"); // allow-unwrap
        std::fs::write(schemas.join("jms-pool-health-config.json"), contents)
            .expect("write schema"); // allow-unwrap
    }

    #[test]
    fn rejects_malformed_handwritten_schema() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_schema(dir.path(), "{ this is not JSON");

        let err = validate_handwritten_schemas(dir.path()).expect_err("malformed JSON must fail");
        assert!(err.contains("parse"), "got: {err}");
    }

    #[test]
    fn rejects_handwritten_schema_missing_property() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = VALID_SCHEMA.replace(
            r#",
            "health_check_interval_ms": { "type": "integer", "minimum": 1 }"#,
            "",
        );
        assert_ne!(missing, VALID_SCHEMA, "fixture must drop a property");
        write_schema(dir.path(), &missing);

        let err = validate_handwritten_schemas(dir.path()).expect_err("missing property must fail");
        assert!(err.contains("health_check_interval_ms"), "got: {err}");
    }

    #[test]
    fn accepts_valid_handwritten_schema_through_executable_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_schema(dir.path(), VALID_SCHEMA);

        validate_handwritten_schemas(dir.path()).expect("valid schema must pass validation");
    }

    #[test]
    fn rejects_permissive_handwritten_schema_that_accepts_invalid_values() {
        let dir = tempfile::tempdir().expect("tempdir");
        let permissive = r#"{
            "type": "object",
            "properties": {
                "health_timeout_ms": {},
                "health_failure_threshold": {},
                "health_broker_probe_mode": {},
                "health_check_interval_ms": {}
            },
            "additionalProperties": true
        }"#;
        write_schema(dir.path(), permissive);

        let err = validate_handwritten_schemas(dir.path())
            .expect_err("permissive schema must be rejected by executable validation");
        assert!(
            err.contains("schema accepted known-invalid instance"),
            "got: {err}"
        );
        assert!(err.contains("health_timeout_ms"), "got: {err}");
    }
}

fn run_schema_generation(check: bool) -> Result<(), String> {
    let workspace_root = workspace_root()?;
    let schemas_dir = workspace_root.join("schemas");
    let dsl_dir = schemas_dir.join("dsl");
    let ts_dir = schemas_dir.join("ts");
    // Directory creation is DEFERRED to the `!check` branch — `--check` mode
    // must be non-mutating (no create_dir_all, no writes anywhere).

    // Pure content-producing fns (no IO).
    let canonical_schema = generate_canonical_schema_content()?;
    let dsl_schema = generate_dsl_schema()?;
    let component_metadata_schema = generate_component_metadata_schema()?;

    // JSON schema artifacts: (path, content).
    let schema_artifacts: Vec<(std::path::PathBuf, String)> = vec![
        (
            schemas_dir.join("canonical-route-spec.json"),
            canonical_schema,
        ),
        (dsl_dir.join("route-schema.json"), dsl_schema.clone()),
        (
            schemas_dir.join("component-metadata.json"),
            component_metadata_schema,
        ),
    ];

    // TS artifacts: ALWAYS export to a tempdir first (never write to ts_dir
    // before the drift check; otherwise --check mode would overwrite disk
    // and the subsequent diff would always succeed).
    let temp = tempfile::tempdir().map_err(|e| format!("tempdir: {e}"))?;
    let ts_config = ts_rs::Config::new().with_out_dir(temp.path());
    export_ts_types(&ts_config)?;
    let mut temp_ts_files: Vec<(String, String)> = collect_ts_files(temp.path())?;
    // Append missing dependency files that ts_rs references but doesn't auto-generate.
    // serde_json::Value fields trigger `import type { JsonValue } from "./serde_json/JsonValue"`.
    temp_ts_files.push((
        "serde_json/JsonValue.ts".to_string(),
        "// unknown is safer than any — callers must narrow before use.\n// This file is hand-maintained because ts-rs references the import\n// path but does not auto-generate the file.\nexport type JsonValue = unknown;\n".to_string(),
    ));

    if check {
        // NON-MUTATING: no create_dir_all, no writes anywhere. Only reads.
        let mut drift: Vec<String> = Vec::new();
        for (path, expected) in &schema_artifacts {
            let actual = std::fs::read_to_string(path)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            if &actual != expected {
                drift.push(path.display().to_string());
            }
        }
        if let Err(ts_err) = check_ts_drift(&ts_dir, &temp_ts_files) {
            drift.push(ts_err);
        }
        // Verify camel-lint embedded schema matches the canonical generated copy.
        let lint_schema = workspace_root.join("crates/camel-lint/schema/route-schema.json");
        let dsl_schema_path = dsl_dir.join("route-schema.json");
        let lint_content = std::fs::read(&lint_schema)
            .map_err(|e| format!("read {}: {e}", lint_schema.display()))?;
        let dsl_content = std::fs::read(&dsl_schema_path)
            .map_err(|e| format!("read {}: {e}", dsl_schema_path.display()))?;
        if lint_content != dsl_content {
            drift.push(format!(
                "{} differs from {} ({} vs {} bytes)",
                lint_schema.display(),
                dsl_schema_path.display(),
                lint_content.len(),
                dsl_content.len()
            ));
        }

        // Hand-authored schemas have no generator to diff against, so
        // compile and execute them instead of trusting a parse-only check.
        let handwritten = validate_handwritten_schemas(&workspace_root);

        if !drift.is_empty() {
            let mut message = format!(
                "Schema drift detected. Re-run `cargo xtask schema` (regenerates \
                 schemas/dsl/route-schema.json and syncs \
                 crates/camel-lint/schema/route-schema.json)\n  {}",
                drift.join("\n  ")
            );
            if let Err(err) = &handwritten {
                message.push_str(&format!("\nHandwritten schema validation failed: {err}"));
            }
            return Err(message);
        }
        if let Err(err) = handwritten {
            return Err(format!("Handwritten schema validation failed: {err}"));
        }
        println!("OK: all schemas and TS types match.");
    } else {
        // MUTATING: create all dirs lazily, then write everything.
        std::fs::create_dir_all(&schemas_dir).map_err(|e| format!("create schemas/: {e}"))?;
        std::fs::create_dir_all(&dsl_dir).map_err(|e| format!("create schemas/dsl/: {e}"))?;
        std::fs::create_dir_all(&ts_dir).map_err(|e| format!("create schemas/ts/: {e}"))?;
        // Write JSON schema artifacts.
        for (path, content) in &schema_artifacts {
            std::fs::write(path, content).map_err(|e| format!("write {}: {e}", path.display()))?;
            println!("Generated: {}", path.display());
        }
        // Sync camel-lint's embedded copy with the generated DSL route schema.
        let lint_schema = workspace_root.join("crates/camel-lint/schema/route-schema.json");
        std::fs::write(&lint_schema, &dsl_schema)
            .map_err(|e| format!("write {}: {e}", lint_schema.display()))?;
        println!("Generated: {}", lint_schema.display());
        // Write TS files from tempdir to ts_dir.
        for (fname, content) in &temp_ts_files {
            let target = ts_dir.join(fname);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create {}: {e}", parent.display()))?;
            }
            std::fs::write(&target, content)
                .map_err(|e| format!("write {}: {e}", target.display()))?;
        }
        // Remove stale TS files on disk that no longer get generated.
        let on_disk_files: Vec<String> = std::fs::read_dir(&ts_dir)
            .map_err(|e| format!("read ts_dir: {e}"))?
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".ts"))
            .collect();
        let generated: Vec<&String> = temp_ts_files.iter().map(|(n, _)| n).collect();
        for fname in on_disk_files {
            if !generated.contains(&&fname) {
                let stale = ts_dir.join(&fname);
                std::fs::remove_file(&stale).ok();
                println!("Removed stale: {}", stale.display());
            }
        }
        println!(
            "Generated {} TS files in: {}",
            temp_ts_files.len(),
            ts_dir.display()
        );
        println!("Done! Run `quicktype` manually for Go/Python types.");
    }

    Ok(())
}

fn generate_canonical_schema_content() -> Result<String, String> {
    let schema = schemars::schema_for!(camel_api::CanonicalRouteSpec);
    serde_json::to_string_pretty(&schema).map_err(|e| format!("serialize canonical: {e}"))
}

fn generate_component_metadata_schema() -> Result<String, String> {
    let schema = schemars::schema_for!(camel_api::component_metadata::ComponentMetadata);
    serde_json::to_string_pretty(&schema).map_err(|e| format!("serialize component-metadata: {e}"))
}

fn export_ts_types(ts_config: &ts_rs::Config) -> Result<(), String> {
    // Helper macro to reduce boilerplate
    macro_rules! ts_export {
        ($config:ident, $ty:ty) => {
            <$ty as ts_rs::TS>::export($config)
                .map_err(|e| format!("TS {}: {e}", stringify!($ty)))?;
        };
    }

    // -----------------------------------------------------------------------
    // camel_api types — CanonicalRouteSpec and its transitive dependencies
    // -----------------------------------------------------------------------
    ts_export!(ts_config, camel_api::CanonicalRouteSpec);
    ts_export!(ts_config, camel_api::runtime::CanonicalStepSpec);
    ts_export!(ts_config, camel_api::runtime::CanonicalWhenSpec);
    ts_export!(ts_config, camel_api::runtime::CanonicalCircuitBreakerSpec);
    ts_export!(ts_config, camel_api::runtime::CanonicalSplitExpressionSpec);
    ts_export!(ts_config, camel_api::runtime::CanonicalSplitAggregationSpec);
    ts_export!(
        ts_config,
        camel_api::runtime::CanonicalAggregateStrategySpec
    );
    ts_export!(ts_config, camel_api::runtime::CanonicalAggregateSpec);
    ts_export!(ts_config, camel_api::runtime::CanonicalTransactedSpec);
    ts_export!(ts_config, camel_api::declarative::LanguageExpressionDef);
    // ExceptionDisposition — referenced by CatchClauseData in the DSL
    ts_export!(ts_config, camel_api::error_handler::ExceptionDisposition);
    // CanonicalConcurrencySpec — referenced by CanonicalRouteSpec
    ts_export!(ts_config, camel_api::runtime::CanonicalConcurrencySpec);
    // StreamSplitConfig + StreamSplitFormat — referenced by CanonicalSplitExpressionSpec
    ts_export!(ts_config, camel_api::splitter::StreamSplitConfig);
    ts_export!(ts_config, camel_api::splitter::StreamSplitFormat);

    // -----------------------------------------------------------------------
    // camel_dsl::route_ast DSL types — every type with the cfg_attr derive
    // -----------------------------------------------------------------------
    // Route-level config / error handling / security
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslRoute);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslStep);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslSecurityPolicy);
    // REST DSL types (rc-p86s) — the rest block surface modeled in
    // route-schema.json's envelope.
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslRest);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslRestBinding);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslRestOperation);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslRestResponse);
    // Business-error-model Task 2.2: the rest block's error_mapping table
    // (DSL-side serde mirror of camel_api::HttpErrorMapping, review m2).
    ts_export!(ts_config, camel_dsl::route_ast::HttpErrorMappingTable);
    // MCP DSL types (rc-6pikg) — the mcp block surface modeled in
    // route-schema.json's envelope.
    ts_export!(ts_config, camel_dsl::mcp::RouteDslMcp);
    ts_export!(ts_config, camel_dsl::mcp::RouteDslMcpServer);
    ts_export!(ts_config, camel_dsl::mcp::RouteDslMcpTlsConfig);
    ts_export!(ts_config, camel_dsl::mcp::RouteDslMcpTool);
    // ts-rs 12.0.1 `TS::export` writes no dependencies: without this line
    // RouteDslMcpTool.ts imports a module that is never generated while
    // `xtask schema --check` stays green.
    ts_export!(ts_config, camel_dsl::mcp::RouteDslMcpToolAnnotations);
    ts_export!(ts_config, camel_dsl::mcp::RouteDslMcpResource);
    ts_export!(ts_config, camel_dsl::route_ast::CredentialSourceDsl);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslPermissionPolicy);
    ts_export!(
        ts_config,
        camel_dsl::route_ast::RouteDslPermissionValueSource
    );
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslPermissionContext);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslErrorHandler);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslOnException);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslRedeliveryPolicy);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslCircuitBreaker);

    // Step wrappers
    ts_export!(ts_config, camel_dsl::route_ast::AggregateStep);
    ts_export!(ts_config, camel_dsl::route_ast::BeanStep);
    ts_export!(ts_config, camel_dsl::route_ast::CacheBody);
    ts_export!(ts_config, camel_dsl::route_ast::CacheClearBody);
    ts_export!(ts_config, camel_dsl::route_ast::CacheClearStep);
    ts_export!(ts_config, camel_dsl::route_ast::CacheConfig);
    ts_export!(ts_config, camel_dsl::route_ast::CacheInvalidateBody);
    ts_export!(ts_config, camel_dsl::route_ast::CacheInvalidateStep);
    ts_export!(ts_config, camel_dsl::route_ast::CachePeekStaleBody);
    ts_export!(ts_config, camel_dsl::route_ast::CachePeekStaleStep);
    ts_export!(ts_config, camel_dsl::route_ast::CacheStatsBody);
    ts_export!(ts_config, camel_dsl::route_ast::CacheStatsStep);
    ts_export!(ts_config, camel_dsl::route_ast::CacheStep);
    ts_export!(ts_config, camel_dsl::route_ast::ChoiceStep);
    ts_export!(ts_config, camel_dsl::route_ast::ConvertBodyToStep);
    ts_export!(ts_config, camel_dsl::route_ast::DelayStep);
    ts_export!(ts_config, camel_dsl::route_ast::DoTryStep);
    ts_export!(ts_config, camel_dsl::route_ast::DynamicRouterStep);
    ts_export!(ts_config, camel_dsl::route_ast::EnrichStep);
    ts_export!(ts_config, camel_dsl::route_ast::FilterStep);
    ts_export!(ts_config, camel_dsl::route_ast::FunctionStep);
    ts_export!(ts_config, camel_dsl::route_ast::LoadBalanceStep);
    ts_export!(ts_config, camel_dsl::route_ast::LogStep);
    ts_export!(ts_config, camel_dsl::route_ast::LoopStep);
    ts_export!(ts_config, camel_dsl::route_ast::MarshalStep);
    ts_export!(ts_config, camel_dsl::route_ast::MetricStep);
    ts_export!(ts_config, camel_dsl::route_ast::MulticastStep);
    // Metric grammar types (dsl-metric-step) — the step body is published
    // through camel-api's `user_metrics` grammar.
    ts_export!(ts_config, camel_api::user_metrics::MetricStepSpec);
    ts_export!(ts_config, camel_api::user_metrics::CounterSpec);
    ts_export!(ts_config, camel_api::user_metrics::HistogramSpec);
    ts_export!(ts_config, camel_api::user_metrics::HistogramValueSpec);
    ts_export!(ts_config, camel_api::user_metrics::LabelExpr);
    ts_export!(ts_config, camel_api::user_metrics::ProjectedLabel);
    ts_export!(ts_config, camel_api::user_metrics::OpenLabel);
    ts_export!(ts_config, camel_dsl::route_ast::TransactedStep);
    ts_export!(ts_config, camel_dsl::route_ast::PollEnrichStep);
    ts_export!(ts_config, camel_dsl::route_ast::RecipientListStep);
    ts_export!(ts_config, camel_dsl::route_ast::RoutingSlipStep);
    ts_export!(ts_config, camel_dsl::route_ast::ScriptStep);
    ts_export!(ts_config, camel_dsl::route_ast::SetBodyStep);
    ts_export!(ts_config, camel_dsl::route_ast::SetHeaderStep);
    ts_export!(ts_config, camel_dsl::route_ast::SetPropertyStep);
    ts_export!(ts_config, camel_dsl::route_ast::SplitStep);
    ts_export!(ts_config, camel_dsl::route_ast::StopStep);
    ts_export!(ts_config, camel_dsl::route_ast::StreamCacheStep);
    ts_export!(ts_config, camel_dsl::route_ast::ThrowStep);
    ts_export!(ts_config, camel_dsl::route_ast::ThrottleStep);
    ts_export!(ts_config, camel_dsl::route_ast::ToStep);
    ts_export!(ts_config, camel_dsl::route_ast::TransformStep);
    ts_export!(ts_config, camel_dsl::route_ast::UnmarshalStep);
    ts_export!(ts_config, camel_dsl::route_ast::ValidateStep);
    ts_export!(ts_config, camel_dsl::route_ast::WireTapStep);

    // rc-5cq9h: ts-rs 12.0.1 `TS::export` writes no dependencies —
    // without these 20 lines RouteDslStep.ts imports modules that are
    // never generated while `xtask schema --check` stays green. The
    // list is the full closure of the steps RouteDslStep.ts imports.
    ts_export!(ts_config, camel_dsl::route_ast::ClaimCheckBody);
    ts_export!(ts_config, camel_dsl::route_ast::ClaimCheckStep);
    ts_export!(ts_config, camel_dsl::route_ast::IdempotentConsumerBody);
    ts_export!(ts_config, camel_dsl::route_ast::IdempotentConsumerStep);
    ts_export!(ts_config, camel_dsl::route_ast::RemoveHeaderData);
    ts_export!(ts_config, camel_dsl::route_ast::RemoveHeaderStep);
    ts_export!(ts_config, camel_dsl::route_ast::ResequenceBatchYaml);
    ts_export!(ts_config, camel_dsl::route_ast::ResequenceCompletionYaml);
    ts_export!(ts_config, camel_dsl::route_ast::ResequenceData);
    ts_export!(ts_config, camel_dsl::route_ast::ResequenceStep);
    ts_export!(ts_config, camel_dsl::route_ast::ResequenceStreamYaml);
    ts_export!(ts_config, camel_dsl::route_ast::SamplingBody);
    ts_export!(ts_config, camel_dsl::route_ast::SamplingConfig);
    ts_export!(ts_config, camel_dsl::route_ast::SamplingStep);
    ts_export!(ts_config, camel_dsl::route_ast::ScatterGatherData);
    ts_export!(ts_config, camel_dsl::route_ast::ScatterGatherStep);
    ts_export!(ts_config, camel_dsl::route_ast::SortBody);
    ts_export!(ts_config, camel_dsl::route_ast::SortStep);
    ts_export!(ts_config, camel_dsl::route_ast::StreamCapacityPolicyYaml);
    ts_export!(ts_config, camel_dsl::route_ast::StreamGapPolicyYaml);

    // Step data types
    ts_export!(ts_config, camel_dsl::route_ast::AggregateData);
    ts_export!(ts_config, camel_dsl::route_ast::BeanStepData);
    ts_export!(ts_config, camel_dsl::route_ast::CatchClauseData);
    ts_export!(ts_config, camel_dsl::route_ast::ChoiceData);
    ts_export!(ts_config, camel_dsl::route_ast::DelayFullConfig);
    ts_export!(ts_config, camel_dsl::route_ast::DoTryData);
    ts_export!(ts_config, camel_dsl::route_ast::DynamicRouterData);
    ts_export!(ts_config, camel_dsl::route_ast::EnrichConfig);
    ts_export!(ts_config, camel_dsl::route_ast::FinallyData);
    ts_export!(ts_config, camel_dsl::route_ast::FunctionData);
    ts_export!(ts_config, camel_dsl::route_ast::LoadBalanceData);
    ts_export!(ts_config, camel_dsl::route_ast::LogConfig);
    ts_export!(ts_config, camel_dsl::route_ast::LogMessageExpr);
    ts_export!(ts_config, camel_dsl::route_ast::MulticastData);
    ts_export!(ts_config, camel_dsl::route_ast::TransactedData);
    ts_export!(ts_config, camel_dsl::route_ast::PredicateBlock);
    ts_export!(ts_config, camel_dsl::route_ast::RecipientListData);
    ts_export!(ts_config, camel_dsl::route_ast::RoutingSlipData);
    ts_export!(ts_config, camel_dsl::route_ast::ScriptData);
    ts_export!(ts_config, camel_dsl::route_ast::SetBodyConfig);
    ts_export!(ts_config, camel_dsl::route_ast::SetHeaderData);
    ts_export!(ts_config, camel_dsl::route_ast::SetPropertyData);
    ts_export!(ts_config, camel_dsl::route_ast::SplitData);
    ts_export!(ts_config, camel_dsl::route_ast::SplitExpressionConfig);
    ts_export!(ts_config, camel_dsl::route_ast::StreamConfigYaml);
    ts_export!(ts_config, camel_dsl::route_ast::ThrowData);
    ts_export!(ts_config, camel_dsl::route_ast::ThrottleData);
    ts_export!(ts_config, camel_dsl::route_ast::LoopFullConfig);
    ts_export!(ts_config, camel_dsl::route_ast::LoopWhileExpr);
    ts_export!(ts_config, camel_dsl::route_ast::EnrichBody);
    ts_export!(ts_config, camel_dsl::route_ast::StreamCacheConfig);

    // Untagged enums (body/data unions)
    ts_export!(ts_config, camel_dsl::route_ast::DelayBody);
    ts_export!(ts_config, camel_dsl::route_ast::LogBody);
    ts_export!(ts_config, camel_dsl::route_ast::LogMessageData);
    ts_export!(ts_config, camel_dsl::route_ast::LoopData);
    ts_export!(ts_config, camel_dsl::route_ast::SetBodyData);
    ts_export!(ts_config, camel_dsl::route_ast::SplitExpressionYaml);
    ts_export!(ts_config, camel_dsl::route_ast::StreamCacheBody);

    // Template types
    // TemplateParamType — camel-api type referenced by RouteDslTemplateParameter
    ts_export!(ts_config, camel_api::template::TemplateParamType);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslTemplateParameter);
    ts_export!(ts_config, camel_dsl::route_ast::RouteDslTemplatedRoute);

    Ok(())
}

fn collect_ts_files(dir: &std::path::Path) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("ts") {
            continue;
        }
        let fname = entry.file_name().to_string_lossy().into_owned();
        let content =
            std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        out.push((fname, content));
    }
    Ok(out)
}

fn check_ts_drift(ts_dir: &std::path::Path, temp_files: &[(String, String)]) -> Result<(), String> {
    let mut drift = Vec::new();

    for (fname, expected) in temp_files {
        let disk_path = ts_dir.join(fname);
        match std::fs::read_to_string(&disk_path) {
            Ok(actual) if &actual == expected => { /* match */ }
            Ok(_) => drift.push(format!("{}: content differs", fname)),
            Err(_) => drift.push(format!("{}: missing on disk", fname)),
        }
    }

    if let Ok(entries) = std::fs::read_dir(ts_dir) {
        for entry in entries.filter_map(Result::ok) {
            let fname = entry.file_name().to_string_lossy().into_owned();
            if fname.ends_with(".ts") && !temp_files.iter().any(|(n, _)| n == &fname) {
                drift.push(format!("{}: stale on disk (no longer generated)", fname));
            }
        }
    }

    if drift.is_empty() {
        Ok(())
    } else {
        Err(format!("schemas/ts/ drift: {}", drift.join("; ")))
    }
}

/// Schema envelope for the public DSL surface.
///
/// Excludes templates (which use `noyalib::compat::serde_yaml::Value` —
/// a reexport of the native Value, whose `schemars::JsonSchema` impl is
/// gated behind noyalib's `schema` feature; the workspace consumes
/// noyalib with `compat-serde-yaml` only, which does not enable it, so
/// the impl is unavailable here). Templates are internal machinery; the
/// public SDK schema is `{routes: [...]}` plus
/// `{rest: [...]}` and `{mcp: [...]}` blocks (rc-p86s/rc-6pikg —
/// modeled so R-SCHEMA validates rest/mcp-form documents instead of
/// false-positive wrapping them as bare routes).
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct RouteDslSchemaEnvelope {
    /// Optional JSON Schema URL (mirrors RouteDslRoutes.schema_url — added in Task 9).
    #[serde(rename = "$schema", default, skip_serializing)]
    schema_url: Option<String>,
    /// Route definitions.
    #[serde(default)]
    routes: Vec<camel_dsl::RouteDslRoute>,
    /// REST block definitions, lowered by `expand_rest_into` at load time.
    #[serde(default)]
    rest: Vec<camel_dsl::route_ast::RouteDslRest>,
    /// MCP block definitions, lowered by `expand_mcp_into` at load time.
    #[serde(default)]
    mcp: Vec<camel_dsl::mcp::RouteDslMcp>,
}

const DSL_SCHEMA_URL: &str =
    "https://raw.githubusercontent.com/kennycallado/rust-camel/main/schemas/dsl/route-schema.json";

fn generate_dsl_schema() -> Result<String, String> {
    let schema = schemars::schema_for!(RouteDslSchemaEnvelope);
    let mut value =
        serde_json::to_value(&schema).map_err(|e| format!("serialize DSL schema: {e}"))?;
    if let Some(obj) = value.as_object_mut() {
        // $id self-identifies the schema (per JSON Schema 2020-12 spec).
        // Tools like ajv use $id for $ref resolution.
        obj.insert(
            "$id".to_string(),
            serde_json::Value::String(DSL_SCHEMA_URL.to_string()),
        );
    }
    serde_json::to_string_pretty(&value).map_err(|e| format!("re-serialize DSL schema: {e}"))
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(data))
}

/// A single lint violation: file path, 1-based line number, line content.
#[derive(Debug, PartialEq)]
pub struct Violation {
    pub file: String,
    pub line: usize,
    pub snippet: String,
}

/// Returns true if the file path looks like a test file that should be excluded
/// from the unwrap scan.
fn is_test_file(path: &std::path::Path) -> bool {
    use std::path::Component;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    path.components()
        .any(|c| c == Component::Normal("tests".as_ref()))
        || name.starts_with("test_")
        || name.ends_with("_test.rs")
        || name.ends_with("_tests.rs")
        || name == "tests.rs"
        || name == "build.rs"
}

/// Core scanner: scan source `src` (a single `.rs` file) for `.unwrap()` / `.expect(` calls
/// that are NOT in test scope, attribute, or comment lines, and NOT marked with `// allow-unwrap`.
///
/// This function is extracted from [`lint_unwrap`] for unit-testability.
/// Brace/test-scope tracking uses the shared literal/comment-aware scanner
/// ([`scan_state`], introduced here by rc-4fs and extracted to a shared
/// module by rc-drcgf), preventing false test-scope-exit when unbalanced
/// braces appear in literals.
fn lint_unwrap_src(src: &str, file_path: &str) -> Vec<Violation> {
    use regex::Regex;
    use scan_state::TestScopeTracker;

    let unwrap_re = Regex::new(r"\.(unwrap\(\)|expect\()").expect("valid regex"); // allow-unwrap
    let lines: Vec<&str> = src.lines().collect();

    // Literal/comment-aware test-scope tracking (scan_state, rc-4fs /
    // rc-drcgf / rc-xkx42): shared tracker prevents false
    // test-scope-exit when unbalanced braces appear in literals. It also
    // widened this lint's attribute set (rc-xkx42): `#[tokio::test]` and
    // `#[cfg(all/any(..., test, ...))]` conjunctions now open test scope
    // — those unwraps were always test-scope, previously misflagged.
    let mut tracker = TestScopeTracker::new();
    let mut violations = Vec::new();

    for (line_idx, raw_line) in lines.iter().enumerate() {
        let trimmed = raw_line.trim();

        // Skip: the attribute line itself, the line that opens a test scope,
        // and all lines inside a test scope.
        if tracker.line_in_test_scope(trimmed) {
            continue;
        }

        // Skip pure comment lines (only when not mid-block-comment).
        if tracker.in_normal_context() && trimmed.starts_with("//") {
            continue;
        }

        // Skip lines with the escape hatch — also check the next line because
        // rustfmt sometimes moves `// allow-unwrap` onto the line after `expect(`
        // when the call opens a block.
        let next_line_allow = lines
            .get(line_idx + 1)
            .map(|l| l.trim() == "// allow-unwrap")
            .unwrap_or(false);
        if raw_line.contains("// allow-unwrap") || next_line_allow {
            continue;
        }

        if unwrap_re.is_match(raw_line) {
            violations.push(Violation {
                file: file_path.to_string(),
                line: line_idx + 1,
                snippet: raw_line.to_string(),
            });
        }
    }

    violations
}

/// Scan all workspace `src/**/*.rs` files (excluding test files and build.rs)
/// for `.unwrap()` and `.expect(` calls not marked with `// allow-unwrap`.
///
/// NOTE: This is a lexical scanner. UFCS forms like `Option::unwrap(x)` are
/// not caught. They are rare in this codebase; add `// allow-unwrap` if needed.
pub fn lint_unwrap(workspace_root: &Path) -> Result<Vec<Violation>, String> {
    use std::path::Component;
    use walkdir::WalkDir;

    let mut violations = Vec::new();

    for entry in crate::walk::propagate_walk_errors(
        workspace_root,
        WalkDir::new(workspace_root).follow_links(false).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();

        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        if is_test_file(path) {
            continue;
        }
        // Only process files under a `src` component (portable, no string slicing)
        if !path
            .components()
            .any(|c| c == Component::Normal("src".as_ref()))
        {
            continue;
        }
        // Skip target and worktree directories.
        // Use strip_prefix so we don't skip files when the workspace root
        // itself lives inside a worktree (see is_nested_worktree): an
        // absolute-path check would vacuously skip the whole scan set.
        let rel = path.strip_prefix(workspace_root).unwrap_or(path);
        if rel.components().any(|c| {
            c == Component::Normal("target".as_ref())
                || c == Component::Normal(".worktrees".as_ref())
        }) {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;

        violations.extend(lint_unwrap_src(&content, &path.to_string_lossy()));
    }

    Ok(violations)
}

/// Sites exempt from the unsafe-SAFETY rule (ADR-0091 §4).
///
/// Empty for v1: every `unsafe { ... }` block and `unsafe fn` must justify
/// itself. A site is added here only when a SAFETY comment cannot be written
/// without inventing an argument (a soundness hole must be fixed instead).
const UNSAFE_SAFETY_ALLOWLIST: &[(&str, usize)] = &[];

/// What an `unsafe` keyword introduces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnsafeKind {
    /// `unsafe { ... }` (and `unsafe extern "C" { ... }`) block expression.
    Block,
    /// `unsafe fn` declaration (free function, method, or trait method).
    Fn,
}

/// One `unsafe` keyword seen in normal code context.
#[derive(Debug, Clone, Copy)]
struct UnsafeSite {
    /// Zero-based line index.
    line: usize,
    /// Zero-based column index within the trimmed line.
    col: usize,
    kind: UnsafeKind,
    /// True when the block expression opened by this `unsafe` is still open
    /// at the end of its line (so an interior comment is possible).
    block_open_after_line: bool,
}

/// A `//` line comment seen in normal code context.
#[derive(Debug, Clone)]
struct LineComment {
    col: usize,
    text: String,
    is_doc: bool,
}

/// True for an outer or inner doc-comment line (`///` or `//!`).
fn is_doc_comment(trimmed: &str) -> bool {
    trimmed.starts_with("///") || trimmed.starts_with("//!")
}

/// True when the comment justifies the safety of an unsafe operation.
///
/// Code comments use `SAFETY:` or `Safety:`; rustdoc uses a `# Safety`
/// section (for `unsafe fn` declarations).
fn is_safety_comment(comment: &LineComment) -> bool {
    if comment.is_doc {
        comment.text.contains("# Safety") || comment.text.contains("# safety")
    } else {
        comment.text.contains("SAFETY:") || comment.text.contains("Safety:")
    }
}

/// True for an attribute line (outer or inner), which does not break the
/// association between a SAFETY comment and the `unsafe` keyword below it.
fn is_preceding_attr(trimmed: &str) -> bool {
    trimmed.starts_with("#[") || trimmed.starts_with("#![")
}

/// True when the `unsafe` starting at `start` is the raw identifier
/// `r#unsafe` (not the keyword).
fn is_raw_ident(chars: &[char], start: usize) -> bool {
    start >= 2 && chars[start - 1] == '#' && chars[start - 2].is_ascii_alphabetic()
}

/// Advance past whitespace and comments (`//` to end of line, nested `/* */`)
/// starting at `j`. Newlines are significant only as whitespace.
fn skip_unsafe_trivia(flat: &[char], mut j: usize) -> usize {
    loop {
        while j < flat.len() && flat[j].is_whitespace() {
            j += 1;
        }
        if j + 1 < flat.len() && flat[j] == '/' && flat[j + 1] == '/' {
            while j < flat.len() && flat[j] != '\n' {
                j += 1;
            }
            continue;
        }
        if j + 1 < flat.len() && flat[j] == '/' && flat[j + 1] == '*' {
            j += 2;
            let mut nesting = 1usize;
            while j < flat.len() && nesting > 0 {
                if j + 1 < flat.len() && flat[j] == '/' && flat[j + 1] == '*' {
                    nesting += 1;
                    j += 2;
                } else if j + 1 < flat.len() && flat[j] == '*' && flat[j + 1] == '/' {
                    nesting -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            continue;
        }
        return j;
    }
}

/// Classify the `unsafe` keyword whose word ends at `j`.
///
/// `flat` is the whole file's characters (lines joined by `\n`), so the token
/// after `unsafe` is found even when it sits on a later line across a comment
/// boundary (`unsafe\n{`, `unsafe\nfn`, `unsafe // note\n fn`).
///
/// Returns `None` for `unsafe impl` / `unsafe trait` (trait-system markers,
/// whose contract is documented at the trait declaration) and for any form
/// this lint does not classify.
fn classify_unsafe(flat: &[char], mut j: usize) -> Option<UnsafeKind> {
    loop {
        j = skip_unsafe_trivia(flat, j);
        match flat.get(j) {
            Some('{') => return Some(UnsafeKind::Block),
            Some(c) if c.is_ascii_alphabetic() || *c == '_' => {
                let start = j;
                while j < flat.len() && (flat[j].is_ascii_alphanumeric() || flat[j] == '_') {
                    j += 1;
                }
                let word: String = flat[start..j].iter().collect();
                match word.as_str() {
                    "fn" => return Some(UnsafeKind::Fn),
                    "impl" | "trait" => return None,
                    "extern" => {
                        // `unsafe extern "C" fn` / `unsafe extern "C" { ... }`:
                        // skip an optional ABI string, then classify the rest.
                        let mut k = skip_unsafe_trivia(flat, j);
                        if flat.get(k) == Some(&'"') {
                            k += 1;
                            while k < flat.len() && flat[k] != '"' {
                                if flat[k] == '\\' {
                                    k += 1;
                                }
                                k += 1;
                            }
                            j = k + 1;
                        }
                    }
                    "async" | "const" | "unsafe" | "auto" => {}
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
}

/// Literal/comment-aware analysis of one trimmed source line.
///
/// Records the `unsafe` keywords in normal code context, the trailing `//`
/// comment (for SAFETY association), and updates `depth` with the braces seen
/// in normal code context. Consumes [`scan_state::scan_line_events`], so the
/// literal/comment machine is shared with the brace-counting lints; `state`
/// persists across lines exactly like [`scan_state::scan_line`].
///
/// `flat` is the whole file's characters joined by `\n`; `line_offset` is the
/// flat index where this trimmed line starts, so classification can look past
/// the line boundary for `unsafe\n{` / `unsafe\nfn`.
fn analyze_unsafe_line(
    line: &str,
    line_offset: usize,
    flat: &[char],
    state: &mut scan_state::ScanState,
    depth: &mut i32,
) -> (Vec<UnsafeSite>, Option<LineComment>) {
    use scan_state::ScanEvent;

    let chars: Vec<char> = line.chars().collect();
    let mut raw: Vec<(usize, UnsafeKind, i32)> = Vec::new();
    let mut line_comment = None;

    scan_state::scan_line_events(line, state, &mut |event| match event {
        ScanEvent::Brace(brace, _) => match brace {
            scan_state::Brace::Open => *depth += 1,
            scan_state::Brace::Close => *depth -= 1,
        },
        ScanEvent::Ident(word, col) => {
            if word == "unsafe"
                && !is_raw_ident(&chars, col)
                && let Some(kind) = classify_unsafe(flat, line_offset + col + word.chars().count())
            {
                raw.push((col, kind, *depth));
            }
        }
        ScanEvent::LineComment(col, text) => {
            line_comment = Some(LineComment {
                col,
                text: text.to_string(),
                is_doc: is_doc_comment(line.trim_start()),
            });
        }
    });

    let final_depth = *depth;
    let sites = raw
        .into_iter()
        .map(|(col, kind, depth_at_token)| UnsafeSite {
            line: 0,
            col,
            kind,
            block_open_after_line: kind == UnsafeKind::Block && final_depth > depth_at_token,
        })
        .collect();
    (sites, line_comment)
}

/// True when another `unsafe` keyword sits between the comment at
/// (`from_line`, `from_col`) and `target`.
///
/// This is what stops an outer block's SAFETY comment from covering a nested
/// unsafe block, and an `unsafe fn`'s comment from covering blocks in its body.
fn unsafe_token_between(
    sites: &[UnsafeSite],
    from_line: usize,
    from_col: usize,
    target: &UnsafeSite,
) -> bool {
    sites.iter().any(|s| {
        let after_from = s.line > from_line || (s.line == from_line && s.col > from_col);
        let before_target = s.line < target.line || (s.line == target.line && s.col < target.col);
        after_from && before_target
    })
}

/// True when the doc block immediately above `target` contains a `# Safety`
/// section (and no other `unsafe` keyword intervenes).
fn has_doc_safety(
    lines: &[&str],
    comments: &[Option<LineComment>],
    sites: &[UnsafeSite],
    target: &UnsafeSite,
) -> bool {
    let mut k = target.line;
    let mut first_above = None;
    while k > 0 {
        k -= 1;
        let trimmed = lines[k].trim();
        if trimmed.is_empty() || is_preceding_attr(trimmed) {
            continue;
        }
        first_above = Some(k);
        break;
    }
    let Some(first) = first_above else {
        return false;
    };
    if !comments[first].as_ref().is_some_and(|c| c.is_doc) {
        return false;
    }

    let mut top = first;
    while top > 0 {
        let prev = top - 1;
        let trimmed = lines[prev].trim();
        if trimmed.is_empty() || is_preceding_attr(trimmed) {
            break;
        }
        match &comments[prev] {
            Some(c) if c.is_doc => top = prev,
            _ => break,
        }
    }

    let has_safety = (top..=first).any(|i| {
        comments[i]
            .as_ref()
            .is_some_and(|c| c.is_doc && is_safety_comment(c))
    });
    has_safety && !unsafe_token_between(sites, first, 0, target)
}

/// True when a `// SAFETY:` comment appears in the three immediately
/// preceding non-blank, non-attribute lines (or a `# Safety` doc block
/// immediately above an `unsafe fn`).
fn has_preceding_safety(
    lines: &[&str],
    comments: &[Option<LineComment>],
    sites: &[UnsafeSite],
    interior_claimed: &[bool],
    target: &UnsafeSite,
) -> bool {
    if target.kind == UnsafeKind::Fn && has_doc_safety(lines, comments, sites, target) {
        return true;
    }

    let mut checked = 0usize;
    let mut k = target.line;
    while k > 0 && checked < 3 {
        k -= 1;
        let trimmed = lines[k].trim();
        if trimmed.is_empty() || is_preceding_attr(trimmed) {
            continue;
        }
        checked += 1;
        if let Some(comment) = comments[k].as_ref()
            && is_safety_comment(comment)
            // A comment that is the interior justification of an enclosing
            // block belongs to that block; it cannot also cover a nested one.
            && !interior_claimed[k]
            && !unsafe_token_between(sites, k, comment.col, target)
        {
            return true;
        }
    }
    false
}

/// The line of the `// SAFETY:` comment that is the first non-blank line
/// inside a still-open `unsafe {` block, if any (rustfmt sometimes pushes the
/// comment inside).
fn interior_safety_line(
    lines: &[&str],
    comments: &[Option<LineComment>],
    target: &UnsafeSite,
) -> Option<usize> {
    if !target.block_open_after_line {
        return None;
    }
    let mut k = target.line + 1;
    while k < lines.len() {
        let trimmed = lines[k].trim();
        if trimmed.is_empty() {
            k += 1;
            continue;
        }
        return comments[k].as_ref().and_then(|c| {
            (!c.is_doc && (c.text.contains("SAFETY:") || c.text.contains("Safety:"))).then_some(k)
        });
    }
    None
}

/// Core scanner: return every `unsafe { ... }` block and `unsafe fn` in `src`
/// that lacks a SAFETY justification (ADR-0091 §4).
///
/// `unsafe impl` / `unsafe trait` are skipped (trait-system markers), as are
/// `unsafe` keywords inside string literals, char literals, raw strings, and
/// comments, and every site inside test scope.
fn lint_unsafe_safety_src(src: &str, file_path: &str) -> Vec<Violation> {
    use scan_state::{ScanState, TestScopeTracker};

    let lines: Vec<&str> = src.lines().collect();
    // Flatten the trimmed lines once so `unsafe` classification can look past
    // a line boundary without re-lexing the rest of the file per occurrence.
    let trimmed_lines: Vec<&str> = lines.iter().map(|line| line.trim()).collect();
    let mut line_offsets: Vec<usize> = Vec::with_capacity(trimmed_lines.len());
    let mut flat: Vec<char> = Vec::new();
    for line in &trimmed_lines {
        line_offsets.push(flat.len());
        flat.extend(line.chars());
        flat.push('\n');
    }

    let mut tracker = TestScopeTracker::new();
    let mut state = ScanState::Normal;
    let mut depth = 0i32;

    let mut sites: Vec<UnsafeSite> = Vec::new();
    let mut comments: Vec<Option<LineComment>> = Vec::with_capacity(lines.len());
    let mut test_scope: Vec<bool> = Vec::with_capacity(lines.len());

    for (line_idx, &trimmed) in trimmed_lines.iter().enumerate() {
        // Tracker and local lexer both start from Normal and consume the same
        // trimmed lines, so their literal/comment states stay in lockstep.
        let in_test = tracker.line_in_test_scope(trimmed);
        let (mut line_sites, comment) = analyze_unsafe_line(
            trimmed,
            line_offsets[line_idx],
            &flat,
            &mut state,
            &mut depth,
        );
        for site in &mut line_sites {
            site.line = line_idx;
        }
        sites.append(&mut line_sites);
        comments.push(comment);
        test_scope.push(in_test);
    }

    // A block's interior SAFETY comment is owned by that block; record the
    // lines so the comment cannot also justify a nested unsafe block.
    let mut interior_claimed = vec![false; lines.len()];
    for site in &sites {
        if site.kind == UnsafeKind::Block
            && let Some(line) = interior_safety_line(&lines, &comments, site)
        {
            interior_claimed[line] = true;
        }
    }

    let mut violations = Vec::new();
    for site in &sites {
        if test_scope[site.line] {
            continue;
        }
        let line_number = site.line + 1;
        if UNSAFE_SAFETY_ALLOWLIST
            .iter()
            .any(|(path, line)| *path == file_path && *line == line_number)
        {
            continue;
        }
        let justified = has_preceding_safety(&lines, &comments, &sites, &interior_claimed, site)
            || (site.kind == UnsafeKind::Block
                && interior_safety_line(&lines, &comments, site).is_some());
        if !justified {
            violations.push(Violation {
                file: file_path.to_string(),
                line: line_number,
                snippet: lines[site.line].trim().to_string(),
            });
        }
    }
    violations
}

/// Scan the whole workspace for `unsafe` items without a SAFETY comment.
///
/// Test files (`tests/`, `*_test.rs`, `tests.rs`, `build.rs`) are excluded at
/// the file level; `#[test]`/`#[cfg(test)]` scope is excluded line by line.
pub fn lint_unsafe_safety(workspace_root: &Path) -> Result<Vec<Violation>, String> {
    use std::path::Component;
    use walkdir::WalkDir;

    let mut violations = Vec::new();

    for entry in crate::walk::propagate_walk_errors(
        workspace_root,
        WalkDir::new(workspace_root).follow_links(false).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();

        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        if is_test_file(path) {
            continue;
        }
        let rel = path.strip_prefix(workspace_root).unwrap_or(path);
        if rel.components().any(|c| {
            c == Component::Normal("target".as_ref())
                || c == Component::Normal(".worktrees".as_ref())
                || c == Component::Normal(".git".as_ref())
        }) {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;

        violations.extend(lint_unsafe_safety_src(&content, &path.to_string_lossy()));
    }

    Ok(violations)
}

/// Third-party glob imports approved at review (ADR-0091). Exact match
/// against the imported path including the trailing `::*`.
const GLOB_IMPORT_ALLOW_LIST: &[&str] =
    &["tracing_subscriber::prelude::*", "tower_lsp::lsp_types::*"];

/// True when a trimmed line begins a `use` statement (including visibility
/// qualifiers). The path itself is validated after the statement is joined.
fn starts_use_statement(trimmed: &str) -> bool {
    trimmed.starts_with("use ")
        || trimmed.starts_with("pub use ")
        || trimmed.starts_with("pub(crate) use ")
        || trimmed.starts_with("pub(self) use ")
        || trimmed.starts_with("pub(super) use ")
}

/// Strip a `//` line comment from one physical line. Comments are removed
/// BEFORE lines are joined, so a commented-out import branch cannot leak its
/// braces, globs, or semicolon into the accumulated statement.
fn strip_line_comment(line: &str) -> &str {
    line.split("//").next().unwrap_or(line)
}

/// True when the accumulated statement is terminated. Callers pass text that
/// already had line comments stripped per line, so a trailing comment cannot
/// hide the terminator.
fn use_statement_complete(statement: &str) -> bool {
    statement.contains(';')
}

/// True when the statement is a `pub` re-export (ADR-0091 permits
/// `pub use ...::*` in non-leaf modules).
fn is_pub_use(trimmed: &str) -> bool {
    trimmed.starts_with("pub use ") || trimmed.starts_with("pub(")
}

/// Core scanner: flag `use ...::*;` outside test scope (ADR-0091).
///
/// Multi-line `use` statements are accumulated until their terminating
/// semicolon. Test-scope classification is taken from the line where the
/// statement STARTS, so a `use` inside `#[cfg(test)] mod tests { ... }` is
/// skipped even when it spans lines.
///
/// This function is extracted from [`lint_glob_imports`] for unit-testability.
fn lint_glob_imports_src(src: &str, file_path: &str) -> Vec<Violation> {
    use scan_state::TestScopeTracker;

    let lines: Vec<&str> = src.lines().collect();
    let mut tracker = TestScopeTracker::new();
    let mut violations = Vec::new();
    let mut idx = 0usize;

    while idx < lines.len() {
        let trimmed = lines[idx].trim();
        // `in_normal_context` must be read BEFORE the tracker scans this
        // line: it tells whether the line starts inside a string/comment,
        // which would make a `use`-looking line fixture content, not code.
        let normal_before = tracker.in_normal_context();
        let in_test_scope = tracker.line_in_test_scope(trimmed);

        let is_use = normal_before && !in_test_scope && starts_use_statement(trimmed);
        if !is_use {
            idx += 1;
            continue;
        }

        let start_line = idx;
        let mut statement = strip_line_comment(trimmed).trim().to_string();
        while !use_statement_complete(&statement) && idx + 1 < lines.len() {
            idx += 1;
            let continuation = lines[idx].trim();
            // Keep brace/test-scope state aligned with the file.
            tracker.line_in_test_scope(continuation);
            let cleaned = strip_line_comment(continuation).trim();
            statement.push(' ');
            statement.push_str(cleaned);
        }

        // Strip the terminator, then isolate the imported path. A `use` tree
        // may be a plain glob (`foo::*`), a braced glob (`foo::{*}`), or a
        // glob nested inside a braced list (`foo::{bar::*, baz}`); all carry
        // a `*` and none has another legal use of `*` in a use tree.
        let code = statement.trim().trim_end_matches(';').trim();
        if let Some(use_pos) = code.find("use ") {
            let target = code[use_pos + "use ".len()..].trim();
            let is_allowed = target == "super::*"
                || GLOB_IMPORT_ALLOW_LIST.contains(&target)
                || is_pub_use(trimmed);
            if target.contains('*') && !is_allowed {
                violations.push(Violation {
                    file: file_path.to_string(),
                    line: start_line + 1,
                    snippet: lines[start_line].to_string(),
                });
            }
        }

        idx += 1;
    }

    violations
}

/// Scan all workspace `*.rs` files (excluding test files) for glob imports
/// outside test scope. Enforces ADR-0091.
pub fn lint_glob_imports(workspace_root: &Path) -> Result<Vec<Violation>, String> {
    use std::path::Component;
    use walkdir::WalkDir;

    let mut violations = Vec::new();

    for entry in crate::walk::propagate_walk_errors(
        workspace_root,
        WalkDir::new(workspace_root).follow_links(false).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();

        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        if is_test_file(path) {
            continue;
        }
        // Skip target and worktree directories. `strip_prefix` keeps the
        // scan alive when the workspace root itself is a worktree.
        let rel = path.strip_prefix(workspace_root).unwrap_or(path);
        if rel.components().any(|c| {
            c == Component::Normal("target".as_ref())
                || c == Component::Normal(".worktrees".as_ref())
                || c == Component::Normal(".git".as_ref())
        }) {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;

        violations.extend(lint_glob_imports_src(&content, &path.to_string_lossy()));
    }

    Ok(violations)
}

/// One crate's `missing_docs` ratchet entry from
/// `scripts/xtask/missing_docs_baselines.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingDocsBaseline {
    /// Workspace package name (for example `camel-api`).
    pub crate_name: String,
    /// Highest `missing_docs` warning count allowed (ADR-0091 §5).
    pub count: u32,
}

/// A crate whose measured `missing_docs` warning count exceeds its baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingDocsViolation {
    /// Workspace package name.
    pub crate_name: String,
    /// Configured ceiling.
    pub baseline: u32,
    /// Measured count.
    pub actual: u32,
    /// `actual - baseline`.
    pub overage: u32,
}

/// Baselines file inside `scripts/xtask/`.
pub const MISSING_DOCS_BASELINES_FILE: &str = "missing_docs_baselines.toml";

#[derive(serde::Deserialize)]
struct MissingDocsBaselinesFile {
    #[serde(flatten)]
    crates: std::collections::BTreeMap<String, MissingDocsBaselineEntry>,
}

#[derive(serde::Deserialize)]
struct MissingDocsBaselineEntry {
    count: u32,
}

/// Pure ratchet comparison: a violation exists only when `actual > baseline`.
/// Counts below the baseline are permitted (the ratchet only forbids growth).
pub fn check_against_baseline(
    baseline: u32,
    actual: u32,
    crate_name: &str,
) -> Option<MissingDocsViolation> {
    (actual > baseline).then(|| MissingDocsViolation {
        crate_name: crate_name.to_string(),
        baseline,
        actual,
        overage: actual - baseline,
    })
}

/// Parse the baselines TOML. Each `[crate-name]` table must carry `count`.
pub fn parse_missing_docs_baselines(src: &str) -> Result<Vec<MissingDocsBaseline>, String> {
    let file: MissingDocsBaselinesFile = toml::from_str(src).map_err(|e| e.to_string())?;
    Ok(file
        .crates
        .into_iter()
        .map(|(crate_name, entry)| MissingDocsBaseline {
            crate_name,
            count: entry.count,
        })
        .collect())
}

/// Read and parse `scripts/xtask/missing_docs_baselines.toml`. A missing file
/// is an error: a deleted ratchet must not silently pass.
fn read_missing_docs_baselines(workspace_root: &Path) -> Result<Vec<MissingDocsBaseline>, String> {
    let path = workspace_root
        .join("scripts")
        .join("xtask")
        .join(MISSING_DOCS_BASELINES_FILE);
    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse_missing_docs_baselines(&content).map_err(|e| format!("invalid {}: {e}", path.display()))
}

/// Count `missing_docs` compiler messages in `cargo check --message-format=json`
/// output, restricted to diagnostics whose primary span lives under
/// `crate_dir` (a crate's dependencies may enable the lint independently).
/// Deduplicates by `(file, line, rendered[:80])` so one item is counted once.
fn count_missing_docs_messages(raw: &str, crate_dir: &Path, workspace_root: &Path) -> u32 {
    let mut seen = std::collections::BTreeSet::new();
    for line in raw.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(diag) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if diag.get("reason").and_then(|r| r.as_str()) != Some("compiler-message") {
            continue;
        }
        let message = &diag["message"];
        if message
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(|c| c.as_str())
            != Some("missing_docs")
        {
            continue;
        }
        let span = message
            .get("spans")
            .and_then(|s| s.as_array())
            .and_then(|s| s.first());
        let file_name = span
            .and_then(|s| s.get("file_name"))
            .and_then(|f| f.as_str())
            .unwrap_or("");
        let absolute = if Path::new(file_name).is_absolute() {
            PathBuf::from(file_name)
        } else {
            workspace_root.join(file_name)
        };
        if !absolute.starts_with(crate_dir) {
            continue;
        }
        let line_start = span
            .and_then(|s| s.get("line_start"))
            .and_then(|l| l.as_u64())
            .unwrap_or(0);
        let rendered: String = message
            .get("rendered")
            .and_then(|r| r.as_str())
            .unwrap_or("")
            .chars()
            .take(80)
            .collect();
        seen.insert((absolute, line_start, rendered));
    }
    seen.len() as u32
}

/// Run `cargo check -p <crate>` and count the crate's own `missing_docs`
/// warnings. Any cargo failure (including an unknown package) is an error.
fn count_missing_docs(
    workspace_root: &Path,
    crate_name: &str,
    crate_dir: &Path,
) -> Result<u32, String> {
    let output = Command::new("cargo")
        .args(["check", "-p", crate_name, "--message-format=json"])
        .current_dir(workspace_root)
        // Force the lint from the command line: crates that have not opted in
        // with `#![warn(missing_docs)]` still report, so the ratchet measures
        // what WOULD be warned (ADR-0091 §5). Ambient flags must not turn the
        // `warn` lint into a hard error, so they are replaced, not extended.
        .env("RUSTFLAGS", "--warn missing_docs")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .output()
        .map_err(|e| format!("cannot run cargo check -p {crate_name}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo check -p {crate_name} failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(count_missing_docs_messages(
        &String::from_utf8_lossy(&output.stdout),
        crate_dir,
        workspace_root,
    ))
}

/// Map workspace package names to their manifest directories, so diagnostics
/// can be attributed to the crate that owns the file.
fn workspace_package_dirs(
    workspace_root: &Path,
) -> Result<std::collections::BTreeMap<String, PathBuf>, String> {
    let output = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(workspace_root)
        .output()
        .map_err(|e| format!("cannot run cargo metadata: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("cannot parse cargo metadata JSON: {e}"))?;
    let mut packages = std::collections::BTreeMap::new();
    for package in metadata
        .get("packages")
        .and_then(|p| p.as_array())
        .into_iter()
        .flatten()
    {
        let name = package.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let manifest = package
            .get("manifest_path")
            .and_then(|m| m.as_str())
            .unwrap_or("");
        if name.is_empty() || manifest.is_empty() {
            continue;
        }
        if let Some(dir) = Path::new(manifest).parent() {
            packages.insert(name.to_string(), dir.to_path_buf());
        }
    }
    Ok(packages)
}

/// ADR-0091 §5 rustdoc ratchet: measure each baseline crate's `missing_docs`
/// warning count and flag any crate above its baseline. Crates listed in the
/// baselines but absent from the workspace are skipped with a notice; crates in
/// the workspace without a baseline are reported only as an aggregate notice
/// because the ratchet is opt-in.
pub fn lint_missing_docs_ratchet(
    workspace_root: &Path,
) -> Result<Vec<MissingDocsViolation>, String> {
    let baselines = read_missing_docs_baselines(workspace_root)?;
    let packages = workspace_package_dirs(workspace_root)?;
    let mut violations = Vec::new();

    for baseline in &baselines {
        let Some(crate_dir) = packages.get(&baseline.crate_name) else {
            println!(
                "  {}: not in workspace — skipped (crate may have been removed)",
                baseline.crate_name
            );
            continue;
        };
        let actual = count_missing_docs(workspace_root, &baseline.crate_name, crate_dir)?;
        match check_against_baseline(baseline.count, actual, &baseline.crate_name) {
            Some(violation) => violations.push(violation),
            None if actual < baseline.count => println!(
                "  {}: {actual} missing-docs warnings, baseline {} — decreased (ok)",
                baseline.crate_name, baseline.count
            ),
            None => {}
        }
    }

    let covered: std::collections::BTreeSet<&str> =
        baselines.iter().map(|b| b.crate_name.as_str()).collect();
    let uncovered = packages
        .keys()
        .filter(|name| !covered.contains(name.as_str()))
        .count();
    if uncovered > 0 {
        println!("  note: {uncovered} workspace package(s) not covered by the ratchet (opt-in)");
    }

    Ok(violations)
}

/// Core scanner: scan source `src` (a single `.rs` file) for `pub enum`
/// declarations that violate ADR-0049: a contract-crate pub enum must carry
/// `#[non_exhaustive]` OR a directly attached
/// `/// exhaustive-by-contract: <non-empty rationale>` rustdoc note.
/// A plain `//` comment or an empty rationale does NOT satisfy the rule.
///
/// The scanner is purely lexical (no I/O, no parser) so it can be unit-tested
/// in isolation via `lint_non_exhaustive_src`. The walker that drives it is
/// [`lint_non_exhaustive`].
pub fn lint_non_exhaustive_src(src: &str, file_path: &str) -> Vec<Violation> {
    use regex::Regex;

    let enum_re = Regex::new(r"^\s*pub\s+enum\s+(\w+)").expect("valid regex"); // allow-unwrap
    let note_re = Regex::new(r"^///\s*exhaustive-by-contract:\s*(\S.*)$").expect("valid regex"); // allow-unwrap

    let lines: Vec<&str> = src.lines().collect();
    let mut violations = Vec::new();

    for (idx, raw_line) in lines.iter().enumerate() {
        if !enum_re.is_match(raw_line) {
            continue;
        }

        // Walk backwards over the attached attribute/doc/comment region.
        // The region terminates at the first blank line, at the first non-
        // attribute/doc/comment line, or at the start of the file.
        let mut has_non_exhaustive = false;
        let mut has_valid_note = false;

        let mut i = idx;
        while i > 0 {
            i -= 1;
            let trimmed = lines[i].trim();

            if trimmed.is_empty() {
                // Blank line: rustdoc above is detached, does not satisfy.
                break;
            }
            if trimmed.starts_with("#[") {
                if trimmed.contains("non_exhaustive") {
                    has_non_exhaustive = true;
                }
                continue;
            }
            if trimmed.starts_with("///") {
                if !has_valid_note && note_re.is_match(trimmed) {
                    has_valid_note = true;
                }
                continue;
            }
            if trimmed.starts_with("//") {
                // Plain comment: included in the region but does NOT satisfy
                // the rule (only `///` rustdoc counts).
                continue;
            }
            // Anything else (use, struct, code, …): region ends.
            break;
        }

        if !has_non_exhaustive && !has_valid_note {
            violations.push(Violation {
                file: file_path.to_string(),
                line: idx + 1,
                snippet: raw_line.to_string(),
            });
        }
    }

    violations
}

/// Scan the three contract-crate source roots
/// (`crates/camel-api/src`, `crates/components/camel-component-api/src`,
/// `crates/languages/camel-language-api/src`) for `pub enum` declarations
/// that violate ADR-0049. See [`lint_non_exhaustive_src`] for the rule.
///
/// Test files are excluded by [`is_test_file`] so a pub enum inside
/// `#[cfg(test)] mod tests { ... }` is not released contract surface.
/// Returns true if `path` contains a `.worktrees/` component that is a
/// STRICT SUBDIRECTORY of `workspace_root` (i.e. a nested worktree).
///
/// The current worktree's own path is NOT considered nested — when the
/// workspace itself lives under `.worktrees/<branch>/`, every path under the
/// workspace root would otherwise be incorrectly excluded.
fn is_nested_worktree(path: &Path, workspace_root: &Path) -> bool {
    use std::path::Component;
    let rel = match path.strip_prefix(workspace_root) {
        Ok(r) => r,
        Err(_) => return false,
    };
    rel.components()
        .any(|c| c == Component::Normal(".worktrees".as_ref()))
}

pub fn lint_non_exhaustive(workspace_root: &Path) -> Result<Vec<Violation>, String> {
    use std::path::Component;
    use walkdir::WalkDir;

    let roots = [
        workspace_root.join("crates/camel-api/src"),
        workspace_root.join("crates/components/camel-component-api/src"),
        workspace_root.join("crates/languages/camel-language-api/src"),
    ];

    let mut violations = Vec::new();

    for root in roots.iter() {
        if !root.exists() {
            // Be permissive: a missing root is not a hard error (e.g. when
            // the crate is filtered out of a partial checkout). The other
            // roots are still scanned.
            continue;
        }

        for entry in crate::walk::propagate_walk_errors(
            root,
            WalkDir::new(root).follow_links(false).into_iter(),
        ) {
            let entry = entry?;
            let path = entry.path();

            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            if is_test_file(path) {
                continue;
            }
            if path
                .components()
                .any(|c| c == Component::Normal("target".as_ref()))
            {
                continue;
            }
            if is_nested_worktree(path, workspace_root) {
                continue;
            }

            let content = std::fs::read_to_string(path)
                .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;

            violations.extend(lint_non_exhaustive_src(&content, &path.to_string_lossy()));
        }
    }

    Ok(violations)
}

/// Read the ignore-policy allowlist from `scripts/xtask/allowlist-ignore.txt`.
///
/// Same format as `allowlist-log-levels.txt`: one relative path per line,
/// `#` for comments, blank lines ignored. Returns an empty set if the file
/// does not exist (caller treats empty set as "no allowlist entries").
pub fn load_ignore_allowlist(workspace_root: &Path) -> std::collections::HashSet<String> {
    let allowlist_path = workspace_root
        .join("scripts")
        .join("xtask")
        .join("allowlist-ignore.txt");
    std::fs::read_to_string(&allowlist_path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
        .map(|l| l.trim().to_string())
        .collect()
}

/// Classified prefix on a `#[ignore = "..."]` reason string. The `Err` arm
/// carries a short rule code that becomes the prefix of the violation snippet
/// (e.g. `ignore:invalid-prefix:`, `ignore:empty-detail:`).
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum IgnoreReasonKind {
    PreBuilt,
    SlowTest,
}

/// Validate a reason string against the closed vocabulary from ADR-0054.
///
/// Returns `Ok(kind)` for a well-formed reason, or `Err(code)` where
/// `code` is one of `"invalid-prefix"` / `"empty-detail"`. The caller
/// emits the rule code as `ignore:<code>:` in the Violation snippet.
fn validate_ignore_reason(reason: &str) -> Result<IgnoreReasonKind, &'static str> {
    if let Some(detail) = reason.strip_prefix("requires pre-built ") {
        if detail.trim().is_empty() {
            return Err("empty-detail");
        }
        return Ok(IgnoreReasonKind::PreBuilt);
    }
    // `requires live` was removed from the closed vocabulary per ADR-0054 rev.
    // Emit a migration error instead of a generic invalid-prefix.
    // Only match when followed by space or colon (not when `live` is part of
    // a longer word like `livewire`).
    if reason.starts_with("requires live ") || reason.starts_with("requires live:") {
        return Err("migration-error");
    }
    if let Some(detail) = reason.strip_prefix("slow test: ") {
        if detail.trim().is_empty() {
            return Err("empty-detail");
        }
        return Ok(IgnoreReasonKind::SlowTest);
    }
    Err("invalid-prefix")
}

/// Sentinel `file` value for allowlist reverse-check violations that have no
/// single source line (see ADR-0054 allowlist coupling rules).
const IGNORE_ALLOWLIST_SENTINEL_FILE: &str = "<allowlist>";

/// Prefix path under which allowlist entries must be a direct child.
const IGNORE_ALLOWLIST_PREFIX: &str = "crates/components/camel-component-wasm/tests/";

/// Scan all workspace `crates/**/*.rs` and `examples/**/*.rs` files for
/// `#[ignore]` attributes that violate ADR-0054.
///
/// Rules enforced:
///   - Every `#[ignore]` must carry a reason string from the closed
///     vocabulary: `requires pre-built <detail>` | `slow test: <detail>`.
///   - Bare `#[ignore]` is rejected.
///   - The allowlist `scripts/xtask/allowlist-ignore.txt` is checked
///     bidirectionally (forward + reverse + mixed-reason). See ADR-0054.
///
/// Exclusion rules:
///   - Files under `target/`, `.worktrees/`, `scripts/`, `bridges/` are skipped.
///   - Files NOT under a `crates/` or `examples/` subdirectory are skipped.
///   - Test files are NOT skipped (unlike `lint_log_levels`) — `#[ignore]`
///     semantics in `tests/` are exactly the surface the lint must police.
pub fn lint_ignore(workspace_root: &Path) -> Result<Vec<Violation>, String> {
    use regex::Regex;
    use std::collections::HashMap;
    use std::path::Component;
    use walkdir::WalkDir;

    let allowlist = load_ignore_allowlist(workspace_root);
    // Use `r#"..."#` (not `r"..."`) because the regex body contains `"`.
    // The regex itself: `#[ignore]` optionally followed by ` = "..."`.
    let ignore_re = Regex::new(r#"#\[ignore\s*(?:=\s*"([^"]*)")?\]"#).expect("valid regex"); // allow-unwrap

    // Per-file state: (has_any_pre_built, has_any_non_pre_built)
    // Drives the forward / mixed-reason checks.
    let mut file_state: HashMap<String, (bool, bool)> = HashMap::new();

    let mut violations = Vec::new();

    // Docs-audits contract (e_gpt ruling 2026-09-16): audits evidence
    // is fleet-internal. Nothing under docs/audits may be tracked, and
    // .gitignore may not re-include it. Decisions go to docs/adr,
    // behavior to openspec specs.
    {
        let git_out = std::process::Command::new("git")
            .args(["ls-files", "--", "docs/audits"])
            .current_dir(workspace_root)
            .output();
        if let Ok(out) = git_out {
            let tracked = String::from_utf8_lossy(&out.stdout);
            for f in tracked.lines().filter(|l| !l.trim().is_empty()) {
                violations.push(Violation {
                    file: f.to_string(),
                    line: 0,
                    snippet: "tracked file under docs/audits — audits are not \
                              versioned; decisions -> docs/adr, evidence -> fleet \
                              inbox (e_gpt ruling 2026-09-16)"
                        .to_string(),
                });
            }
        }
        let gitignore = workspace_root.join(".gitignore");
        if let Ok(text) = std::fs::read_to_string(&gitignore) {
            for (i, line) in text.lines().enumerate() {
                let l = line.trim();
                if l.starts_with("!docs/audits") {
                    violations.push(Violation {
                        file: ".gitignore".to_string(),
                        line: i + 1,
                        snippet: format!(
                            "{l} — docs/audits must not be re-included \
                             (e_gpt ruling 2026-09-16)"
                        ),
                    });
                }
            }
        }
    }

    for entry in crate::walk::propagate_walk_errors(
        workspace_root,
        WalkDir::new(workspace_root).follow_links(false).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();

        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }

        // Compute the path relative to the workspace root so the
        // component-based filters see the in-workspace layout (e.g. when
        // the workspace itself lives under `.worktrees/<branch>/`).
        let rel = path.strip_prefix(workspace_root).unwrap_or(path);
        let rel_components: Vec<_> = rel.components().collect();

        // Skip meta-tooling / build directories.
        if rel.components().any(|c| {
            c == Component::Normal("target".as_ref())
                || c == Component::Normal(".worktrees".as_ref())
                || c == Component::Normal("scripts".as_ref())
                || c == Component::Normal("bridges".as_ref())
        }) {
            continue;
        }

        // Only scan files under a `crates/` or `examples/` subdirectory.
        if rel_components.is_empty() {
            continue;
        }
        let first = rel_components[0];
        if first != Component::Normal("crates".as_ref())
            && first != Component::Normal("examples".as_ref())
        {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;

        // Normalize the relative path to forward slashes for consistent
        // allowlist comparison (Windows paths use `\`).
        let file_rel = rel.to_string_lossy().replace('\\', "/");

        let mut has_pre_built = false;
        let mut has_non_pre_built = false;

        for (line_idx, raw_line) in content.lines().enumerate() {
            let trimmed = raw_line.trim();

            // Skip comment lines (single-line `//` and inner-doc `//!`).
            // This prevents false positives on lines like
            // `// REDIS-009: ... (#[ignore] by default)` and
            // `//! All tests ... #[ignore] ...`.
            if trimmed.starts_with("//") {
                continue;
            }

            // A line may carry multiple `#[ignore]` attributes (unusual but
            // legal). Find all matches on this line.
            for cap in ignore_re.captures_iter(raw_line) {
                let line_no = line_idx + 1;
                if let Some(reason_match) = cap.get(1) {
                    let reason = reason_match.as_str();
                    match validate_ignore_reason(reason) {
                        Ok(IgnoreReasonKind::PreBuilt) => {
                            has_pre_built = true;
                        }
                        Ok(IgnoreReasonKind::SlowTest) => {
                            has_non_pre_built = true;
                        }
                        Err(code) => {
                            violations.push(Violation {
                                file: file_rel.clone(),
                                line: line_no,
                                snippet: format!(
                                    "ignore:{}: reason {:?} must use one of the closed-vocabulary prefixes: \
                                     `requires pre-built <detail>` | `slow test: <detail>` \
                                     (see ADR-0054) — {}",
                                    code, reason, raw_line.trim()
                                ),
                            });
                        }
                    }
                } else {
                    // Bare `#[ignore]` — no reason string supplied.
                    violations.push(Violation {
                        file: file_rel.clone(),
                        line: line_no,
                        snippet: format!(
                            "ignore:missing-reason: bare #[ignore] — add a reason string from the \
                             closed vocabulary (see ADR-0054): {}",
                            raw_line.trim()
                        ),
                    });
                }
            }
        }

        file_state.insert(file_rel, (has_pre_built, has_non_pre_built));
    }

    // -------- Forward check --------
    // Every file containing a `requires pre-built` test must be in the
    // allowlist (which the CI job consumes to run those tests).
    for (file_rel, (has_pre_built, _)) in &file_state {
        if *has_pre_built && !allowlist.contains(file_rel) {
            violations.push(Violation {
                file: file_rel.clone(),
                line: 0,
                snippet: format!(
                    "ignore:pre-built-not-in-allowlist: file contains `requires pre-built` tests \
                     but is not listed in scripts/xtask/allowlist-ignore.txt (see ADR-0054): \
                     {}",
                    file_rel
                ),
            });
        }
    }

    // -------- Reverse check --------
    // For each allowlist entry, verify (a) the path is in-scope, (b) the
    // file exists, (c) the file contains at least one pre-built test.
    for entry in &allowlist {
        // (a) In-scope: direct-child `.rs` file under the WASM tests dir.
        let after_prefix = match entry.strip_prefix(IGNORE_ALLOWLIST_PREFIX) {
            Some(s) => s,
            None => {
                violations.push(Violation {
                    file: IGNORE_ALLOWLIST_SENTINEL_FILE.to_string(),
                    line: 0,
                    snippet: format!(
                        "ignore:allowlist-out-of-scope: allowlist entry must be a direct-child \
                         `.rs` file under `crates/components/camel-component-wasm/tests/` \
                         (see ADR-0054): {}",
                        entry
                    ),
                });
                continue;
            }
        };
        if after_prefix.is_empty() || after_prefix.contains('/') || !after_prefix.ends_with(".rs") {
            violations.push(Violation {
                file: IGNORE_ALLOWLIST_SENTINEL_FILE.to_string(),
                line: 0,
                snippet: format!(
                    "ignore:allowlist-out-of-scope: allowlist entry must be a direct-child \
                     `.rs` file under `crates/components/camel-component-wasm/tests/` \
                     (see ADR-0054): {}",
                    entry
                ),
            });
            continue;
        }

        // (b) Exists on disk.
        let full_path = workspace_root.join(entry);
        if !full_path.is_file() {
            violations.push(Violation {
                file: IGNORE_ALLOWLIST_SENTINEL_FILE.to_string(),
                line: 0,
                snippet: format!(
                    "ignore:allowlist-stale: allowlist entry points to a non-existent file \
                     (see ADR-0054): {}",
                    entry
                ),
            });
            continue;
        }

        // (c) Contains at least one `requires pre-built` test.
        let has_pre_built = file_state.get(entry).map(|(pb, _)| *pb).unwrap_or(false);
        if !has_pre_built {
            violations.push(Violation {
                file: IGNORE_ALLOWLIST_SENTINEL_FILE.to_string(),
                line: 0,
                snippet: format!(
                    "ignore:allowlist-no-pre-built-test: allowlist entry must contain at least \
                     one `requires pre-built` test (see ADR-0054): {}",
                    entry
                ),
            });
        }
    }

    // -------- Mixed-reason check --------
    // For each allowlisted file, every `#[ignore]` reason must be
    // `requires pre-built`. A file with mixed reasons would cause the CI
    // job to incorrectly execute live-service tests.
    for entry in &allowlist {
        if let Some((_, has_non_pre_built)) = file_state.get(entry)
            && *has_non_pre_built
        {
            violations.push(Violation {
                file: entry.clone(),
                line: 0,
                snippet: format!(
                    "ignore:allowlist-mixed-reasons: allowlisted file must contain ONLY \
                     `requires pre-built` tests (the wasm-integration CI job would otherwise \
                     run live-service tests — see ADR-0054): {}",
                    entry
                ),
            });
        }
    }

    Ok(violations)
}

/// Scan all workspace `src/**/*.rs` files for `error!()` calls not annotated
/// with one of:
///   // log-policy: system-broken
///   // log-policy: outside-contract
///   // log-policy: handler-owned   (forbids error! — must be warn!/debug!)
///
/// Exclusion rules:
///   - Test files (`tests/`, `*_test.rs`, `*_tests.rs`) and `build.rs` skipped by name.
///   - Inside production files, `#[cfg(test)] mod ...` and `#[test] fn ...`
///     blocks are tracked and excluded (ported from lint_unwrap's
///     `pending_test_attr` / `test_scope_entry_depth` logic).
///
/// See ADR-0012 for the convention.

#[derive(Debug, PartialEq)]
enum LogPolicyKind {
    SystemBroken,
    OutsideContract,
    HandlerOwned,
    Unknown(String),
}

fn parse_log_policy(line: &str) -> Option<LogPolicyKind> {
    let trimmed = line.trim();
    if !trimmed.starts_with("//") {
        return None;
    }
    let payload = trimmed.trim_start_matches('/').trim();
    if !payload.starts_with("log-policy:") {
        return None;
    }
    let kind = payload.trim_start_matches("log-policy:").trim();
    Some(match kind {
        "system-broken" => LogPolicyKind::SystemBroken,
        "outside-contract" => LogPolicyKind::OutsideContract,
        "handler-owned" => LogPolicyKind::HandlerOwned,
        other => LogPolicyKind::Unknown(other.to_string()),
    })
}

/// Returns true if the function enclosing `line_idx` contains at least one of:
///   - `increment_errors(` (metric call)
///   - `force_unhealthy_for_route(` (health pin)
///   - an `if !bridged { ... }` guard wrapping the error! call.
///
/// Lexical approximation:
///   - The enclosing function is found by walking backwards to the nearest `fn `.
///   - The function body is bounded by brace-balanced scanning from the `fn`.
///   - Guard detection walks backwards counting braces; if we hit `if !bridged`
///     before exiting the enclosing scope, we're inside the guard.
///
/// Limitations: brace-counting is purely lexical; braces inside string literals
/// or comments can affect counts. Unusual cases can be suppressed with
/// `// allow-log-levels`.
fn has_replacement_signal(lines: &[&str], error_line_idx: usize) -> bool {
    let fn_start = (0..=error_line_idx)
        .rev()
        .find(|&i| lines.get(i).map(|l| l.contains("fn ")).unwrap_or(false))
        .unwrap_or(0);
    let mut depth: i32 = 0;
    let mut seen_open = false;
    let mut fn_end = error_line_idx;
    for (i, line) in lines.iter().enumerate().skip(fn_start) {
        for ch in line.chars() {
            match ch {
                '{' => {
                    depth += 1;
                    seen_open = true;
                }
                '}' => depth -= 1,
                _ => {}
            }
        }
        if seen_open && depth <= 0 {
            fn_end = i;
            break;
        }
    }
    let body_text: String = lines[fn_start..=fn_end.min(lines.len().saturating_sub(1))].join("\n");
    if body_text.contains("increment_errors(") {
        return true;
    }
    if body_text.contains("force_unhealthy_for_route(") {
        return true;
    }
    let mut d: i32 = 0;
    for (_idx, line) in lines[..=error_line_idx].iter().enumerate().rev() {
        for ch in line.chars() {
            match ch {
                '}' => d += 1,
                '{' => d -= 1,
                _ => {}
            }
        }
        if d < 0 && line.contains("if !bridged") {
            return true;
        }
    }
    false
}

const LABEL_REGEX: &str = r"^(b-prime|e|g):[a-z][a-z0-9-]*:[a-z][a-z0-9-]+$";
const BD_ID_REGEX: &str = r"bd\s+[a-z0-9][a-z0-9-]*";
const TODO_MARKER_REGEX: &str = r"TODO\(ADR-0012-[a-z-]+\)";

/// Extract the string-literal second argument of `increment_errors(...)` if
/// present on this line. Returns None if the call doesn't appear or the
/// argument can't be extracted as a string literal.
fn extract_increment_errors_label(line: &str) -> Option<&str> {
    let idx = line.find("increment_errors(")?;
    let after = &line[idx + "increment_errors(".len()..];
    let comma = after.find(',')?;
    let rest = after[comma + 1..].trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(&rest[..end])
}

/// Walks the enclosing function body and checks every
/// `increment_errors(route_id, "label")` call. Returns a Violation for the
/// first label that doesn't match LABEL_REGEX. Returns None if all labels
/// match or there are no `increment_errors` calls.
fn check_labels_in_function(lines: &[&str], error_line_idx: usize) -> Option<Violation> {
    use regex::Regex;
    let label_re = Regex::new(LABEL_REGEX).expect("valid label regex"); // allow-unwrap

    let fn_start = (0..=error_line_idx)
        .rev()
        .find(|&i| lines.get(i).map(|l| l.contains("fn ")).unwrap_or(false))
        .unwrap_or(0);
    let mut depth: i32 = 0;
    let mut seen_open = false;
    let mut fn_end = error_line_idx;
    for (i, line) in lines.iter().enumerate().skip(fn_start) {
        for ch in line.chars() {
            match ch {
                '{' => {
                    depth += 1;
                    seen_open = true;
                }
                '}' => depth -= 1,
                _ => {}
            }
        }
        if seen_open && depth <= 0 {
            fn_end = i;
            break;
        }
    }

    for (i, line) in lines.iter().enumerate().take(fn_end + 1).skip(fn_start) {
        if let Some(label) = extract_increment_errors_label(line)
            && !label_re.is_match(label)
        {
            return Some(Violation {
                file: String::new(), // filled in by caller
                line: i + 1,
                snippet: format!(
                    "{}  (increment_errors label '{}' does not match <category>:<component>:<site> with category in {{b-prime, e, g}} — see ADR-0012)",
                    line.trim(),
                    label
                ),
            });
        }
    }
    None
}

fn should_report(
    _lines: &[&str],
    _line_idx: usize,
    raw_line: &str,
    file_rel: &str,
    allowlist: &std::collections::HashSet<String>,
) -> bool {
    let key = format!("{}:{}", file_rel, _line_idx + 1);
    if allowlist.contains(&key) {
        return false;
    }
    if raw_line.contains("// allow-log-levels") {
        return false;
    }
    true
}

/// Counts `// allow-log-levels` occurrences across all scanned `.rs` files.
/// Returns a Vec of (file, line) for each inline escape.
///
/// Excludes `scripts/xtask/` because that directory contains the lint itself —
/// its doc comments, string literals, test fixtures, and regex definitions all
/// mention the marker syntax and would otherwise be self-flagged as escapes.
/// ADR-0012 applies to component code under `crates/` and `examples/`, not to
/// meta-tooling.
fn count_inline_escapes(workspace_root: &Path) -> Result<Vec<(String, usize)>, String> {
    use std::path::Component;
    use walkdir::WalkDir;
    let escape_re = regex::Regex::new(r"//\s*allow-log-levels").expect("valid regex"); // allow-unwrap
    let mut locations = Vec::new();
    for entry in crate::walk::propagate_walk_errors(
        workspace_root,
        WalkDir::new(workspace_root).follow_links(false).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        if is_test_file(path) {
            continue;
        }
        if !path
            .components()
            .any(|c| c == Component::Normal("src".as_ref()))
        {
            continue;
        }
        // Skip target/, nested .worktrees/, and scripts/ subdirectories.
        // Use strip_prefix so we don't skip files when the workspace root itself
        // lives inside a worktree (CI branches, parallel worktrees).
        let rel = path.strip_prefix(workspace_root).unwrap_or(path);
        if rel.components().any(|c| {
            c == Component::Normal("target".as_ref())
                || c == Component::Normal(".worktrees".as_ref())
                || c == Component::Normal("scripts".as_ref())
        }) {
            continue;
        }
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        let file_rel = path
            .strip_prefix(workspace_root)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| path.to_string_lossy().to_string());
        for (idx, line) in content.lines().enumerate() {
            if escape_re.is_match(line) {
                locations.push((file_rel.clone(), idx + 1));
            }
        }
    }
    Ok(locations)
}

/// For each inline escape at (file, line), check the preceding 3 lines for:
///   1. A TODO(ADR-0012-...) marker.
///   2. A bd id reference.
///      Returns a Violation per escape missing either.
fn validate_inline_escape_markers(
    workspace_root: &Path,
    locations: &[(String, usize)],
) -> Vec<Violation> {
    let todo_re = regex::Regex::new(TODO_MARKER_REGEX).expect("valid todo regex"); // allow-unwrap
    let bd_re = regex::Regex::new(BD_ID_REGEX).expect("valid bd id regex"); // allow-unwrap

    let mut violations = Vec::new();
    for (file_rel, line_no) in locations {
        let path = workspace_root.join(file_rel);
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let lines: Vec<&str> = content.lines().collect();
        let idx = line_no.saturating_sub(1);
        let window_start = idx.saturating_sub(3);
        let window_end = idx.min(lines.len().saturating_sub(1));
        let window: String = lines[window_start..=window_end].join("\n");
        if !todo_re.is_match(&window) {
            let line_text = lines.get(idx).copied().unwrap_or("");
            violations.push(Violation {
                file: file_rel.clone(),
                line: *line_no,
                snippet: format!(
                    "{}  (inline // allow-log-levels requires TODO(ADR-0012-<flavor>) marker within 3 lines — see ADR-0012 Task 6B)",
                    line_text.trim()
                ),
            });
            continue;
        }
        if !bd_re.is_match(&window) {
            let line_text = lines.get(idx).copied().unwrap_or("");
            violations.push(Violation {
                file: file_rel.clone(),
                line: *line_no,
                snippet: format!(
                    "{}  (TODO marker must reference a live bd id: 'bd <id>' — see ADR-0012 Task 6B)",
                    line_text.trim()
                ),
            });
        }
    }
    violations
}

/// Structural ADR-0012 exclusions, symbol-bound (NOT file-bound): (file path
/// fragment, `impl ... for Type` header). User-output mechanisms, NOT
/// framework telemetry:
/// - camel-log LogProducer. Per oracle ruling ses_16262b201ffeCmO67e3T6qa73b.
/// - camel-processor `log` step (LogProcessor, DynamicLog): the route selects
///   the level, so `level: error` must emit ERROR (bd rc-kuxdm).
const STRUCTURAL_EXCLUSIONS: &[(&str, &str)] = &[
    (
        "camel-log/src/lib.rs",
        "impl Service<Exchange> for LogProducer",
    ),
    (
        "camel-processor/src/log.rs",
        "impl Service<Exchange> for LogProcessor",
    ),
    (
        "camel-processor/src/log.rs",
        "impl Service<Exchange> for DynamicLog",
    ),
];

/// Check if an error! site is structurally excluded from ADR-0012 lint: the
/// line must fall inside one of the `STRUCTURAL_EXCLUSIONS` impl blocks.
fn is_structurally_excluded(file_rel: &str, lines: &[&str], line_idx: usize) -> bool {
    use scan_state::{Brace, ScanState, scan_line};
    for (file_suffix, impl_marker) in STRUCTURAL_EXCLUSIONS {
        if !file_rel.contains(file_suffix) {
            continue;
        }
        let Some(start) = lines.iter().position(|l| l.contains(impl_marker)) else {
            continue;
        };
        // Literal/comment-aware brace counting (rc-xkx42): a '}' inside
        // a string/char literal or comment in the impl body must not
        // truncate the exclusion window early.
        let mut state = ScanState::Normal;
        let mut depth: i32 = 0;
        let mut seen_open = false;
        for (i, line) in lines.iter().enumerate().skip(start) {
            scan_line(line.trim(), &mut state, &mut |brace| match brace {
                Brace::Open => {
                    depth += 1;
                    seen_open = true;
                }
                Brace::Close => depth -= 1,
            });
            if seen_open && depth <= 0 {
                if line_idx >= start && line_idx <= i {
                    return true;
                }
                break;
            }
        }
    }
    false
}

pub fn lint_log_levels(workspace_root: &Path) -> Result<Vec<Violation>, String> {
    use regex::Regex;
    use std::path::Component;
    use walkdir::WalkDir;

    let error_re = Regex::new(r"\berror!\s*\(").expect("valid regex"); // allow-unwrap

    let allowlist_path = workspace_root
        .join("scripts")
        .join("xtask")
        .join("allowlist-log-levels.txt");
    let allowlist: std::collections::HashSet<String> = std::fs::read_to_string(&allowlist_path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
        .map(|l| l.trim().to_string())
        .collect();

    let inline_locations = count_inline_escapes(workspace_root)?;
    // Marker validation is a regular violation (not a structural failure).
    let inline_marker_violations =
        validate_inline_escape_markers(workspace_root, &inline_locations);

    let mut violations = Vec::new();

    for entry in crate::walk::propagate_walk_errors(
        workspace_root,
        WalkDir::new(workspace_root).follow_links(false).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();

        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        if is_test_file(path) {
            continue;
        }
        if !path
            .components()
            .any(|c| c == Component::Normal("src".as_ref()))
        {
            continue;
        }
        // Skip target/ dirs and nested .worktrees/ subdirectories.
        // Use strip_prefix so we don't skip files when the workspace root itself
        // lives inside a worktree (CI branches, parallel worktrees).
        let rel = path.strip_prefix(workspace_root).unwrap_or(path);
        if rel.components().any(|c| {
            c == Component::Normal("target".as_ref())
                || c == Component::Normal(".worktrees".as_ref())
        }) {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;

        let file_rel = path
            .strip_prefix(workspace_root)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| path.to_string_lossy().to_string());

        let lines: Vec<&str> = content.lines().collect();
        // Literal/comment-aware test-scope tracking (rc-xkx42): the shared
        // TestScopeTracker replaces this lint's naive brace counting and its
        // attribute-blindness — `#[tokio::test]` and
        // `#[cfg(all/any(..., test, ...))]` conjunctions now open test
        // scope, matching lint_cancel_tokens.
        let mut tracker = scan_state::TestScopeTracker::new();

        for (line_idx, raw_line) in lines.iter().enumerate() {
            let trimmed = raw_line.trim();

            if tracker.line_in_test_scope(trimmed) {
                continue;
            }
            if tracker.in_normal_context() && trimmed.starts_with("//") {
                continue;
            }

            if error_re.is_match(raw_line) {
                let prev = lines.get(line_idx.wrapping_sub(1)).copied().unwrap_or("");
                let kind = parse_log_policy(prev);

                match kind {
                    None => {
                        if is_structurally_excluded(&file_rel, &lines, line_idx) {
                            // Structural exclusion (e.g. camel-log LogProducer).
                        } else if should_report(&lines, line_idx, raw_line, &file_rel, &allowlist) {
                            violations.push(Violation {
                                file: path.to_string_lossy().to_string(),
                                line: line_idx + 1,
                                snippet: format!(
                                    "{}  (missing // log-policy: annotation — see ADR-0012)",
                                    raw_line.trim()
                                ),
                            });
                        }
                    }
                    Some(LogPolicyKind::HandlerOwned) => {
                        if should_report(&lines, line_idx, raw_line, &file_rel, &allowlist) {
                            violations.push(Violation {
                                file: path.to_string_lossy().to_string(),
                                line: line_idx + 1,
                                snippet: format!(
                                    "{}  (handler-owned must be warn!/debug!, not error!)",
                                    raw_line.trim()
                                ),
                            });
                        }
                    }
                    Some(LogPolicyKind::Unknown(s)) => {
                        if should_report(&lines, line_idx, raw_line, &file_rel, &allowlist) {
                            violations.push(Violation {
                                file: path.to_string_lossy().to_string(),
                                line: line_idx + 1,
                                snippet: format!(
                                    "{}  (unknown log-policy '{}' — must be system-broken | outside-contract | handler-owned)",
                                    raw_line.trim(),
                                    s
                                ),
                            });
                        }
                    }
                    Some(LogPolicyKind::SystemBroken) => {
                        // No further requirement.
                    }
                    Some(LogPolicyKind::OutsideContract) => {
                        if !has_replacement_signal(&lines, line_idx) {
                            if should_report(&lines, line_idx, raw_line, &file_rel, &allowlist) {
                                violations.push(Violation {
                                    file: path.to_string_lossy().to_string(),
                                    line: line_idx + 1,
                                    snippet: format!(
                                        "{}  (outside-contract requires increment_errors OR force_unhealthy_for_route OR if !bridged {{}} guard — see ADR-0012)",
                                        raw_line.trim()
                                    ),
                                });
                            }
                        } else {
                            // Validate labels on any increment_errors call in
                            // the same function — only when triggered by an
                            // outside-contract annotation. Labels elsewhere
                            // (e.g. legacy test helpers) are not validated.
                            if let Some(mut lv) = check_labels_in_function(&lines, line_idx) {
                                lv.file = path.to_string_lossy().to_string();
                                if should_report(&lines, line_idx, raw_line, &file_rel, &allowlist)
                                {
                                    violations.push(lv);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    violations.extend(inline_marker_violations);
    Ok(violations)
}

/// A secret leakage violation.
#[derive(Debug, PartialEq)]
pub struct SecretViolation {
    pub file: String,
    pub line: usize,
    pub snippet: String,
    pub rule: String,
}

/// Patterns that indicate potential secret leakage.
/// Each entry: (regex pattern, human-readable rule name).
///
/// Key design choices:
/// - `(?i)` case-insensitive matching.
/// - `[^;]{0,300}?` instead of `.*` to (a) match across newlines (`;` terminates
///   a macro call in practice), and (b) limit backtracking.
/// - Three categories: format macros, tracing structured fields (name = value),
///   and tracing shorthand fields (%field, ?field).
const SECRET_PATTERNS: &[(&str, &str)] = &[
    // format!/write!/println!/eprintln! with a sensitive field name — multiline-aware
    (
        r"(?i)(format|println|eprintln|print|writeln|write)!\s*\([^;]{0,300}?\b(password|secret|token|credential|api_key|auth_token|access_token|refresh_token|client_secret|private_key|bearer_token)\b",
        "sensitive field name in format macro",
    ),
    // tracing macros with sensitive structured field (name = value) — multiline-aware
    (
        r"(?i)(warn|error|info|debug|trace)!\s*\([^;]{0,300}?\b(password|secret|token|credential|api_key|auth_token|access_token|refresh_token|client_secret|private_key|bearer_token)\s*[=%?]",
        "sensitive structured field in tracing macro",
    ),
    // tracing shorthand fields: info!(%auth_token), info!(?password), info!(token)
    (
        r"(?i)(warn|error|info|debug|trace)!\s*\([^;]{0,300}?[%?]\s*(password|secret|token|credential|api_key|auth_token|access_token|refresh_token|client_secret|private_key|bearer_token)\b",
        "sensitive shorthand field in tracing macro",
    ),
    // tracing bare fields: info!(password, ...) or warn!(token, ...)
    // Overlap with patterns 2-3 is resolved by deduplication in the scanner.
    (
        r"(?i)(warn|error|info|debug|trace)!\s*\([^;]{0,300}?\b(password|secret|token|credential|api_key|auth_token|access_token|refresh_token|client_secret|private_key|bearer_token)\s*,",
        "sensitive bare field in tracing macro",
    ),
];

/// Scan all workspace `src/**/*.rs` files for potential secret leakage patterns.
///
/// Detection is bounded to the true extent of each macro invocation: the file
/// is parsed with `syn`, every macro's argument span is collected, and the
/// keyword forms of [`SECRET_PATTERNS`] run inside those spans. This keeps the
/// multiline awareness of the original whole-file regex while eliminating its
/// cross-item false positives: the `[^;]{0,300}?` window used `;` as a
/// practical terminator, which fails for macros in expression-tail position
/// (no semicolon), letting the window leak into adjacent items' doc comments
/// (rc-58aq).
///
/// A whole-file regex pass still runs as a safety net so true positives in
/// constructs the visitor cannot see (e.g. `macro_rules!` bodies) are not
/// lost: a raw match is accepted only when its keyword position falls inside
/// a collected macro span. Files that fail to parse fall back entirely to
/// the raw regex (behaviour unchanged for them).
/// Sensitive value identifiers for [`lint_log_redaction`]: a tracing/log
/// macro field, shorthand (`?ident`/`%ident`), bare argument, or inline
/// `{ident}` message capture named one of these must pass through a
/// `redact*` helper (e.g. `camel_api::redact::redact_url`,
/// `redact_url_for_diagnostics`, `to_redacted_string`) before it reaches a
/// log sink (audit 2026-08-31 R2 / rc-sn7i5). Credential keywords
/// (password/token/...) stay owned by `lint-secrets`. Matching is
/// exact-identifier and leaf-or-standalone: object position
/// (`config.topic`) is not a hit unless the chain terminates in a
/// value-exposing method call (see
/// [`LOG_REDACTION_VALUE_EXPOSING_METHODS`]); field name, shorthand,
/// standalone value, member leaf, and `{ident}` capture are. The
/// rc-redactstrict change extended the original url/uri-config set with
/// the network-locator names `endpoint`, `address`, `host`, and
/// `remote`.
const LOG_REDACTION_SENSITIVE: &[&str] = &[
    "url",
    "uri",
    "base_url",
    "db_url",
    "jdbc_url",
    "broker_url",
    "connection_string",
    "dsn",
    "config",
    "endpoint",
    "address",
    "host",
    "remote",
];

/// Log/tracing macros whose spans [`lint_log_redaction`] checks.
const LOG_REDACTION_MACROS: &[&str] = &["error", "warn", "info", "debug", "trace", "event"];

/// Message-capture pattern for [`lint_log_redaction`]: `{url}`-style
/// captures inside a log message literal. Capture group 1 is the optional
/// format-sign prefix (`[?#!]?`), group 2 the captured identifier name —
/// the binding key resolved against the macro's argument segments.
const LOG_REDACTION_CAPTURE_PATTERN: &str = r"\{\s*([?#!]?)((?:url|uri|base_url|db_url|jdbc_url|broker_url|connection_string|dsn|config|endpoint|address|host|remote))(?::[^}]*)?\}";

/// Methods whose call on an object-position sensitive identifier returns
/// or exposes the value itself — identity-preserving: a copy, a view, a
/// handle, or a direct conversion, never a transformation or an
/// aggregate. A chain of `.`-linked exposing calls ending the argument
/// segment (`self.url.clone()`, `url.as_str().to_string()`) flows the
/// sensitive value to the sink, so the lint treats it as a hit
/// (bd rc-cgen3 / mission 141). Bounded by design: value-transforming
/// methods (`to_lowercase`, `replace`) and non-exposing queries (`len`,
/// `is_empty`) are not in the set, and a chain containing such a link
/// (`url.as_str().len()`) is not a hit — the logged value there is a
/// derived aggregate, not the sensitive value.
const LOG_REDACTION_VALUE_EXPOSING_METHODS: &[&str] = &[
    "clone",      // owned duplicate of the value
    "to_owned",   // owned duplicate (str/Cow semantics)
    "into_owned", // owned duplicate (Cow::into_owned)
    "to_string",  // full Display rendering of the value
    "as_str",     // &str content view
    "as_bytes",   // byte-content view
    "to_vec",     // owned byte-content copy
    "as_ref",     // reference/handle to the value (AsRef)
    "borrow",     // reference/handle to the value (Borrow)
    "deref",      // explicit Deref view
    "into",       // conversion carrying the value into another type
];

/// Scan all workspace `src/**/*.rs` files for tracing/log calls that embed
/// a sensitive identifier value — the url/uri/config set plus the
/// network-locator names `endpoint`, `address`, `host`, `remote` — without
/// routing it through a `redact*` helper
/// (audit 2026-08-31 R2 / rc-sn7i5; complements `lint-secrets` and
/// `lint-log-levels`).
///
/// Detection is span-bounded like `lint-secrets`: the file is parsed with
/// `syn`, every macro's argument span collected, and each top-level
/// comma-separated argument of a log macro tokenized. An argument is a
/// violation when it references a sensitive identifier (as field name,
/// shorthand, bare value, member access, or `{ident}` capture inside a
/// message literal) and is not redeemed. Redemption is call-shape and
/// span-local: the segment must invoke a redact-named helper with a
/// parenthesized argument list (free fn, path-qualified fn, or method
/// call). Message-literal captures are redeemed only by their own binding
/// segment (`url = <expr>` with a redact call); implicit captures (no
/// binding segment) are unredeemable. A pre-redacted local bound outside
/// the macro must be wrapped at the call site (`%redact_url(&u)`) or
/// logged via an escape hatch.
///
/// Escape hatches: append `// allow-log-redaction` to the line (for a
/// multi-line invocation the marker goes on the macro's first-argument
/// line — the same line the lint reports in violations and the allowlist
/// key uses), or list `<relative path>:<line>` in
/// `scripts/xtask/allowlist-log-redaction.txt`. `scripts/xtask/` itself is
/// skipped (the lint would self-flag on its own patterns and fixtures).
/// Known blind spots (out of scope by design): `span!`/`*_span!` field
/// sets, aliased macro imports (`use tracing::warn as w;`), and
/// non-tracing sinks (`println!`/`format!` into errors — the latter is
/// covered per-site by hand, see rc-a67at). Also documented, not
/// detected: sensitive idents in object position of value-TRANSFORMING
/// method chains (`url.to_lowercase()`); exposure chains BROKEN by a
/// non-exposing link (`url.as_str().len()` — the logged value is a
/// derived aggregate); turbofish call forms
/// (`url.into::<String>()` — the `::Ty` tokens sit between method and
/// group); exposure chains continued by further segment tokens
/// (binary-operator continuation, e.g. `self.url.clone() + "/health"`);
/// values nested in parenthesized groups; `{ident}` captures
/// nested in `format!` args; dotted captures (`{conn.url}`); and
/// redemption breadth — any redact-named call (e.g. `should_redact(x)`)
/// redeems its segment (see bd rc-cgen3). DETECTED (bd rc-cgen3 /
/// mission 141): a sensitive ident in object position of a TERMINAL
/// value-exposing call CHAIN — every `.`-link an exposing method call
/// and the final group ending the segment (`self.url.clone()`,
/// `url.as_str().to_string()`) — IS a violation: the chain returns the
/// value itself, so it flows to the sink (see
/// [`LOG_REDACTION_VALUE_EXPOSING_METHODS`]).
pub fn lint_log_redaction(workspace_root: &Path) -> Result<Vec<Violation>, String> {
    use regex::Regex;
    use std::path::Component;
    use walkdir::WalkDir;

    let capture_re = Regex::new(LOG_REDACTION_CAPTURE_PATTERN).expect("valid regex"); // allow-unwrap

    let allowlist_path = workspace_root
        .join("scripts")
        .join("xtask")
        .join("allowlist-log-redaction.txt");
    let allowlist: std::collections::HashSet<String> = std::fs::read_to_string(&allowlist_path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
        .map(|l| l.trim().to_string())
        .collect();

    let mut violations = Vec::new();
    for entry in crate::walk::propagate_walk_errors(
        workspace_root,
        WalkDir::new(workspace_root).follow_links(false).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        if is_test_file(path) {
            continue;
        }
        if !path
            .components()
            .any(|c| c == Component::Normal("src".as_ref()))
        {
            continue;
        }
        let rel = path.strip_prefix(workspace_root).unwrap_or(path);
        if rel.components().any(|c| {
            c == Component::Normal("target".as_ref())
                || c == Component::Normal(".worktrees".as_ref())
                || c == Component::Normal("xtask".as_ref())
        }) {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        let file_rel = rel.to_string_lossy().to_string();

        let parsed = match syn::parse_file(&content) {
            Ok(f) => f,
            // Unparseable files are outside this lint's contract; other
            // gates (clippy, build) own parse failures.
            Err(_) => continue,
        };
        let mut collector = MacroSpanCollector::new(&content);
        syn::visit::visit_file(&mut collector, &parsed);

        for (name, start, end) in collector.finish() {
            if !LOG_REDACTION_MACROS.contains(&name.as_str()) {
                continue;
            }
            let span = &content[start..end];
            if let Some(reason) = redaction_violation_reason(span, &capture_re) {
                let line = content[..start].matches('\n').count() + 1;
                let key = format!("{file_rel}:{line}");
                if allowlist.contains(&key) {
                    continue;
                }
                let line_text = content.lines().nth(line - 1).unwrap_or("");
                if line_text.contains("// allow-log-redaction") {
                    continue;
                }
                violations.push(Violation {
                    file: file_rel.clone(),
                    line,
                    snippet: format!("{}  ({reason})", span.split('\n').next().unwrap_or(span)),
                });
            }
        }
    }
    Ok(violations)
}

/// Inspect one log-macro token span; return the violation reason or `None`.
///
/// Redemption is **call-shape and span-local**: an argument segment is
/// redeemed only when it contains a redact-named identifier immediately
/// followed by its parenthesized argument group — a free function
/// (`redact_url(&u)`), path-qualified function
/// (`camel_api::redact::redact_url(&u)`), or method call
/// (`u.to_redacted_string()`). A bare identifier merely named like a
/// helper (`%redacted_url`), a function-pointer reference
/// (`map(redact_url)`), a call in a different argument segment, or a
/// pre-redacted local bound outside the macro are NOT redemption.
///
/// Message captures (`"... {url} ..."`) are redeemed only by the argument
/// segment that binds the captured identifier (`url = <expr>`) itself
/// satisfying the call-shape predicate; each capture resolves against its
/// own binding independently. A sensitive capture with no binding segment
/// (implicit capture of a local) is unredeemable. To log an already
/// redacted local, wrap at the call site (`%redact_url(&u)`) or use one of
/// the escape hatches.
fn redaction_violation_reason(span: &str, capture_re: &regex::Regex) -> Option<&'static str> {
    let tokens: Vec<proc_macro2::TokenTree> = match span.parse::<proc_macro2::TokenStream>() {
        Ok(ts) => ts.into_iter().collect(),
        // `event!(Level::DEBUG, ...)`-style spans still tokenize; a
        // failure here means something exotic — skip rather than
        // false-positive.
        Err(_) => return None,
    };
    if tokens.is_empty() {
        return None;
    }

    // Split into top-level comma-separated arguments (nested Groups keep
    // their commas internal — they are single TokenTrees).
    let mut segments: Vec<Vec<&proc_macro2::TokenTree>> = vec![Vec::new()];
    for t in &tokens {
        match t {
            proc_macro2::TokenTree::Punct(p) if p.as_char() == ',' => {
                segments.push(Vec::new());
            }
            other => segments.last_mut().expect("non-empty").push(other), // allow-unwrap
        }
    }

    for seg in &segments {
        let seg_has_redact_call = has_redact_call(seg);

        // 1. Identifier references, leaf-or-standalone only:
        //    - field name (`url = ...`), shorthand (`?config`/`%url`),
        //      bare value (`debug!("{}", url)`) — standalone;
        //    - member chains ENDING in a sensitive name (`config.uri`,
        //      `self.base_url`) — leaf.
        //    Object position (`config.topic`, `producer.config.operation`)
        //    is NOT a hit: the sensitive object merely qualifies a benign
        //    leaf, and flagging it would fire on every config-sourced
        //    number/name in the tree. EXCEPTION (bd rc-cgen3): a
        //    TERMINAL value-exposing call CHAIN (`self.url.clone()`,
        //    `url.as_str().to_string()`) returns the sensitive value
        //    itself — every `.`-link is an exposing method call and the
        //    final group ends the segment — so the value flows to the
        //    sink and it IS a hit. A non-exposing link
        //    (`url.as_str().len()`) breaks the chain: the logged value
        //    is a derived aggregate, not the value.
        let is_punct_dot = |t: Option<&&proc_macro2::TokenTree>| matches!(t, Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == '.');
        let mut sensitive_use = false;
        for (idx, t) in seg.iter().enumerate() {
            if let proc_macro2::TokenTree::Ident(i) = t
                && LOG_REDACTION_SENSITIVE.contains(&i.to_string().as_str())
            {
                let object_position = is_punct_dot(seg.get(idx + 1));
                let terminal_exposing_chain = object_position && {
                    let mut j = idx + 1;
                    loop {
                        if !is_punct_dot(seg.get(j)) {
                            break false;
                        }
                        let exposing = matches!(
                            seg.get(j + 1),
                            Some(proc_macro2::TokenTree::Ident(m))
                                if LOG_REDACTION_VALUE_EXPOSING_METHODS
                                    .contains(&m.to_string().as_str())
                        );
                        if !exposing {
                            break false;
                        }
                        match seg.get(j + 2) {
                            Some(proc_macro2::TokenTree::Group(g))
                                if g.delimiter() == proc_macro2::Delimiter::Parenthesis => {}
                            _ => break false,
                        }
                        j += 3;
                        if j == seg.len() {
                            break true;
                        }
                    }
                };
                if !object_position || terminal_exposing_chain {
                    sensitive_use = true;
                    break;
                }
            }
        }
        if sensitive_use && !seg_has_redact_call {
            return Some(
                "sensitive url/uri/config value not wrapped in a redact_* helper — see ADR-0076",
            );
        }

        // 2. Inline message captures (`"... {url} ..."`): redeemed only by
        //    the argument segment binding the captured identifier
        //    (`url = <expr>`) itself satisfying the call-shape predicate;
        //    each capture resolves independently. Implicit captures (no
        //    binding segment) are unredeemable.
        for t in seg {
            if let proc_macro2::TokenTree::Literal(l) = t
                && let Ok(s) = unquote_string_literal(&l.to_string())
            {
                for cap in capture_re.captures_iter(&s) {
                    let Some(bound) = cap.get(2).map(|m| m.as_str()) else {
                        continue;
                    };
                    let redeemed = segments.iter().any(|binding| {
                        matches!(
                            (binding.first(), binding.get(1)),
                            (
                                Some(proc_macro2::TokenTree::Ident(i)),
                                Some(proc_macro2::TokenTree::Punct(p))
                            ) if *i == *bound && p.as_char() == '='
                        ) && has_redact_call(binding)
                    });
                    if !redeemed {
                        return Some(
                            "message captures a url/uri/config value not wrapped in a redact_* helper — see ADR-0076",
                        );
                    }
                }
            }
        }
    }
    None
}

/// True when the segment contains a redact-named identifier immediately
/// followed by a parenthesized argument group (call shape: free fn,
/// path-qualified fn, or method call). A bare redact-named identifier or
/// one passed as a value inside a group (`map(redact_url)`) does not
/// match — nested tokens are invisible to the top-level segment scan.
fn has_redact_call(seg: &[&proc_macro2::TokenTree]) -> bool {
    seg.iter().enumerate().any(|(idx, t)| {
        let proc_macro2::TokenTree::Ident(i) = t else {
            return false;
        };
        if !i.to_string().to_lowercase().contains("redact") {
            return false;
        }
        matches!(
            seg.get(idx + 1),
            Some(proc_macro2::TokenTree::Group(g))
                if g.delimiter() == proc_macro2::Delimiter::Parenthesis
        )
    })
}

/// Strip the surrounding quotes (and `r#`/raw prefixes) from a literal's
/// token rendering; best-effort for the capture scan.
fn unquote_string_literal(tok: &str) -> Result<String, ()> {
    let s = tok.trim();
    let s = s.strip_prefix('r').unwrap_or(s);
    let s = s.strip_prefix('#').unwrap_or(s);
    let s = s.strip_prefix('"').ok_or(())?;
    let s = s.strip_suffix('"').ok_or(())?;
    Ok(s.to_string())
}

pub fn lint_secrets(workspace_root: &Path) -> Result<Vec<SecretViolation>, String> {
    use regex::Regex;
    use std::path::Component;
    use walkdir::WalkDir;

    let compiled: Vec<(Regex, &str)> = SECRET_PATTERNS
        .iter()
        .map(|(pat, rule)| {
            Regex::new(pat)
                .map(|re| (re, *rule))
                .map_err(|e| format!("Invalid secret pattern '{pat}': {e}")) // allow-secret
        })
        .collect::<Result<Vec<_>, _>>()?;

    // Keyword forms applied INSIDE a macro's argument span. The bodies are
    // byte-identical to SECRET_PATTERNS minus the macro-name prefix and the
    // [^;]{0,300}? window, so detection semantics inside a macro are
    // unchanged from the original scanner.
    let format_kw = Regex::new(
        r"(?i)\b(password|secret|token|credential|api_key|auth_token|access_token|refresh_token|client_secret|private_key|bearer_token)\b",
    )
    .map_err(|e| format!("Invalid secret keyword pattern: {e}"))?; // allow-secret
    let tracing_kw_value = Regex::new(
        r"(?i)\b(password|secret|token|credential|api_key|auth_token|access_token|refresh_token|client_secret|private_key|bearer_token)\s*[=%?]",
    )
    .map_err(|e| format!("Invalid secret keyword pattern: {e}"))?; // allow-secret
    let tracing_kw_shorthand = Regex::new(
        r"(?i)[%?]\s*(password|secret|token|credential|api_key|auth_token|access_token|refresh_token|client_secret|private_key|bearer_token)\b",
    )
    .map_err(|e| format!("Invalid secret keyword pattern: {e}"))?; // allow-secret
    let tracing_kw_bare = Regex::new(
        r"(?i)\b(password|secret|token|credential|api_key|auth_token|access_token|refresh_token|client_secret|private_key|bearer_token)\s*,",
    )
    .map_err(|e| format!("Invalid secret keyword pattern: {e}"))?; // allow-secret

    const FORMAT_MACROS: &[&str] = &["format", "println", "eprintln", "print", "writeln", "write"];
    const TRACING_MACROS: &[&str] = &["warn", "error", "info", "debug", "trace"];

    let mut violations = Vec::new();

    for entry in crate::walk::propagate_walk_errors(
        workspace_root,
        WalkDir::new(workspace_root).follow_links(false).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();

        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        // Only scan files under a src/ directory (portable)
        if !path
            .components()
            .any(|c| c == Component::Normal("src".as_ref()))
        {
            continue;
        }
        // Use strip_prefix so we don't skip files when the workspace root
        // itself lives inside a worktree (see is_nested_worktree): an
        // absolute-path check would vacuously skip the whole scan set.
        let rel = path.strip_prefix(workspace_root).unwrap_or(path);
        if rel.components().any(|c| {
            c == Component::Normal("target".as_ref())
                || c == Component::Normal(".worktrees".as_ref())
        }) {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;

        // Build a table of line-start byte offsets for O(log n) line lookup.
        let line_starts: Vec<usize> = std::iter::once(0)
            .chain(content.match_indices('\n').map(|(i, _)| i + 1))
            .collect();

        // Maps a byte offset to a 1-based line number.
        let byte_to_line =
            |offset: usize| -> usize { line_starts.partition_point(|&s| s <= offset) };

        // Shared escape-hatch + violation push for a match at `keyword_byte`.
        // `anchor_line` is the 1-based line of the macro invocation start (or
        // of the raw-regex match start on the fallback paths). The
        // `// allow-secret` hatch may sit anywhere from two lines above the
        // macro start down to the keyword's own line: cargo fmt reflows
        // trailing comments, multiline macros push the keyword several lines
        // below the invocation, and statement-leading comments (a chain's
        // `.get(` line) sit above the macro start itself.
        let mut push_violation = |keyword_byte: usize, rule: &str, anchor_line: usize| {
            let line_num = byte_to_line(keyword_byte);
            let line_start = line_starts[line_num - 1];
            let line_end = content[line_start..]
                .find('\n')
                .map(|i| line_start + i)
                .unwrap_or(content.len());
            let first_line = &content[line_start..line_end];

            let window_start_line = anchor_line.saturating_sub(2).max(1);
            let window_start = line_starts[window_start_line - 1];
            let window = &content[window_start..line_end];
            let suppressed = window.contains("// allow-secret");

            // Skip comment-only lines and suppressed matches.
            if !first_line.trim().starts_with("//") && !suppressed {
                violations.push(SecretViolation {
                    file: path.to_string_lossy().to_string(),
                    line: line_num,
                    snippet: first_line.to_string(),
                    rule: rule.to_string(),
                });
            }
        };

        let syntax = syn::parse_file(&content);
        match syntax {
            Ok(file) => {
                // Collect (macro name, byte extent of its argument tokens)
                // for EVERY macro invocation, any name.
                let mut collector = MacroSpanCollector::new(&content);
                syn::visit::visit_file(&mut collector, &file);
                let spans = collector.finish();

                // Primary detection: keyword forms inside family macros'
                // argument spans. Anchor = the macro invocation's start
                // line, for the escape-hatch window.
                for (name, start, end) in &spans {
                    let is_format = FORMAT_MACROS.contains(&name.as_str());
                    let is_tracing = TRACING_MACROS.contains(&name.as_str());
                    if !is_format && !is_tracing {
                        continue;
                    }
                    let Some(slice) = content.get(*start..*end) else {
                        continue;
                    };
                    let anchor = byte_to_line(*start);
                    if is_format && let Some(m) = format_kw.find(slice) {
                        push_violation(
                            start + m.start(),
                            "sensitive field name in format macro",
                            anchor,
                        );
                    } else if is_tracing {
                        if let Some(m) = tracing_kw_value.find(slice) {
                            push_violation(
                                start + m.start(),
                                "sensitive structured field in tracing macro",
                                anchor,
                            );
                        } else if let Some(m) = tracing_kw_shorthand.find(slice) {
                            push_violation(
                                start + m.start(),
                                "sensitive shorthand field in tracing macro",
                                anchor,
                            );
                        } else if let Some(m) = tracing_kw_bare.find(slice) {
                            push_violation(
                                start + m.start(),
                                "sensitive bare field in tracing macro",
                                anchor,
                            );
                        }
                    }
                }

                // Safety net for constructs the visitor does not enter
                // (macro_rules! bodies, cfg'd-out code): accept a raw-regex
                // match only when its keyword END lies inside a collected
                // macro span that is NOT a family macro (family macros are
                // handled — with better bounds — above, so this branch
                // would only duplicate them).
                for (re, rule) in &compiled {
                    let mut search_from = 0;
                    while let Some(m) = re.find_at(&content, search_from) {
                        let inside_non_family = spans.iter().any(|(name, s, e)| {
                            !FORMAT_MACROS.contains(&name.as_str())
                                && !TRACING_MACROS.contains(&name.as_str())
                                && m.end() > *s
                                && m.end() <= *e
                        });
                        if inside_non_family {
                            push_violation(m.start(), rule, byte_to_line(m.start()));
                        }
                        search_from = m.end().max(m.start() + 1);
                    }
                }
            }
            Err(_) => {
                // Unparseable file: raw whole-file regex, behaviour
                // unchanged (the conservative direction for a secrets
                // scanner).
                for (re, rule) in &compiled {
                    let mut search_from = 0;
                    while let Some(m) = re.find_at(&content, search_from) {
                        push_violation(m.start(), rule, byte_to_line(m.start()));
                        search_from = m.end().max(m.start() + 1);
                    }
                }
            }
        }
    }

    // Deduplicate violations by (file, line) — multiple patterns may match the
    // same line (e.g. structured field + bare field). Keep the first match.
    let mut seen = std::collections::HashSet::new();
    violations.retain(|v| seen.insert((v.file.clone(), v.line)));

    // Layer 2: credential-derive lint (ADR-0051). Walks `crates/**/src/**/*.rs`,
    // parses with `syn`, and flags structs/enums that violate the
    // classification/derive contract (e.g. manual-redaction + Debug).
    // Parse failures hard-fail: the caller exits non-zero on Err.
    violations.extend(lint_credential_derives(workspace_root)?);

    Ok(violations)
}

/// Collects the byte extent of every macro invocation's argument tokens
/// (`name!(...)` → the `...`), via `syn::visit`. With the `span-locations`
/// feature, proc-macro2 fallback spans carry 1-based line / char-based
/// column positions that are mapped to byte offsets against the file text.
struct MacroSpanCollector<'a> {
    content: &'a str,
    line_starts: Vec<usize>,
    spans: Vec<(String, usize, usize)>,
}

impl<'a> MacroSpanCollector<'a> {
    fn new(content: &'a str) -> Self {
        let line_starts: Vec<usize> = std::iter::once(0)
            .chain(content.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Self {
            content,
            line_starts,
            spans: Vec::new(),
        }
    }

    fn finish(self) -> Vec<(String, usize, usize)> {
        self.spans
    }
}

impl syn::visit::Visit<'_> for MacroSpanCollector<'_> {
    fn visit_macro(&mut self, mac: &syn::Macro) {
        let tokens: Vec<proc_macro2::TokenTree> = mac.tokens.clone().into_iter().collect();
        if let (Some(first), Some(last)) = (tokens.first(), tokens.last()) {
            let start = line_col_to_byte(self.content, &self.line_starts, first.span().start());
            let end = line_col_to_byte(self.content, &self.line_starts, last.span().end());
            let name = mac
                .path
                .segments
                .last()
                .map(|s| s.ident.to_string())
                .unwrap_or_default();
            if end > start {
                self.spans.push((name, start, end));
            }
        }
        // Recurse so nested macros inside the argument tokens are collected.
        syn::visit::visit_macro(self, mac);
    }
}

/// Convert a proc-macro2 `LineColumn` (1-based line, char-based column) to a
/// byte offset in `content`, using the precomputed `line_starts` table.
/// Clamps to the end of the referenced line.
fn line_col_to_byte(content: &str, line_starts: &[usize], lc: proc_macro2::LineColumn) -> usize {
    let line_idx = lc.line.saturating_sub(1);
    if line_idx >= line_starts.len() {
        return content.len();
    }
    let start = line_starts[line_idx];
    let line_end = content[start..]
        .find('\n')
        .map_or(content.len(), |i| start + i);
    for (char_count, (i, _ch)) in content[start..line_end].char_indices().enumerate() {
        if char_count >= lc.column {
            return start + i;
        }
    }
    line_end
}

/// ADR-0051 credential-boundary classification for a struct or enum.
///
/// Declared via a rustdoc marker:
///
/// ```text
/// /// ADR-0051 credential boundary: <classification>
/// ```
///
/// where `<classification>` is one of the closed-vocabulary values below.
/// See `openspec/specs/credential-lint/spec.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Classification {
    /// Secret-bearing type. `Debug` and `Serialize` must be hand-written to
    /// redact; deriving either is forbidden.
    ManualRedaction,
    /// Type whose derived `Debug` already redacts (e.g. a newtype wrapper).
    /// `Debug` is safe; `Serialize` is forbidden.
    RedactingWrapper,
    /// Wire/protocol data-transfer object. `Serialize` is safe; `Debug` is
    /// forbidden.
    ProtocolDto,
}

impl Classification {
    fn from_keyword(kw: &str) -> Option<Classification> {
        match kw {
            "manual-redaction" => Some(Classification::ManualRedaction),
            "redacting-wrapper" => Some(Classification::RedactingWrapper),
            "protocol-dto" => Some(Classification::ProtocolDto),
            _ => None,
        }
    }
}

/// Prefix used by every credential-derive violation rule so they group cleanly
/// in reports and are easy to assert on.
const CREDENTIAL_RULE_PREFIX: &str = "credential-derive:";

/// The rustdoc marker that declares a credential-boundary classification.
const CREDENTIAL_BOUNDARY_MARKER: &str = "ADR-0051 credential boundary:";

/// Read the string literal from a `#[doc = "..."]` name-value meta, if any.
fn doc_literal(expr: &syn::Expr) -> Option<String> {
    if let syn::Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Str(s),
        ..
    }) = expr
    {
        Some(s.value())
    } else {
        None
    }
}

/// Scan a type's doc-comment attributes for the `ADR-0051 credential boundary:`
/// marker and return the declared classification.
///
/// - `Ok(None)`: no marker present (classification is opt-in).
/// - `Ok(Some(cls))`: a single, well-formed, closed-vocabulary value.
/// - `Err(msg)`: missing value (malformed), an unknown value, or conflicting
///   duplicate markers. The caller reports `msg` as a violation.
fn parse_classification(attrs: &[syn::Attribute]) -> Result<Option<Classification>, String> {
    let mut values: Vec<String> = Vec::new();
    for attr in attrs {
        if !attr.path().is_ident("doc") {
            continue;
        }
        let syn::Meta::NameValue(nv) = &attr.meta else {
            continue;
        };
        let Some(doc) = doc_literal(&nv.value) else {
            continue;
        };
        if let Some(rest) = doc.split(CREDENTIAL_BOUNDARY_MARKER).nth(1) {
            // The classification keyword runs to the end of the marker's line
            // (block doc-comments may place trailing prose on later lines).
            let value = rest.lines().next().unwrap_or("").trim();
            values.push(value.to_string());
        }
    }

    if values.is_empty() {
        return Ok(None);
    }

    // Any marker with no value after the colon is malformed.
    if values.iter().any(String::is_empty) {
        return Err("malformed classification (missing value)".to_string());
    }

    // Conflicting duplicates: more than one distinct value across markers.
    let mut distinct: Vec<&String> = Vec::new();
    for v in &values {
        if !distinct.contains(&v) {
            distinct.push(v);
        }
    }
    if distinct.len() > 1 {
        return Err("conflicting duplicate classifications".to_string());
    }

    let value = distinct[0].as_str();
    match Classification::from_keyword(value) {
        Some(cls) => Ok(Some(cls)),
        None => Err(format!("unknown classification '{value}'")),
    }
}

/// True when `ty` is (or ends in) a `Zeroizing` path segment, matching both
/// `Zeroizing<T>` and `zeroize::Zeroizing<T>`.
fn type_is_zeroizing(ty: &syn::Type) -> bool {
    matches!(
        ty,
        syn::Type::Path(tp)
            if tp.path.segments.iter().any(|seg| seg.ident == "Zeroizing")
    )
}

/// True when a struct or enum has at least one field whose type is `Zeroizing`.
fn has_zeroizing_field(item: &syn::Item) -> bool {
    match item {
        syn::Item::Struct(s) => s.fields.iter().any(|f| type_is_zeroizing(&f.ty)),
        syn::Item::Enum(e) => e
            .variants
            .iter()
            .any(|v| v.fields.iter().any(|f| type_is_zeroizing(&f.ty))),
        _ => false,
    }
}

/// Extract every trait name mentioned in `#[derive(...)]` attributes, across
/// single-line and multi-line derives. Uses the last path segment so qualified
/// forms like `#[derive(serde::Serialize)]` are detected, not just
/// `#[derive(Serialize)]`.
fn extract_derive_names(attrs: &[syn::Attribute]) -> Vec<String> {
    let mut names = Vec::new();
    for attr in attrs {
        // Skip non-derive attributes so e.g. `#[serde(rename = "x")]` does
        // not pollute the derive list with `rename`.
        if !attr.path().is_ident("derive") {
            continue;
        }
        let _ = attr.parse_nested_meta(|meta| {
            if let Some(last) = meta.path.segments.last() {
                names.push(last.ident.to_string());
            }
            Ok(())
        });
    }
    names
}

/// True when `attrs` contains `#[cfg(test)]` (also `#[cfg(all(test, ...))]`).
fn has_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        let Ok(list) = attr.meta.require_list() else {
            return false;
        };
        let tokens = list.tokens.to_string();
        // Match the standalone identifier `test` (not e.g. `testing`).
        tokens == "test"
            || tokens
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|tok| tok == "test")
    })
}

/// True when `byte` may continue a Rust identifier (alnum or `_`).
fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// True when `line` contains the `keyword` token (`struct`/`enum`) immediately
/// followed by the `ident` token, with proper word boundaries (so `mystruct`
/// does not match `struct`).
fn line_has_decl(line: &str, keyword: &str, ident: &str) -> bool {
    let bytes = line.as_bytes();
    let mut search = 0usize;
    while let Some(rel) = line[search..].find(keyword) {
        let abs = search + rel;
        let before_ok = abs == 0 || !is_ident_byte(bytes[abs - 1]);
        let rest = &line[abs + keyword.len()..];
        if before_ok && rest.starts_with(|c: char| c.is_whitespace()) {
            let next = rest.trim_start();
            if next.starts_with(ident)
                && next[ident.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
            {
                return true;
            }
        }
        search = abs + 1;
    }
    false
}

/// Line number of a struct/enum item's declaration in `src`. Because
/// `proc_macro2::Span` does not expose line numbers without the unstable
/// semver-exempt cfg, the declaration is located lexically by matching the
/// `struct`/`enum` keyword followed by the item's identifier, skipping comment
/// lines. Returns `None` if the declaration cannot be located; callers skip
/// the item rather than misreport line 1.
fn declaration_line(src: &str, item: &syn::Item) -> Option<usize> {
    let (keyword, ident): (&'static str, String) = match item {
        syn::Item::Struct(s) => ("struct", s.ident.to_string()),
        syn::Item::Enum(e) => ("enum", e.ident.to_string()),
        _ => return None,
    };
    for (i, line) in src.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") || trimmed.starts_with('*') {
            continue;
        }
        if line_has_decl(line, keyword, &ident) {
            return Some(i + 1);
        }
    }
    None
}

/// True when a struct/enum item itself carries `#[cfg(test)]`.
fn item_has_cfg_test(item: &syn::Item) -> bool {
    match item {
        syn::Item::Struct(s) => has_cfg_test(&s.attrs),
        syn::Item::Enum(e) => has_cfg_test(&e.attrs),
        _ => false,
    }
}

/// Push a single credential-derive violation built from the declaration line.
fn push_credential_violation(
    violations: &mut Vec<SecretViolation>,
    file_path: &str,
    line: usize,
    src: &str,
    rule_tail: &str,
) {
    let snippet = src
        .lines()
        .nth(line.saturating_sub(1))
        .unwrap_or("")
        .trim()
        .to_string();
    violations.push(SecretViolation {
        file: file_path.to_string(),
        line,
        snippet,
        rule: format!("{CREDENTIAL_RULE_PREFIX} {rule_tail}"),
    });
}

/// Check one struct/enum item for credential-derive consistency, appending any
/// violations to `violations`.
fn check_credential_item(
    item: &syn::Item,
    violations: &mut Vec<SecretViolation>,
    file_path: &str,
    src: &str,
) {
    let attrs: &[syn::Attribute] = match item {
        syn::Item::Struct(s) => &s.attrs,
        syn::Item::Enum(e) => &e.attrs,
        _ => return,
    };
    // If the lexical matcher fails, report with line 0 rather than
    // silently skip — a credential lint's dangerous failure mode is
    // the false negative.
    let line = declaration_line(src, item).unwrap_or(0);

    let derives = extract_derive_names(attrs);
    match parse_classification(attrs) {
        Ok(Some(cls)) => {
            let has_debug = derives.iter().any(|d| d == "Debug");
            let has_serialize = derives.iter().any(|d| d == "Serialize");
            let forbidden: Vec<&str> = match cls {
                Classification::ManualRedaction => {
                    let mut v = Vec::new();
                    if has_debug {
                        v.push("manual-redaction forbids Debug");
                    }
                    if has_serialize {
                        v.push("manual-redaction forbids Serialize");
                    }
                    v
                }
                Classification::RedactingWrapper => {
                    if has_serialize {
                        vec!["redacting-wrapper forbids Serialize"]
                    } else {
                        Vec::new()
                    }
                }
                Classification::ProtocolDto => {
                    if has_debug {
                        vec!["protocol-dto forbids Debug"]
                    } else {
                        Vec::new()
                    }
                }
            };
            for tail in forbidden {
                push_credential_violation(violations, file_path, line, src, tail);
            }
        }
        Ok(None) => {
            if has_zeroizing_field(item) {
                push_credential_violation(
                    violations,
                    file_path,
                    line,
                    src,
                    "Zeroizing field requires manual-redaction classification",
                );
            }
        }
        Err(msg) => {
            push_credential_violation(violations, file_path, line, src, &msg);
        }
    }
}

/// Recursively visit items, skipping `#[cfg(test)]` modules and `#[cfg(test)]`
/// items, checking each struct/enum for credential-derive consistency.
fn collect_credential_violations(
    items: &[syn::Item],
    violations: &mut Vec<SecretViolation>,
    file_path: &str,
    src: &str,
) {
    for item in items {
        match item {
            syn::Item::Mod(m) => {
                if has_cfg_test(&m.attrs) {
                    continue;
                }
                if let Some((_, inner)) = &m.content {
                    collect_credential_violations(inner, violations, file_path, src);
                }
            }
            syn::Item::Struct(_) | syn::Item::Enum(_) => {
                if item_has_cfg_test(item) {
                    continue;
                }
                check_credential_item(item, violations, file_path, src);
            }
            _ => {}
        }
    }
}

/// Core scanner: parse a single `.rs` source file with `syn` and return every
/// credential-derive violation. On `syn::parse_file` failure, returns `Err`
/// (hard-fail — parse failures must not silently skip enforcement).
fn lint_credential_derives_src(src: &str, file_path: &str) -> Result<Vec<SecretViolation>, String> {
    let file = syn::parse_file(src).map_err(|e| format!("{file_path}: {e}"))?;
    let mut violations = Vec::new();
    collect_credential_violations(&file.items, &mut violations, file_path, src);
    Ok(violations)
}

/// Walk `crates/**/src/**/*.rs` under `workspace_root` and collect every
/// credential-derive violation. Test files (`is_test_file`) are skipped at the
/// file level; `#[cfg(test)]` modules are skipped at the item level. Any parse
/// failure returns `Err`.
pub fn lint_credential_derives(workspace_root: &Path) -> Result<Vec<SecretViolation>, String> {
    use std::path::Component;
    use walkdir::WalkDir;

    let mut violations = Vec::new();

    for entry in crate::walk::propagate_walk_errors(
        workspace_root,
        WalkDir::new(workspace_root).follow_links(false).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();

        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        if is_test_file(path) {
            continue;
        }

        let comps: Vec<_> = path.components().collect();
        let under_crates = comps
            .iter()
            .any(|c| *c == Component::Normal("crates".as_ref()));
        let under_src = comps
            .iter()
            .any(|c| *c == Component::Normal("src".as_ref()));
        let blocked = comps
            .iter()
            .any(|c| *c == Component::Normal("target".as_ref()))
            || path.starts_with(workspace_root.join(".worktrees"));
        if !under_crates || !under_src || blocked {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        violations.extend(lint_credential_derives_src(
            &content,
            &path.to_string_lossy(),
        )?);
    }

    Ok(violations)
}

/// Represents a workspace crate with its publish-relevant metadata.
#[derive(Clone, Debug)]
struct WorkspaceCrate {
    name: String,
    path: String,
    normal_deps: Vec<String>,
    /// Dev and build dependencies (also target-specific variants) that cargo
    /// embeds in the published Cargo.toml. `cargo publish` resolves these
    /// against the registry during package verification, so they participate
    /// in the topological publish order — but they can be broken when they
    /// form a cycle (the cycle member would need to be published first with
    /// `cargo publish --no-verify`, or the dev-dep restructured).
    weak_deps: Vec<String>,
    publish: bool,
}

/// Edge kind in the publish-order graph. `Normal` edges come from
/// `[dependencies]` (and target-specific variants); they are hard constraints
/// that must be satisfied before the dependent can be published. `Weak`
/// edges come from `[dev-dependencies]` and `[build-dependencies]`; cargo
/// still resolves them during `cargo publish`, but cycles closed only by
/// weak edges can be broken by publishing one member first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EdgeKind {
    Normal,
    Weak,
}

/// Discover workspace crates and compute the topological publish order with
/// SCC-accurate cycle detection. Returns `(sorted_crates, no_verify_holders,
/// broken_weak_edges)` where each broken edge is a `(holder, target)` pair and
/// `holder` is the crate that DECLARES the dev/build-dependency. Data-only —
/// callers format any human-readable report.
type PublishOrderResult = (
    Vec<WorkspaceCrate>,
    std::collections::HashSet<String>,
    Vec<(String, String)>,
);

fn resolve_publish_order(workspace_root: &Path) -> Result<PublishOrderResult, String> {
    let crates = discover_publishable_crates(workspace_root)?;
    compute_publish_order(crates)
}

/// Walk `crates/*/Cargo.toml` (nested one level) into `WorkspaceCrate` records.
/// Pure disk walk — no graph logic — so the topological solver is unit-testable
/// from in-memory `WorkspaceCrate` vecs.
fn discover_publishable_crates(workspace_root: &Path) -> Result<Vec<WorkspaceCrate>, String> {
    let mut crates: Vec<WorkspaceCrate> = Vec::new();

    let crates_dir = workspace_root.join("crates");
    for entry in crate::walk::propagate_walk_errors(
        &crates_dir,
        walkdir::WalkDir::new(&crates_dir).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();
        if path.file_name() != Some(std::ffi::OsStr::new("Cargo.toml")) {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;

        let name =
            extract_toml_name(&content).ok_or_else(|| format!("No name in {}", path.display()))?;

        if !name.starts_with("camel-") {
            continue;
        }

        let publish = !content.contains("publish = false");
        let (normal_deps, weak_deps) = extract_camel_deps_grouped(&content);
        let crate_dir = path
            .parent()
            .ok_or_else(|| format!("Cargo.toml has no parent directory: {}", path.display()))?;
        let rel_path = crate_dir
            .strip_prefix(workspace_root)
            .map_err(|e| {
                format!(
                    "Failed to make {} relative to workspace root: {e}",
                    crate_dir.display()
                )
            })?
            .to_string_lossy()
            .to_string();

        crates.push(WorkspaceCrate {
            name,
            path: rel_path,
            normal_deps,
            weak_deps,
            publish,
        });
    }

    Ok(crates)
}

/// Topological publish-order solver with SCC-gated weak-edge breaking.
///
/// Runs Kahn's algorithm; when the ready queue drains with unscheduled crates
/// remaining, computes Tarjan SCC over the subgraph induced by the unscheduled
/// nodes and breaks the single globally-lexicographically-smallest intra-SCC
/// weak edge (holder = declaring crate), then re-runs Kahn and recomputes the
/// SCC decomposition. This per-iteration recompute is what makes the result
/// cycle-accurate instead of the previous greedy over-breaking behaviour: a
/// weak edge is broken only if both its endpoints still lie inside the same
/// non-trivial SCC. When unscheduled nodes remain but no non-trivial SCC has a
/// breakable intra-SCC weak edge, a hard normal-only cycle is reported.
fn compute_publish_order(mut crates: Vec<WorkspaceCrate>) -> Result<PublishOrderResult, String> {
    // Deterministic order: discovery walks the filesystem in readdir
    // order, which differs across machines (fresh CI checkout vs a
    // long-lived dev clone). Kahn's FIFO tie-breaking inherits that
    // order, so the "authoritative" publish order — and therefore
    // lint-publish-registration — was machine-dependent (rc-w36r4:
    // 11 findings on CI, 0 on the dev host, same commit). Sorting by
    // crate name makes the seed order and every FIFO tie-break
    // reproducible on any filesystem.
    crates.sort_by(|a, b| a.name.cmp(&b.name));

    let name_map: std::collections::HashMap<String, usize> = crates
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.clone(), i))
        .collect();

    let publishable: Vec<usize> = crates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.publish)
        .map(|(i, _)| i)
        .collect();

    // Build adjacency with edge-kind tagging. `adj[di]` lists the dependents
    // of `di` — i.e. for each entry `(ci, kind)`, `ci` declares a dependency
    // on `di`. We track the kind so we can break weak-only cycles after Kahn
    // stalls.
    let mut adj: Vec<Vec<(usize, EdgeKind)>> = vec![Vec::new(); crates.len()];
    let mut in_degree: Vec<usize> = vec![0; crates.len()];

    for &ci in &publishable {
        let mut seen_normal: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for dep_name in &crates[ci].normal_deps {
            // Self-references (e.g. `camel-foo = { path = ".", features = ["test-util"] }`
            // in [dev-dependencies] to enable a test-only feature) are a
            // standard Rust pattern. cargo resolves them to the crate itself
            // at publish time, so they do not participate in publish order.
            if dep_name == &crates[ci].name {
                continue;
            }
            if let Some(&di) = name_map.get(dep_name)
                && crates[di].publish
                && seen_normal.insert(di)
            {
                in_degree[ci] += 1;
                adj[di].push((ci, EdgeKind::Normal));
            }
        }
        // Weak edges: count toward in-degree, but mark them so we can break
        // them later if they participate in a cycle.
        let mut seen_weak: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for dep_name in &crates[ci].weak_deps {
            if dep_name == &crates[ci].name {
                continue;
            }
            if let Some(&di) = name_map.get(dep_name)
                && crates[di].publish
                && !seen_normal.contains(&di)
                && seen_weak.insert(di)
            {
                in_degree[ci] += 1;
                adj[di].push((ci, EdgeKind::Weak));
            }
        }
    }

    let mut queue: std::collections::VecDeque<usize> = publishable
        .iter()
        .filter(|&&i| in_degree[i] == 0)
        .copied()
        .collect();

    let mut sorted: Vec<usize> = Vec::new();
    // Each broken weak edge is `(holder, target)`: holder = the declaring
    // crate (the one whose dev/build-dep got cut, i.e. must publish with
    // --no-verify), target = the dependency the holder declared.
    let mut broken_weak_edges: Vec<(String, String)> = Vec::new();

    loop {
        // Drain the ready queue.
        while let Some(ci) = queue.pop_front() {
            sorted.push(ci);
            for &(dependent, _kind) in &adj[ci] {
                in_degree[dependent] -= 1;
                if in_degree[dependent] == 0 {
                    queue.push_back(dependent);
                }
            }
        }

        if sorted.len() == publishable.len() {
            break;
        }

        // Kahn stalled with unscheduled crates remaining. Induce the subgraph
        // on the unscheduled set and decompose it into SCCs.
        let sorted_set: std::collections::HashSet<usize> = sorted.iter().copied().collect();
        let sub_adj: Vec<Vec<(usize, EdgeKind)>> = (0..crates.len())
            .map(|i| {
                if sorted_set.contains(&i) {
                    Vec::new()
                } else {
                    adj[i]
                        .iter()
                        .filter(|(d, _)| !sorted_set.contains(d))
                        .copied()
                        .collect()
                }
            })
            .collect();
        let sccs = tarjan_scc(&sub_adj);

        // Non-trivial SCCs: size > 1, or size-1 carrying a self-loop.
        let nontrivial: Vec<&Vec<usize>> = sccs
            .iter()
            .filter(|scc| {
                if scc.len() > 1 {
                    return true;
                }
                let n = scc[0];
                adj[n].iter().any(|&(d, _)| d == n)
            })
            .collect();

        if nontrivial.is_empty() {
            // Unreachable in correct code: a Kahn stall with unscheduled
            // nodes implies a cycle, which implies a non-trivial SCC, so
            // `nontrivial` cannot be empty here. Kept as a fail-closed guard
            // against an in-degree bookkeeping regression.
            return Err("Cannot compute publish order due to dependency cycles".to_string());
        }

        // Pick the single globally-lexicographically-smallest breakable
        // intra-SCC weak edge across all non-trivial SCCs.
        let name_of = |i: usize| crates[i].name.clone();
        let mut chosen: Option<(usize, usize)> = None;
        let mut chosen_key: Option<(String, String)> = None;
        for scc in &nontrivial {
            let Some((holder_idx, target_idx)) = find_intra_scc_weak_edge(&adj, scc, name_of)
            else {
                continue;
            };
            let key = (
                crates[holder_idx].name.clone(),
                crates[target_idx].name.clone(),
            );
            if chosen_key.as_ref().is_none_or(|ck| &key < ck) {
                chosen = Some((holder_idx, target_idx));
                chosen_key = Some(key);
            }
        }

        let Some((holder_idx, target_idx)) = chosen else {
            // Non-trivial SCCs exist but none has a breakable intra-SCC weak
            // edge — a hard cycle closed only by normal edges.
            return Err("Cannot compute publish order due to dependency cycles".to_string());
        };

        // Break the edge. Recall `adj[target_idx]` holds `(holder_idx, Weak)`.
        adj[target_idx].retain(|&(d, k)| !(d == holder_idx && k == EdgeKind::Weak));
        in_degree[holder_idx] -= 1;
        broken_weak_edges.push((
            crates[holder_idx].name.clone(),
            crates[target_idx].name.clone(),
        ));
        if in_degree[holder_idx] == 0 {
            queue.push_back(holder_idx);
        }
        // Loop: re-drain Kahn, then recompute SCC if it stalls again.
    }

    let no_verify: std::collections::HashSet<String> =
        broken_weak_edges.iter().map(|(h, _)| h.clone()).collect();

    Ok((
        sorted.into_iter().map(|i| crates[i].clone()).collect(),
        no_verify,
        broken_weak_edges,
    ))
}

/// Iterative Tarjan strongly-connected-components algorithm over a graph whose
/// edges carry an `EdgeKind` — both kinds are traversable for cycle detection.
/// Returns every SCC as a vec of node indices; trivial singletons are included
/// (callers filter). Iterative rather than recursive so the workspace cannot
/// stack-overflow as the publish graph grows.
fn tarjan_scc(adj: &[Vec<(usize, EdgeKind)>]) -> Vec<Vec<usize>> {
    let n = adj.len();
    let mut index_counter: usize = 0;
    let mut stack: Vec<usize> = Vec::with_capacity(n);
    let mut on_stack = vec![false; n];
    let mut index: Vec<usize> = vec![usize::MAX; n];
    let mut lowlink: Vec<usize> = vec![0; n];
    let mut result: Vec<Vec<usize>> = Vec::new();
    // Explicit DFS work stack of `(node, next-child-cursor)` frames.
    let mut work: Vec<(usize, usize)> = Vec::with_capacity(n);

    for start in 0..n {
        if index[start] != usize::MAX {
            continue;
        }
        index[start] = index_counter;
        lowlink[start] = index_counter;
        index_counter += 1;
        stack.push(start);
        on_stack[start] = true;
        work.push((start, 0));

        while let Some((v, mut i)) = work.pop() {
            let neighbors_len = adj[v].len();
            let mut recursed = false;
            while i < neighbors_len {
                let w = adj[v][i].0;
                if index[w] == usize::MAX {
                    // Recurse into w: save v's resume point, then push w.
                    work.push((v, i + 1));
                    index[w] = index_counter;
                    lowlink[w] = index_counter;
                    index_counter += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    work.push((w, 0));
                    recursed = true;
                    break;
                } else if on_stack[w] {
                    lowlink[v] = lowlink[v].min(index[w]);
                    i += 1;
                } else {
                    i += 1;
                }
            }
            if recursed {
                continue;
            }
            if lowlink[v] == index[v] {
                // v roots an SCC; pop the stack down to v.
                let mut comp = Vec::new();
                let mut found_root = false;
                while !found_root {
                    match stack.pop() {
                        Some(w) => {
                            on_stack[w] = false;
                            comp.push(w);
                            if w == v {
                                found_root = true;
                            }
                        }
                        None => break,
                    }
                }
                result.push(comp);
            }
            // Propagate lowlink to the parent frame now on top of `work`.
            if let Some(&(parent, _)) = work.last() {
                lowlink[parent] = lowlink[parent].min(lowlink[v]);
            }
        }
    }
    result
}

/// Find the lexicographically-smallest breakable weak edge whose both endpoints
/// lie in `scc`. Edge semantics: `adj[target_idx]` contains `(holder_idx,
/// Weak)` where `holder_idx` is the crate that DECLARES the dev/build-dep and
/// `target_idx` is the dependency target. Returns `(holder_idx, target_idx)`
/// ranked smallest by `(holder_name, target_name)`, or `None` if no such edge
/// exists in this SCC.
fn find_intra_scc_weak_edge(
    adj: &[Vec<(usize, EdgeKind)>],
    scc: &[usize],
    name_of: impl Fn(usize) -> String,
) -> Option<(usize, usize)> {
    let in_scc: std::collections::HashSet<usize> = scc.iter().copied().collect();
    let mut best: Option<(usize, usize)> = None;
    let mut best_key: Option<(String, String)> = None;
    for &target_idx in scc {
        for &(holder_idx, kind) in &adj[target_idx] {
            if kind != EdgeKind::Weak || !in_scc.contains(&holder_idx) {
                continue;
            }
            let key = (name_of(holder_idx), name_of(target_idx));
            if best_key.as_ref().is_none_or(|bk| &key < bk) {
                best = Some((holder_idx, target_idx));
                best_key = Some(key);
            }
        }
    }
    best
}

/// Format the broken-weak-edge report shared by the `publish-order` and
/// `publish` commands. `broken` entries are `(holder, target)`; the holder is
/// the crate that declared the cut dev/build-dep (it must publish with
/// `--no-verify`). Returns an empty string when there is nothing to report.
fn format_cycle_report(
    no_verify: &std::collections::HashSet<String>,
    broken: &[(String, String)],
) -> String {
    if broken.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push_str(&format!(
        "⚠️  {n} crate(s) in publish cycles; broke {m} weak (dev/build) edge(s):\n",
        n = no_verify.len(),
        m = broken.len()
    ));
    for (holder, target) in broken {
        out.push_str(&format!(
            "  {holder} --dev/build-dep--> {target} (cycle participant — remediate before publish)\n"
        ));
    }
    out
}

/// Fail-closed guard: if any crates are in dev/build-dep cycles, return an
/// error with the cycle report. Callers may wrap the error with additional
/// context.
fn check_no_publish_cycles(
    no_verify: &std::collections::HashSet<String>,
    broken: &[(String, String)],
) -> Result<(), String> {
    if !no_verify.is_empty() {
        Err(format_cycle_report(no_verify, broken))
    } else {
        Ok(())
    }
}

fn publish_order(workspace_root: &Path, shell: bool) -> Result<(), String> {
    let (sorted, no_verify, broken) = resolve_publish_order(workspace_root)?;

    if shell {
        for c in &sorted {
            println!("publish_crate \"{}\" \"{}\"", c.name, c.path);
        }
    } else {
        println!("Publish order ({} crates):", sorted.len());
        println!();
        for (i, c) in sorted.iter().enumerate() {
            if c.normal_deps.is_empty() {
                println!("{:3}. {:<42} (no deps)", i + 1, c.name);
            } else {
                let deps_str = c.normal_deps.join(", ");
                println!("{:3}. {:<42} ← {}", i + 1, c.name, deps_str);
            }
        }
        let skipped: Vec<&WorkspaceCrate> = sorted.iter().filter(|c| !c.publish).collect();
        if !skipped.is_empty() {
            println!();
            println!("Skipped (publish = false):");
            for c in &skipped {
                println!("  - {}", c.name);
            }
        }
        // The cycle report lives here (data-only resolver; callers format).
        let report = format_cycle_report(&no_verify, &broken);
        if !report.is_empty() {
            println!();
            print!("{report}");
        }
    }

    Ok(())
}

/// Print the `no_verify` set and broken weak edges from the SCC-accurate
/// cycle detector. Performs NO `cargo publish` and writes NO `Cargo.toml`.
fn show_cycles(workspace_root: &Path, w: &mut impl std::io::Write) -> Result<(), String> {
    let (sorted, no_verify, broken) = resolve_publish_order(workspace_root)?;
    let _ = sorted; // unused in diagnostic mode

    writeln!(w, "no_verify set: {} crate(s)", no_verify.len())
        .map_err(|e| format!("write failed: {e}"))?;
    if !no_verify.is_empty() {
        let mut holders: Vec<&String> = no_verify.iter().collect();
        holders.sort();
        for h in &holders {
            writeln!(w, "  {h}").map_err(|e| format!("write failed: {e}"))?;
        }
    }

    writeln!(w, "broken weak edges:").map_err(|e| format!("write failed: {e}"))?;
    if broken.is_empty() {
        writeln!(w).map_err(|e| format!("write failed: {e}"))?;
        return Ok(());
    }
    for (holder, target) in &broken {
        writeln!(w, "  {holder} --dev/build-dep--> {target}")
            .map_err(|e| format!("write failed: {e}"))?;
    }
    Ok(())
}

/// Enforce publish-topology invariants:
/// 1. The `no_verify` set (SCC cycle participants) must be empty.
/// 2. No publishable crate may declare `camel-test` as any kind of dependency
///    (`camel-test` is the publish-order leaf sink — ADR-0055).
fn lint_publish_cycles(workspace_root: &Path) -> Result<(), String> {
    let (_, no_verify, broken) = resolve_publish_order(workspace_root)?;
    if !no_verify.is_empty() {
        return Err(format_cycle_report(&no_verify, &broken));
    }

    let crates_dir = workspace_root.join("crates");
    for entry in crate::walk::propagate_walk_errors(
        &crates_dir,
        walkdir::WalkDir::new(&crates_dir).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();
        if path.file_name() != Some(std::ffi::OsStr::new("Cargo.toml")) {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;

        if !is_publishable_crate(&content) {
            continue;
        }

        if let Some(kind) = find_camel_test_dep_kind(&content) {
            let crate_name = extract_toml_name(&content)
                .ok_or_else(|| format!("No name in {}", path.display()))?;
            return Err(format!(
                "publishable crate {crate_name} depends on camel-test ({kind})"
            ));
        }
    }

    Ok(())
}

/// Returns true unless `publish = false` is set in `[package]`.
fn is_publishable_crate(content: &str) -> bool {
    let mut in_package = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "[package]" {
            in_package = true;
            continue;
        }
        if trimmed.starts_with('[') {
            if in_package {
                break;
            }
            continue;
        }
        if in_package && trimmed == "publish = false" {
            return false;
        }
    }
    true
}

/// Scan TOML content for a `camel-test` line under a dependency section.
/// Returns the section kind ("dependencies", "dev-dependencies", or
/// "build-dependencies") on first match, or `None` if `camel-test` is not
/// declared as a dependency.
fn find_camel_test_dep_kind(content: &str) -> Option<&'static str> {
    let mut section = "";
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            section = trimmed;
            continue;
        }
        let Some(dep) = extract_camel_dep_name(trimmed) else {
            continue;
        };
        if dep != "camel-test" {
            continue;
        }
        if is_weak_dependency_section(section) {
            if section.contains("build-dependencies") {
                return Some("build-dependencies");
            } else {
                return Some("dev-dependencies");
            }
        } else if is_dependency_section(section) {
            return Some("dependencies");
        }
    }
    None
}

/// Get workspace version from root Cargo.toml.
fn workspace_version(workspace_root: &Path) -> Result<String, String> {
    let cargo_toml = std::fs::read_to_string(workspace_root.join("Cargo.toml"))
        .map_err(|e| format!("Failed to read root Cargo.toml: {e}"))?;
    for line in cargo_toml.lines() {
        let trimmed = line.trim();
        if let Some(version) = trimmed.strip_prefix("version = ") {
            return Ok(version.trim().trim_matches('"').to_string());
        }
    }
    Err("No version found in root Cargo.toml".to_string())
}

/// Check if a crate version already exists on crates.io.
fn crate_exists_on_crates_io(name: &str, version: &str) -> Result<bool, String> {
    let url = format!("https://crates.io/api/v1/crates/{name}/{version}");
    match ureq::get(&url).call() {
        Ok(_) => Ok(true),
        Err(ureq::Error::StatusCode(404)) => Ok(false),
        Err(e) => Err(format!(
            "Failed to check {name}@{version} on crates.io: {e}"
        )),
    }
}

/// Wait for a crate to appear in the registry index after publishing.
fn wait_for_crate_index(name: &str, version: &str) -> Result<(), String> {
    println!("⏳ Waiting for {name}@{version} to appear in Cargo registry index...");
    let attempts = 20;
    let delay = std::time::Duration::from_secs(15);

    for attempt in 1..=attempts {
        let output = std::process::Command::new("cargo")
            .args(["info", &format!("{name}@{version}")])
            .output()
            .map_err(|e| format!("Failed to run cargo info: {e}"))?;

        if output.status.success() {
            println!("✅ {name}@{version} is visible in Cargo registry index");
            return Ok(());
        }

        if attempt < attempts {
            println!("   attempt {attempt}/{attempts}: not visible yet; retrying in 15s...");
            std::thread::sleep(delay);
        }
    }

    Err(format!(
        "Timed out waiting for {name}@{version} in Cargo registry index"
    ))
}

/// Whether a `cargo publish` failure output looks like transient
/// registry-index lag. The sparse index served by `index.crates.io` can
/// briefly lack a workspace crate that was published moments earlier (CDN
/// edge staleness), so dependency resolution inside `cargo publish` fails
/// with a version-selection error even though the wait-for-index probe for
/// that crate already succeeded. Such failures heal on their own, so the
/// publish loop retries them with backoff instead of aborting the release.
fn is_registry_index_lag(output: &str) -> bool {
    output.contains("failed to select a version for the requirement")
        || output.contains("candidate versions found which didn't match")
}

/// Registry-index-lag retry budget for the publish loop (rc-c9jdw): during
/// the v0.71.0 release the sparse index served by `index.crates.io` took
/// longer than the old 5-attempt budget to serve `camel-bundles 0.71.0`,
/// and the release aborted with a version-selection error. Ten attempts at
/// [`INDEX_LAG_DELAY_SECS`] apart give index propagation up to ten minutes
/// before the release fails.
const INDEX_LAG_RETRIES: u32 = 10;

/// Seconds between registry-index-lag retries in the publish loop.
const INDEX_LAG_DELAY_SECS: u64 = 60;

/// Publish all workspace crates to crates.io in topological order.
/// Whether the workspace root `Cargo.toml` defines an inheritable
/// `description` under `[workspace.package]`. When true, member crates may
/// use `description.workspace = true`.
fn workspace_defines_description(workspace_root: &Path) -> Result<bool, String> {
    let root = workspace_root.join("Cargo.toml");
    let content = std::fs::read_to_string(&root)
        .map_err(|e| format!("Cannot read {}: {e}", root.display()))?;
    let mut in_ws_package = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            in_ws_package = trimmed == "[workspace.package]";
            continue;
        }
        if in_ws_package && trimmed.starts_with("description") {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a crate's `Cargo.toml` supplies a non-empty `description`, either
/// inline (`description = "..."`) or inherited (`description.workspace = true`)
/// when the workspace defines one. Section-aware: only the `[package]` table
/// is inspected.
fn crate_has_description(content: &str, workspace_has_description: bool) -> bool {
    let mut in_package = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            if in_package {
                break;
            }
            in_package = trimmed == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("description") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=') {
                // Inline form: description = "..."
                return !val.trim().trim_matches('"').is_empty();
            }
            if rest.starts_with(".workspace") {
                // Inherited form: valid only if the workspace defines it.
                return workspace_has_description;
            }
        }
    }
    false
}

/// Preflight gate: every publishable crate must supply the `description`
/// metadata field that crates.io requires. Fails fast with the full list of
/// offenders rather than aborting mid-release.
fn check_publishable_metadata(
    workspace_root: &Path,
    sorted: &[WorkspaceCrate],
) -> Result<(), String> {
    let ws_has_description = workspace_defines_description(workspace_root)?;
    let mut missing: Vec<String> = Vec::new();
    for c in sorted {
        let manifest = workspace_root.join(&c.path).join("Cargo.toml");
        let content = std::fs::read_to_string(&manifest)
            .map_err(|e| format!("Cannot read {}: {e}", manifest.display()))?;
        if !crate_has_description(&content, ws_has_description) {
            missing.push(c.name.clone());
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "Publish blocked: {n} publishable crate(s) missing required `description` metadata: {list}.\n\
             crates.io rejects a publish without it. Add `description = \"...\"` to each crate's [package] table \
             (or define it under [workspace.package] and use `description.workspace = true`).",
            n = missing.len(),
            list = missing.join(", "),
        ));
    }
    Ok(())
}

fn publish_crates(workspace_root: &Path, dry_run: bool) -> Result<(), String> {
    let (sorted, no_verify, broken) = resolve_publish_order(workspace_root)?;
    let version = workspace_version(workspace_root)?;

    println!("📦 Publishing rust-camel crates v{version} to crates.io");
    println!("=============================================");
    // Preflight: crates.io rejects any publish that omits required metadata
    // (e.g. `description`). Catch it here — before the irreversible publish
    // loop — instead of failing partway through a release with some crates
    // already pushed. Runs in dry-run too, so CI blocks the gap pre-tag.
    check_publishable_metadata(workspace_root, &sorted)?;
    check_no_publish_cycles(&no_verify, &broken).map_err(|report| {
        format!(
            "Publish blocked: {n} crate(s) in dev/build-dep cycles. Remediate the cycle before publishing.\n{report}",
            n = no_verify.len()
        )
    })?;

    let mut published = 0;
    let mut skipped = 0;

    'crates: for c in &sorted {
        println!();
        println!("📦 Publishing {}...", c.name);

        // Check if already published
        match crate_exists_on_crates_io(&c.name, &version) {
            Ok(true) => {
                println!(
                    "⚠️  {}@{version} already exists on crates.io, skipping...",
                    c.name
                );
                skipped += 1;
                continue;
            }
            Ok(false) => {}
            Err(e) => {
                eprintln!(
                    "⚠️  Could not check crates.io for {}@{version}: {e}",
                    c.name
                );
                // Continue anyway — the publish itself will fail if it exists
            }
        }

        println!("📦 Publishing {}@{version}...", c.name);

        if dry_run {
            println!("⚠️  Dry-run: skipping cargo publish verification");
            skipped += 1;
            continue;
        }

        // The sparse index CDN can serve stale entries for a workspace
        // dependency that was published minutes ago, so a publish can fail
        // with a version-selection error that heals itself. Retry those
        // with backoff; abort on anything else.
        let index_lag_retries = INDEX_LAG_RETRIES;
        let index_lag_delay = std::time::Duration::from_secs(INDEX_LAG_DELAY_SECS);

        for attempt in 0..=index_lag_retries {
            let mut cmd = std::process::Command::new("cargo");
            cmd.arg("publish").arg("--allow-dirty");
            let output = cmd
                .current_dir(workspace_root.join(&c.path))
                .output()
                .map_err(|e| format!("Failed to run cargo publish for {}: {e}", c.name))?;

            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let combined = format!("{stdout}{stderr}");

            if output.status.success() {
                println!("{combined}");
                published += 1;

                // Wait for registry index to propagate
                wait_for_crate_index(&c.name, &version)?;
                std::thread::sleep(std::time::Duration::from_secs(10));
                continue 'crates;
            }

            if combined.contains("already exists") {
                println!(
                    "⚠️  {}@{version} already exists (race), skipping...",
                    c.name
                );
                skipped += 1;
                continue 'crates;
            }

            if attempt < index_lag_retries && is_registry_index_lag(&combined) {
                eprintln!(
                    "⚠️  {}@{version}: registry index lag (dependency not yet visible); retry {}/{} in {}s...",
                    c.name,
                    attempt + 1,
                    index_lag_retries,
                    index_lag_delay.as_secs()
                );
                std::thread::sleep(index_lag_delay);
                continue;
            }

            eprintln!("{combined}");
            return Err(format!("Failed to publish {}@{version}", c.name));
        }
    }

    println!();
    if dry_run {
        println!(
            "🔍 DRY RUN complete: {} crates would be published, {} skipped",
            sorted.len() - skipped,
            skipped
        );
    } else {
        println!("✅ Published {published} crates, skipped {skipped} (already existed)");
    }

    Ok(())
}

/// Extract `name = "..."` from a Cargo.toml `[package]` section.
fn extract_toml_name(content: &str) -> Option<String> {
    let mut in_package = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "[package]" {
            in_package = true;
            continue;
        }
        // Any other section header ends [package]
        if trimmed.starts_with('[') {
            if in_package {
                break;
            }
            continue;
        }
        if in_package && trimmed.starts_with("name = ") {
            let val = trimmed.strip_prefix("name = ")?.trim().trim_matches('"');
            return Some(val.to_string());
        }
    }
    None
}

/// Extract camel-* dependencies from all dependency sections that cargo
/// embeds in the published Cargo.toml and validates against the registry
/// index during `cargo publish`. This includes `[dependencies]`,
/// `[dev-dependencies]`, `[build-dependencies]`, and target-specific
/// variants like `[target.'cfg(...)'.dependencies]`. Workspace-internal
/// deps referenced in any of these sections must already exist on
/// crates.io when the crate is published, so they participate in the
/// topological publish order.
#[cfg(test)]
fn extract_normal_camel_deps(content: &str) -> Vec<String> {
    let (normal, weak) = extract_camel_deps_grouped(content);
    let mut all = normal;
    all.extend(weak);
    all.sort();
    all.dedup();
    all
}

/// Split camel-* dependencies into `(normal, weak)` groups.
///
/// `normal` covers `[dependencies]` and `[target.'...'.dependencies]` —
/// hard constraints that must be satisfied before the dependent ships.
///
/// `weak` covers `[dev-dependencies]` and `[build-dependencies]` (plus
/// their target-specific variants) — cargo still resolves them during
/// `cargo publish`, but cycles closed only by weak edges can be broken
/// by publishing one member first.
fn extract_camel_deps_grouped(content: &str) -> (Vec<String>, Vec<String>) {
    let mut normal = Vec::new();
    let mut weak = Vec::new();
    let mut seen_normal = std::collections::HashSet::new();
    let mut seen_weak = std::collections::HashSet::new();
    let mut section = "";

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            section = trimmed;
            continue;
        }
        let Some(dep) = extract_camel_dep_name(trimmed) else {
            continue;
        };
        if is_weak_dependency_section(section) {
            if seen_weak.insert(dep.clone()) {
                weak.push(dep);
            }
        } else if is_dependency_section(section) && seen_normal.insert(dep.clone()) {
            normal.push(dep);
        }
    }
    (normal, weak)
}

/// Returns true for TOML section headers whose dependencies are weak (dev
/// or build). Covers plain sections (`[dev-dependencies]`,
/// `[build-dependencies]`) and target-specific variants. Guards against
/// non-section strings — returns `false` when brackets are absent.
fn is_weak_dependency_section(section: &str) -> bool {
    let section = section.trim();
    if !section.starts_with('[') || !section.ends_with(']') {
        return false;
    }
    let inner = &section[1..section.len() - 1];
    matches!(inner, "dev-dependencies" | "build-dependencies")
        || inner.ends_with(".dev-dependencies")
        || inner.ends_with(".build-dependencies")
}

/// Returns true for TOML section headers whose dependencies cargo resolves
/// when publishing. Covers plain sections (`[dependencies]`,
/// `[dev-dependencies]`, `[build-dependencies]`) and target-specific variants
/// (`[target.'cfg(unix)'.dependencies]`, etc.).
fn is_dependency_section(section: &str) -> bool {
    let section = section.trim();
    if !section.starts_with('[') || !section.ends_with(']') {
        return false;
    }
    let inner = &section[1..section.len() - 1];
    matches!(
        inner,
        "dependencies" | "dev-dependencies" | "build-dependencies"
    ) || inner.ends_with(".dependencies")
        || inner.ends_with(".dev-dependencies")
        || inner.ends_with(".build-dependencies")
}

fn extract_camel_dep_name(line: &str) -> Option<String> {
    let line = line.trim();
    if !line.starts_with("camel-") {
        return None;
    }
    let end = line.find(['.', '=', ' ']).unwrap_or(line.len());
    let name = &line[..end];
    if name.starts_with("camel-") && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        Some(name.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn find_workspace_root_finds_sentinel() {
        let dir = std::env::temp_dir().join("xtask-test-ws");
        let bridges = dir.join("bridges");
        fs::create_dir_all(&bridges).unwrap();
        fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();

        let result = find_workspace_root_from(&dir.join("sub").join("deep"));
        assert_eq!(result, Some(dir.clone()));

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn find_workspace_root_returns_none_without_sentinel() {
        let dir = std::env::temp_dir().join("xtask-test-no-sentinel");
        let sub = dir.join("a").join("b");
        fs::create_dir_all(&sub).unwrap();
        fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
        // No bridges/ directory

        let result = find_workspace_root_from(&sub);
        assert_eq!(result, None);

        fs::remove_dir_all(&dir).unwrap();
    }

    fn bridge_env_dir(tag: &str, contents: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "xtask-add-all-charsets-{}-{tag}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("native-build-args.env"), contents).unwrap();
        dir
    }

    #[test]
    fn read_add_all_charsets_flag_parses_export_line() {
        let dir = bridge_env_dir(
            "present",
            "NATIVE_BUILD_ARGS_NEUTRAL=\"--enable-url-protocols=http\"\n\
             export QUARKUS_NATIVE_ADD_ALL_CHARSETS=\"true\"\n",
        );
        let result = read_add_all_charsets_flag(&dir);
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(result, Ok(Some("true".to_string())));
    }

    #[test]
    fn read_add_all_charsets_flag_absent_is_none_for_other_bridges() {
        let dir = bridge_env_dir(
            "absent",
            "NATIVE_BUILD_ARGS_NEUTRAL=\"--enable-url-protocols=http\"\n",
        );
        let result = read_add_all_charsets_flag(&dir);
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(result, Ok(None));
    }

    #[test]
    fn read_add_all_charsets_flag_rejects_non_boolean() {
        let dir = bridge_env_dir(
            "bad-value",
            "export QUARKUS_NATIVE_ADD_ALL_CHARSETS=\"banana\"\n",
        );
        let err = read_add_all_charsets_flag(&dir).expect_err("non-boolean must fail");
        fs::remove_dir_all(&dir).unwrap();

        assert!(
            err.contains("QUARKUS_NATIVE_ADD_ALL_CHARSETS"),
            "got: {err}"
        );
        assert!(err.contains("native-build-args.env"), "got: {err}");
    }

    #[test]
    fn add_all_charsets_flag_accepts_arbitrary_export_whitespace() {
        for (tag, contents) in [
            ("tab", "export\tQUARKUS_NATIVE_ADD_ALL_CHARSETS=\"true\"\n"),
            (
                "spaces",
                "export  QUARKUS_NATIVE_ADD_ALL_CHARSETS=\"true\"\n",
            ),
        ] {
            let dir = bridge_env_dir(tag, contents);
            let result = read_add_all_charsets_flag(&dir);
            fs::remove_dir_all(&dir).unwrap();

            assert_eq!(result, Ok(Some("true".to_string())), "case {tag}");
        }
    }

    #[test]
    fn read_add_all_charsets_flag_rejects_unexported_assignment() {
        let dir = bridge_env_dir("unexported", "QUARKUS_NATIVE_ADD_ALL_CHARSETS=\"true\"\n");
        let err = read_add_all_charsets_flag(&dir).expect_err("unexported form must fail");
        fs::remove_dir_all(&dir).unwrap();

        assert!(err.contains("exported form"), "got: {err}");
    }

    #[test]
    fn read_add_all_charsets_flag_rejects_duplicate_declarations() {
        let dir = bridge_env_dir(
            "duplicate",
            "export QUARKUS_NATIVE_ADD_ALL_CHARSETS=\"true\"\n\
             export QUARKUS_NATIVE_ADD_ALL_CHARSETS=\"false\"\n",
        );
        let err = read_add_all_charsets_flag(&dir).expect_err("duplicate declaration must fail");
        fs::remove_dir_all(&dir).unwrap();

        assert!(err.contains("more than once"), "got: {err}");
        assert!(err.contains("native-build-args.env"), "got: {err}");
    }

    #[test]
    fn xml_bridge_env_declares_add_all_charsets() {
        let root = workspace_root().expect("workspace root with bridges/");
        let bridge = root.join("bridges").join("xml");
        let result = read_add_all_charsets_flag(&bridge);

        assert_eq!(result, Ok(Some("true".to_string())));
    }

    #[cfg(test)]
    mod lint_unsafe_safety_tests {
        use super::*;

        const FILE: &str = "crates/demo/src/lib.rs";

        fn violations(src: &str) -> Vec<Violation> {
            lint_unsafe_safety_src(src, FILE)
        }

        #[test]
        fn shared_and_inline_scanners_agree_on_the_same_source() {
            use scan_state::{Brace, ScanState, scan_line};

            const SRC: &str = "fn f<'a>(x: &'a str) {\n    unsafe { /* /* nested */ \"}\" */ *p }\n    let s = \"'x\"; let r = r#\"{\"#; // } tail\n}\nfn g<'αβ>() { let _ = \"'// y\"; unsafe { *(&1u8 as *const u8) } }\n";

            let lines: Vec<&str> = SRC.lines().map(str::trim).collect();
            let mut line_offsets: Vec<usize> = Vec::with_capacity(lines.len());
            let mut flat: Vec<char> = Vec::new();
            for line in &lines {
                line_offsets.push(flat.len());
                flat.extend(line.chars());
                flat.push('\n');
            }

            let mut shared_state = ScanState::Normal;
            let mut inline_state = ScanState::Normal;
            let mut depth = 0i32;
            let mut shared_total = 0i32;
            let mut inline_total = 0i32;
            let mut sites: Vec<UnsafeSite> = Vec::new();

            for (line_idx, line) in lines.iter().enumerate() {
                let mut opens = 0usize;
                let mut closes = 0usize;
                scan_line(line, &mut shared_state, &mut |brace| match brace {
                    Brace::Open => opens += 1,
                    Brace::Close => closes += 1,
                });

                let depth_before = depth;
                let (mut line_sites, _comment) = analyze_unsafe_line(
                    line,
                    line_offsets[line_idx],
                    &flat,
                    &mut inline_state,
                    &mut depth,
                );
                for site in &mut line_sites {
                    site.line = line_idx;
                }

                // Signed, so a lone `}` line cannot underflow a `usize`.
                let shared_delta = opens as i32 - closes as i32;
                let inline_delta = depth - depth_before;
                assert_eq!(
                    shared_delta, inline_delta,
                    "line {line_idx} brace delta disagrees: {line:?}"
                );
                shared_total += shared_delta;
                inline_total += inline_delta;
                sites.append(&mut line_sites);
            }

            assert_eq!(shared_total, 0, "brace deltas must cancel over the fixture");
            assert_eq!(
                inline_total, 0,
                "inline deltas must cancel over the fixture"
            );
            assert_eq!(
                shared_state,
                ScanState::Normal,
                "shared scanner ends normal"
            );
            assert_eq!(
                inline_state,
                ScanState::Normal,
                "inline scanner ends normal"
            );
            assert_eq!(depth, 0, "inline depth ends balanced");
            assert_eq!(
                sites.len(),
                2,
                "only the two real `unsafe` keywords are sites: {sites:?}"
            );
            assert_eq!(sites[0].line, 1, "got: {sites:?}");
            assert_eq!(sites[1].line, 4, "got: {sites:?}");
        }

        #[test]
        fn flags_unsafe_block_without_safety() {
            let found = violations("fn f(p: *const u8) {\n    unsafe { *p }\n}\n");
            assert_eq!(found.len(), 1, "got: {found:?}");
            assert_eq!(found[0].line, 2);
        }

        #[test]
        fn allows_unsafe_block_with_preceding_safety() {
            let found = violations(
                "fn f(p: *const u8) {\n    // SAFETY: p is valid for reads\n    unsafe { *p }\n}\n",
            );
            assert!(found.is_empty(), "got: {found:?}");
        }

        #[test]
        fn allows_unsafe_block_with_interior_safety() {
            let found = violations(
                "fn f(p: *const u8) {\n    unsafe {\n        // SAFETY: p is valid for reads\n        *p\n    }\n}\n",
            );
            assert!(found.is_empty(), "got: {found:?}");
        }

        #[test]
        fn flags_unsafe_fn_without_safety() {
            let found = violations("unsafe fn foo() {}\n");
            assert_eq!(found.len(), 1, "got: {found:?}");
        }

        #[test]
        fn allows_unsafe_fn_with_doc_safety() {
            let found = violations("/// # Safety\n/// p must be valid\nunsafe fn foo() {}\n");
            assert!(found.is_empty(), "got: {found:?}");
        }

        #[test]
        fn flags_nested_unsafe_inner_without_safety() {
            let found = violations(
                "fn f(p: *const u8) {\n    // SAFETY: outer context is sound\n    unsafe {\n        unsafe { *p }\n    }\n}\n",
            );
            assert_eq!(found.len(), 1, "got: {found:?}");
            assert_eq!(found[0].line, 4, "only the inner block is flagged");
        }

        #[test]
        fn flags_nested_unsafe_when_outer_uses_interior_safety() {
            let found = violations(
                "fn f(p: *const u8) {\n    unsafe {\n        // SAFETY: outer context is sound\n        let x = 1;\n        unsafe { *p }\n    }\n}\n",
            );
            assert_eq!(found.len(), 1, "got: {found:?}");
            assert_eq!(
                found[0].line, 5,
                "the outer interior comment stays with the outer block"
            );
        }

        #[test]
        fn skips_unsafe_impl() {
            let found = violations("unsafe impl Send for X {}\n");
            assert!(found.is_empty(), "got: {found:?}");
        }

        #[test]
        fn skips_unsafe_trait() {
            let found = violations("unsafe trait X {}\n");
            assert!(found.is_empty(), "got: {found:?}");
        }

        #[test]
        fn skips_unsafe_in_string() {
            let found = violations("fn f() {\n    let _ = \"unsafe { }\";\n}\n");
            assert!(found.is_empty(), "got: {found:?}");
        }

        #[test]
        fn skips_unsafe_in_test_scope() {
            let found = violations(
                "#[test]\nfn t() {\n    let p = std::ptr::null();\n    unsafe { *p }\n}\n",
            );
            assert!(found.is_empty(), "got: {found:?}");
        }

        #[test]
        fn allows_unsafe_block_with_safety_two_lines_above() {
            let found = violations(
                "fn f(p: *const u8) {\n    // SAFETY: p is valid for reads\n\n    unsafe { *p }\n}\n",
            );
            assert!(found.is_empty(), "got: {found:?}");
        }

        #[test]
        fn flags_unsafe_block_with_safety_four_lines_above() {
            let found = violations(
                "fn f(p: *const u8) {\n    // SAFETY: too far from the operation\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    unsafe { *p }\n}\n",
            );
            assert_eq!(found.len(), 1, "got: {found:?}");
            assert_eq!(found[0].line, 6);
        }

        #[test]
        fn flags_multiline_unsafe_block_without_safety() {
            let found = violations(
                "fn f(p: *const u8) {\n    let x = unsafe\n    {\n        *p\n    };\n}\n",
            );
            assert_eq!(found.len(), 1, "got: {found:?}");
            assert_eq!(found[0].line, 2);
        }

        #[test]
        fn flags_multiline_unsafe_fn_without_safety() {
            let found = violations("unsafe\nfn foo() {}\n");
            assert_eq!(found.len(), 1, "got: {found:?}");
            assert_eq!(found[0].line, 1);
        }

        #[test]
        fn allows_multiline_unsafe_block_with_safety() {
            let found = violations(
                "fn f(p: *const u8) {\n    // SAFETY: p is valid for reads\n    let x = unsafe\n    {\n        *p\n    };\n}\n",
            );
            assert!(found.is_empty(), "got: {found:?}");
        }

        #[test]
        fn skips_multiline_unsafe_impl() {
            let found = violations("unsafe\nimpl Send for X {}\n");
            assert!(found.is_empty(), "got: {found:?}");
        }
    }

    mod lint_unwrap_tests {
        use super::*;
        use std::fs;
        use std::path::PathBuf;

        fn tmp_workspace(files: &[(&str, &str)]) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "xtask-lint-test-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
            for (rel_path, content) in files {
                let full = dir.join(rel_path);
                fs::create_dir_all(full.parent().unwrap()).unwrap();
                fs::write(&full, content).unwrap();
            }
            // Create bridges/ sentinel so find_workspace_root_from works
            fs::create_dir_all(dir.join("bridges")).unwrap();
            fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
            dir
        }

        #[test]
        fn detects_unwrap_in_production_code() {
            let ws = tmp_workspace(&[(
                "crates/foo/src/lib.rs",
                "fn run() {\n    let x = some_result().unwrap();\n}\n",
            )]);
            let violations = lint_unwrap(&ws).unwrap();
            assert_eq!(violations.len(), 1);
            assert!(violations[0].snippet.contains(".unwrap()"));
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn unwrap_inside_cfg_attr_tokio_test_not_reported() {
            let ws = tmp_workspace(&[(
                "crates/foo/src/lib.rs",
                "fn run() {\n    let x = some_result().unwrap();\n}\n\
                 #[cfg_attr(test, tokio::test(flavor = \"multi_thread\"))]\n\
                 async fn t() {\n    let y = other().unwrap();\n}\n",
            )]);
            let violations = lint_unwrap(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert!(
                violations[0].snippet.contains("some_result()"),
                "only the production unwrap must be reported, got: {:?}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn allows_escape_hatch_comment() {
            let ws = tmp_workspace(&[(
                "crates/foo/src/lib.rs",
                "fn run() {\n    let x = lock.unwrap(); // allow-unwrap\n}\n",
            )]);
            let violations = lint_unwrap(&ws).unwrap();
            assert!(violations.is_empty());
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn skips_tests_directory() {
            let ws = tmp_workspace(&[(
                "crates/foo/tests/integration.rs",
                "fn run() {\n    let x = something().unwrap();\n}\n",
            )]);
            let violations = lint_unwrap(&ws).unwrap();
            assert!(violations.is_empty());
            fs::remove_dir_all(&ws).unwrap();
        }

        // Regression for rc-9z9h: an absolute-path .worktrees skip made the
        // scan vacuous when the workspace root itself lived inside a
        // worktree — every path matched, so nothing was scanned.
        #[test]
        fn scans_files_when_root_lives_inside_worktrees_dir() {
            let ws = tmp_workspace(&[(
                "crates/foo/src/lib.rs",
                "fn run() {\n    let x = something().unwrap();\n}\n",
            )]);
            // The fixture root must sit under a parent named exactly
            // `.worktrees`, mirroring <repo>/.worktrees/<name>.
            let parent = ws.parent().unwrap().join(".worktrees");
            fs::create_dir_all(&parent).unwrap();
            let nested = parent.join("wt");
            fs::rename(&ws, &nested).unwrap();

            let violations = lint_unwrap(&nested).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "root inside .worktrees must still scan its own files"
            );
            fs::remove_dir_all(&parent).unwrap();
        }

        #[test]
        fn detects_expect_in_production_code() {
            let ws = tmp_workspace(&[(
                "crates/foo/src/lib.rs",
                r#"fn run() { let x = val.expect("must exist"); }"#,
            )]);
            let violations = lint_unwrap(&ws).unwrap();
            assert_eq!(violations.len(), 1);
            assert!(violations[0].snippet.contains(".expect("));
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn skips_entire_cfg_test_mod_with_multiple_test_fns() {
            // Bug guard: nested #[test] attrs inside #[cfg(test)] mod must not
            // reset the scope tracker and leak production code into the skip zone.
            let ws = tmp_workspace(&[(
                "crates/foo/src/lib.rs",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a() { let x = v.unwrap(); }\n    #[test]\n    fn b() { let y = v.unwrap(); }\n}\n",
            )]);
            let violations = lint_unwrap(&ws).unwrap();
            assert!(
                violations.is_empty(),
                "cfg(test) block must be fully skipped: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn does_not_skip_production_code_after_test_function() {
            // Bug guard: production code that follows a #[test] fn must still be scanned.
            let ws = tmp_workspace(&[(
                "crates/foo/src/lib.rs",
                "fn prod() { val.unwrap() }\n\n#[test]\nfn test_it() { val.unwrap() }\n\nfn prod2() { val.unwrap() }\n",
            )]);
            let violations = lint_unwrap(&ws).unwrap();
            // prod() and prod2() should be flagged; test_it() should not
            assert_eq!(
                violations.len(),
                2,
                "expected 2 production violations: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn skips_tests_rs_files() {
            let ws = tmp_workspace(&[(
                "crates/foo/tests/integration.rs",
                "fn run() { something().unwrap(); }\n",
            )]);
            let violations = lint_unwrap(&ws).unwrap();
            assert!(violations.is_empty());
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn detects_unwrap_after_cfg_test_type_alias() {
            // Bug guard: #[cfg(test)] type Foo = Bar; sets pending_test_attr but
            // never opens a brace. The flag must be cleared so production code on
            // the next line is still scanned.
            let ws = tmp_workspace(&[(
                "crates/foo/src/lib.rs",
                "#[cfg(test)]\ntype TestAlias = i32;\nfn prod() { val.unwrap() }\n",
            )]);
            let violations = lint_unwrap(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "production unwrap after #[cfg(test)] type alias must be detected: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn ignores_braces_inside_string_literals_when_tracking_test_scope() {
            // Reproduces rc-4fs: a string literal with unbalanced braces
            // must NOT drift the test_scope_entry_depth counter.
            // The old scanner counted `}` inside "..." as real closing braces,
            // causing the #[cfg(test)] mod tests scope to exit prematurely,
            // flagging subsequent .expect() calls in test code as violations.
            // This test uses 9 closing braces to exceed the brace depth of 2
            // (mod tests { → fn helper { ), and has NO #[test] attribute on
            // the second function so it cannot re-enter the test scope.
            let src = "// rc-4fs regression\n\
                #[cfg(test)]\n\
                mod tests {\n\
                    fn helper_one() {\n\
                        let data = \"}}}\n}}}\n}}}\";\n\
                    }\n\n\
                    fn helper_two() {\n\
                        let v: Option<i32> = None;\n\
                        v.expect(\"should NOT be flagged - inside mod tests\");\n\
                    }\n\
                }\n";
            let violations = lint_unwrap_src(src, "test.rs");
            assert!(
                violations.is_empty(),
                "expected no violations (string literal braces should be ignored), \
                 got: {violations:?}"
            );
        }

        #[test]
        fn ignores_braces_inside_raw_strings_and_block_comments() {
            // rc-4fs extension: raw strings (r#"..."#) and block comments (/* ... */)
            // may also contain unbalanced braces and must NOT drift the counter.
            let src = "// rc-4fs regression\n\
                #[cfg(test)]\n\
                mod tests {\n\
                    fn helper_one() {\n\
                        let _x = r#\"raw string }}}}}}}\"#;\n\
                        /* block comment with }}} */\n\
                    }\n\n\
                    fn helper_two() {\n\
                        let v: Option<i32> = None;\n\
                        v.expect(\"should NOT be flagged - inside mod tests\");\n\
                    }\n\
                }\n";
            let violations = lint_unwrap_src(src, "test.rs");
            assert!(
                violations.is_empty(),
                "expected no violations (raw/block-comment braces should be ignored), \
                 got: {violations:?}"
            );
        }
    }

    #[cfg(test)]
    mod lint_glob_imports_tests {
        use super::*;
        use std::fs;
        use std::path::PathBuf;

        fn tmp_workspace(files: &[(&str, &str)]) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "xtask-glob-imports-test-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
            for (rel_path, content) in files {
                let full = dir.join(rel_path);
                fs::create_dir_all(full.parent().unwrap()).unwrap();
                fs::write(&full, content).unwrap();
            }
            dir
        }

        #[test]
        fn flags_simple_glob() {
            let violations = lint_glob_imports_src("use foo::*;\n", "src/lib.rs");
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert_eq!(violations[0].line, 1);
        }

        #[test]
        fn allows_super_glob_in_test() {
            let src = "#[cfg(test)]\nmod tests {\n    use super::*;\n}\n";
            let violations = lint_glob_imports_src(src, "src/lib.rs");
            assert!(violations.is_empty(), "got: {violations:?}");
        }

        #[test]
        fn allows_super_glob_anywhere() {
            let violations = lint_glob_imports_src("use super::*;\n", "src/lib.rs");
            assert!(violations.is_empty(), "got: {violations:?}");
        }

        #[test]
        fn allows_pub_use_reexport() {
            let violations = lint_glob_imports_src("pub use foo::*;\n", "src/lib.rs");
            assert!(violations.is_empty(), "got: {violations:?}");
        }

        #[test]
        fn allows_listed_prelude() {
            let violations =
                lint_glob_imports_src("use tracing_subscriber::prelude::*;\n", "src/lib.rs");
            assert!(violations.is_empty(), "got: {violations:?}");
        }

        #[test]
        fn flags_nonlisted_prelude() {
            let violations = lint_glob_imports_src("use some_other::prelude::*;\n", "src/lib.rs");
            assert_eq!(violations.len(), 1, "got: {violations:?}");
        }

        #[test]
        fn skips_test_file() {
            let ws = tmp_workspace(&[("crates/foo/tests/integration.rs", "use foo::*;\n")]);
            let violations = lint_glob_imports(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn handles_multiline_use() {
            let src = "use foo::{\n    bar::*,\n};\n";
            let violations = lint_glob_imports_src(src, "src/lib.rs");
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert_eq!(violations[0].line, 1);
        }

        #[test]
        fn flags_braced_glob() {
            let violations = lint_glob_imports_src("use foo::{*};\n", "src/lib.rs");
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert_eq!(violations[0].line, 1);
        }

        #[test]
        fn handles_multiline_with_commented_branch() {
            let src =
                "use foo::{\n    // bar::*,  // commented out\n    baz::*,\n};\nlet after = 1;\n";
            let violations = lint_glob_imports_src(src, "src/lib.rs");
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert_eq!(violations[0].line, 1);
            // The commented branch must not consume the following statement.
            // A second glob in the consumed statement would have produced
            // another violation; the count above already proves it did not.
        }

        #[test]
        fn handles_multiline_glob_inside_braces() {
            let src = "use foo::{\n    bar::*,\n    baz,\n};\n";
            let violations = lint_glob_imports_src(src, "src/lib.rs");
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert_eq!(violations[0].line, 1);
        }

        #[test]
        fn skips_use_with_only_specific_names() {
            let violations = lint_glob_imports_src("use foo::{Bar, Baz};\n", "src/lib.rs");
            assert!(violations.is_empty(), "got: {violations:?}");
        }

        #[test]
        fn ignores_commented_out_use() {
            let violations = lint_glob_imports_src("// use foo::*;\n", "src/lib.rs");
            assert!(violations.is_empty(), "got: {violations:?}");
        }

        #[test]
        fn handles_string_containing_use() {
            let inline = "let s = \"use foo::*;\";\n";
            assert!(
                lint_glob_imports_src(inline, "src/lib.rs").is_empty(),
                "inline string literal must not be scanned"
            );

            let raw = "let s = r#\"\nuse foo::*;\n\"#;\n";
            assert!(
                lint_glob_imports_src(raw, "src/lib.rs").is_empty(),
                "raw string literal must not be scanned"
            );
        }
    }

    #[cfg(test)]
    mod lint_secrets_tests {
        use super::*;
        use std::fs;
        use std::path::PathBuf;

        fn tmp_workspace_secrets(files: &[(&str, &str)]) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "xtask-secrets-test-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
            for (rel_path, content) in files {
                let full = dir.join(rel_path);
                fs::create_dir_all(full.parent().unwrap()).unwrap();
                fs::write(&full, content).unwrap();
            }
            fs::create_dir_all(dir.join("bridges")).unwrap();
            fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
            dir
        }

        #[test]
        fn detects_password_in_format_macro() {
            let ws = tmp_workspace_secrets(&[(
                "crates/foo/src/lib.rs",
                r#"fn log() { let msg = format!("connecting with password {}", self.password); }"#, // allow-secret
            )]);
            let violations = lint_secrets(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "expected 1 violation, got: {violations:?}"
            );
            assert!(violations[0].rule.contains("format macro"));
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn detects_token_in_tracing_macro() {
            let ws = tmp_workspace_secrets(&[(
                "crates/foo/src/lib.rs",
                r#"fn log() { warn!(token = %self.token, "auth failed"); }"#, // allow-secret
            )]);
            let violations = lint_secrets(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "expected 1 violation, got: {violations:?}"
            );
            assert!(violations[0].rule.contains("tracing macro"));
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn allows_escape_hatch_comment() {
            let ws = tmp_workspace_secrets(&[(
                "crates/foo/src/lib.rs",
                r#"fn test() { let msg = format!("password {}", "dummy"); } // allow-secret"#,
            )]);
            let violations = lint_secrets(&ws).unwrap();
            assert!(
                violations.is_empty(),
                "expected no violations, got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn clean_code_produces_no_violations() {
            let ws = tmp_workspace_secrets(&[(
                "crates/foo/src/lib.rs",
                r#"fn connect(url: &str) { info!(url = %url, "connecting"); }"#,
            )]);
            let violations = lint_secrets(&ws).unwrap();
            assert!(
                violations.is_empty(),
                "expected no violations, got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        // ---- rc-58aq regression tests: macro-span bounded detection ----

        // The original scanner's [^;]{0,300}? window used `;` as a practical
        // terminator, which fails for macros in expression-tail position (no
        // semicolon): the window leaked past the item boundary into adjacent
        // doc comments and matched keywords there. The syn-bounded scanner
        // must not reproduce that false positive.
        #[test]
        fn expression_tail_macro_does_not_leak_into_next_item() {
            let source = r#"fn f(mode: &str) -> Result<(), E> {
    g(mode).ok_or_else(|| {
        E::Msg(format!(
            "policy with {} requires configuration",
            mode
        ))
    })
}

/// Map the DSL credential-source list to the contract form.
fn next_item() {}"#;
            let ws = tmp_workspace_secrets(&[("crates/foo/src/lib.rs", source)]);
            let violations = lint_secrets(&ws).unwrap();
            assert!(
                violations.is_empty(),
                "keyword in a doc comment after an expression-tail format! must not fire: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        // Multiline awareness (the design goal of the original whole-file
        // regex) must be preserved: a keyword on any line inside the macro's
        // arguments is detected.
        #[test]
        fn multiline_macro_keyword_still_detected() {
            let source = "fn log(pw: &str) {\n    let msg = format!(\n        \"password={}\",\n        pw\n    );\n}\n"; // allow-secret
            let ws = tmp_workspace_secrets(&[("crates/foo/src/lib.rs", source)]);
            let violations = lint_secrets(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "multiline format! keyword must be detected: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        // A `;` INSIDE a string literal used to truncate the old scan window
        // (false negative). The syn-bounded scanner sees the whole argument
        // span regardless of punctuation inside literals.
        #[test]
        fn semicolon_inside_literal_does_not_truncate_detection() {
            let source = r#"fn s() { let msg = format!("import as m; m::secret"); }"#; // allow-secret
            let ws = tmp_workspace_secrets(&[("crates/foo/src/lib.rs", source)]);
            let violations = lint_secrets(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "keyword after a literal ';' inside the macro must be detected: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        // macro_rules! bodies are token streams the visitor does not enter;
        // the raw-regex safety net (with span containment) must keep
        // detecting keywords inside them.
        #[test]
        fn macro_rules_body_still_detected_via_safety_net() {
            let source = "macro_rules! leak {\n    () => {\n        let msg = format!(\"password {}\", pw);\n    };\n}\nfn use_it(pw: &str) { leak!(); }\n";
            let ws = tmp_workspace_secrets(&[("crates/foo/src/lib.rs", source)]);
            let violations = lint_secrets(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "keyword inside a macro_rules body must stay detected: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        // The escape hatch may sit on a statement-leading comment above the
        // macro start (e.g. above a `.get(format!(...))` chain line).
        #[test]
        fn escape_hatch_above_macro_start_suppresses() {
            let source = "fn send(q: &str) {\n    client\n        // allow-secret: token is the param name, not a credential\n        .get(format!(\"http://x/?token={q}\"))\n        .send();\n}\n";
            let ws = tmp_workspace_secrets(&[("crates/foo/src/lib.rs", source)]);
            let violations = lint_secrets(&ws).unwrap();
            assert!(
                violations.is_empty(),
                "hatch two lines above the macro start must suppress: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn detects_multiline_format_macro() {
            // Multiline macro calls must be caught even when the sensitive field
            // is on a different line than the macro invocation.
            let ws = tmp_workspace_secrets(&[(
                "crates/foo/src/lib.rs",
                "fn log() {\n    let msg = format!(\n        \"connecting with {}\",\n        self.password\n    );\n}\n", // allow-secret
            )]);
            let violations = lint_secrets(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "multiline format! must be caught: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn detects_tracing_shorthand_field() {
            // Shorthand tracing fields like info!(%auth_token) must be caught.
            let ws = tmp_workspace_secrets(&[(
                "crates/foo/src/lib.rs",
                r#"fn log() { info!(%auth_token, "authenticating"); }"#, // allow-secret
            )]);
            let violations = lint_secrets(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "shorthand %field must be caught: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn detects_bare_tracing_field() {
            // Bare tracing fields like info!(password, "msg") must be caught.
            let ws = tmp_workspace_secrets(&[(
                "crates/foo/src/lib.rs",
                r#"fn log() { info!(password, "msg"); }"#, // allow-secret
            )]);
            let violations = lint_secrets(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "bare field must be caught: {violations:?}"
            );
            assert!(violations[0].rule.contains("bare field"));
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn detects_expanded_credential_names() {
            // Expanded credential names like client_secret must be caught.
            let ws = tmp_workspace_secrets(&[(
                "crates/foo/src/lib.rs",
                r#"fn log() { format!("client_secret={}", s); }"#, // allow-secret
            )]);
            let violations = lint_secrets(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "client_secret in format! must be caught: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn test_lint_secrets_combines_sink_and_derive() {
            // One sink-pattern violation (format! password) in crates/foo/src/sink.rs
            // plus one credential-derive violation (manual-redaction struct + Debug)
            // in crates/bar/src/cred.rs. lint_secrets must surface BOTH.
            let ws = tmp_workspace_secrets(&[
                (
                    "crates/foo/src/sink.rs",
                    r#"fn log() { let msg = format!("password {}", self.password); }"#, // allow-secret
                ),
                (
                    "crates/bar/src/cred.rs",
                    "/// ADR-0051 credential boundary: manual-redaction\n#[derive(Debug)]\npub struct Cred { x: u32 }\n",
                ),
            ]);
            let violations = lint_secrets(&ws).unwrap();
            assert_eq!(
                violations.len(),
                2,
                "expected sink+derive = 2 violations, got: {violations:?}"
            );
            let rules: Vec<&str> = violations.iter().map(|v| v.rule.as_str()).collect();
            assert!(
                rules.iter().any(|r| r.contains("format macro")),
                "missing format-macro sink violation: {rules:?}"
            );
            assert!(
                rules
                    .iter()
                    .any(|r| r.contains("manual-redaction forbids Debug")),
                "missing credential-derive violation: {rules:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn test_lint_secrets_parse_failure_returns_err() {
            // A syntactically invalid .rs file under crates/**/src/ makes
            // lint_credential_derives return Err; lint_secrets must propagate
            // it as Err (hard-fail, not silently swallowed).
            let ws = tmp_workspace_secrets(&[("crates/foo/src/lib.rs", "struct Broken {\n")]);
            let res = lint_secrets(&ws);
            assert!(
                res.is_err(),
                "expected parse-failure Err, got Ok({:?})",
                res.as_ref().map(|v| v.len())
            );
            fs::remove_dir_all(&ws).unwrap();
        }
    }

    #[cfg(test)]
    mod lint_credential_derives_tests {
        use super::*;
        use std::fs;
        use std::path::PathBuf;

        fn tmp_workspace_cred(files: &[(&str, &str)]) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "xtask-cred-test-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap() // allow-unwrap
                    .subsec_nanos()
            ));
            for (rel_path, content) in files {
                let full = dir.join(rel_path);
                fs::create_dir_all(full.parent().unwrap()).unwrap(); // allow-unwrap
                fs::write(&full, content).unwrap(); // allow-unwrap
            }
            fs::create_dir_all(dir.join("bridges")).unwrap(); // allow-unwrap
            fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap(); // allow-unwrap
            dir
        }

        #[test]
        fn test_manual_redaction_debug_violation() {
            let src = "/// ADR-0051 credential boundary: manual-redaction\n#[derive(Debug)]\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert_eq!(
                v[0].rule,
                "credential-derive: manual-redaction forbids Debug"
            );
        }

        #[test]
        fn test_enum_manual_redaction_debug_violation() {
            // Exercises the Item::Enum arm of has_zeroizing_field,
            // check_credential_item, and item_has_cfg_test.
            let src = "/// ADR-0051 credential boundary: manual-redaction\n#[derive(Debug)]\npub enum Foo { A, B }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(v[0].rule.contains("manual-redaction forbids Debug"));
        }

        #[test]
        fn test_enum_zeroizing_without_classification() {
            // Exercises the Item::Enum arm of has_zeroizing_field by giving an
            // enum variant a Zeroizing field and no classification marker.
            let src = "pub enum Cred { Plain(String), Secret(Zeroizing<String>) }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(
                v[0].rule
                    .contains("Zeroizing field requires manual-redaction classification")
            );
        }

        #[test]
        fn test_qualified_derive_serialize_violation() {
            // Regression: `serde::Serialize` is a multi-segment path; the old
            // `meta.path.get_ident()` extraction silently dropped it.
            let src = "/// ADR-0051 credential boundary: redacting-wrapper\n#[derive(serde::Serialize)]\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(v[0].rule.contains("redacting-wrapper forbids Serialize"));
        }

        #[test]
        fn test_manual_redaction_serialize_violation() {
            let src = "/// ADR-0051 credential boundary: manual-redaction\n#[derive(Serialize)]\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(v[0].rule.contains("manual-redaction forbids Serialize"));
        }

        #[test]
        fn test_manual_redaction_clean() {
            let src = "/// ADR-0051 credential boundary: manual-redaction\n#[derive(Clone)]\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert!(v.is_empty(), "{v:?}");
        }

        #[test]
        fn test_manual_redaction_with_manual_impl_debug() {
            let src = "/// ADR-0051 credential boundary: manual-redaction\npub struct Foo { x: u32 }\nimpl std::fmt::Debug for Foo {\n    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, \"redacted\") }\n}\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert!(v.is_empty(), "{v:?}");
        }

        #[test]
        fn test_redacting_wrapper_debug_ok() {
            let src = "/// ADR-0051 credential boundary: redacting-wrapper\n#[derive(Debug)]\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert!(v.is_empty(), "{v:?}");
        }

        #[test]
        fn test_redacting_wrapper_serialize_violation() {
            let src = "/// ADR-0051 credential boundary: redacting-wrapper\n#[derive(Serialize)]\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(v[0].rule.contains("redacting-wrapper forbids Serialize"));
        }

        #[test]
        fn test_protocol_dto_serialize_ok() {
            let src = "/// ADR-0051 credential boundary: protocol-dto\n#[derive(Serialize)]\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert!(v.is_empty(), "{v:?}");
        }

        #[test]
        fn test_protocol_dto_debug_violation() {
            let src = "/// ADR-0051 credential boundary: protocol-dto\n#[derive(Debug)]\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(v[0].rule.contains("protocol-dto forbids Debug"));
        }

        #[test]
        fn test_zeroizing_without_classification() {
            let src = "pub struct Foo { value: Zeroizing<String> }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(
                v[0].rule
                    .contains("Zeroizing field requires manual-redaction classification")
            );
        }

        #[test]
        fn test_qualified_zeroizing_without_classification() {
            let src = "pub struct Foo { value: zeroize::Zeroizing<String> }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(
                v[0].rule
                    .contains("Zeroizing field requires manual-redaction classification")
            );
        }

        #[test]
        fn test_zeroizing_with_classification() {
            let src = "/// ADR-0051 credential boundary: manual-redaction\npub struct Foo { value: Zeroizing<String> }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert!(v.is_empty(), "{v:?}");
        }

        #[test]
        fn test_unannotated_no_zeroizing() {
            let src = "pub struct Foo { path: String }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert!(v.is_empty(), "{v:?}");
        }

        #[test]
        fn test_credential_suggesting_name_no_violation() {
            let src = "pub struct Foo { client_key_path: String }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert!(v.is_empty(), "{v:?}");
        }

        #[test]
        fn test_multiline_derive() {
            let src = "/// ADR-0051 credential boundary: manual-redaction\n#[derive(\n    Debug,\n    Clone,\n)]\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(v[0].rule.contains("manual-redaction forbids Debug"));
        }

        #[test]
        fn test_unknown_classification() {
            let src =
                "/// ADR-0051 credential boundary: unknown-value\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(v[0].rule.contains("unknown classification"));
        }

        #[test]
        fn test_malformed_classification() {
            let src = "/// ADR-0051 credential boundary:\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(v[0].rule.contains("malformed classification"));
        }

        #[test]
        fn test_conflicting_duplicate() {
            let src = "/// ADR-0051 credential boundary: manual-redaction\n/// ADR-0051 credential boundary: protocol-dto\npub struct Foo { x: u32 }\n";
            let v = lint_credential_derives_src(src, "t.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(v[0].rule.contains("conflicting duplicate classifications"));
        }

        #[test]
        fn test_parse_failure_returns_error() {
            let src = "struct Broken {";
            let res = lint_credential_derives_src(src, "t.rs");
            assert!(res.is_err(), "expected parse error, got: {res:?}");
        }

        #[test]
        fn test_violation_includes_file_and_line() {
            let src = "/// ADR-0051 credential boundary: manual-redaction\n#[derive(Debug)]\npub struct Foo {\n    x: u32,\n}\n";
            let v = lint_credential_derives_src(src, "my_file.rs").unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            assert_eq!(v[0].file, "my_file.rs");
            let expected_line = src
                .lines()
                .position(|l| l.contains("pub struct Foo"))
                .map(|i| i + 1)
                .unwrap(); // allow-unwrap
            assert_eq!(v[0].line, expected_line);
        }

        #[test]
        fn test_violations_present_exit_nonzero() {
            let ws = tmp_workspace_cred(&[(
                "crates/foo/src/lib.rs",
                "/// ADR-0051 credential boundary: manual-redaction\n#[derive(Debug)]\npub struct Foo { x: u32 }\n",
            )]);
            let v = lint_credential_derives(&ws).unwrap(); // allow-unwrap
            assert_eq!(v.len(), 1, "{v:?}");
            fs::remove_dir_all(&ws).unwrap(); // allow-unwrap
        }
    }

    #[cfg(test)]
    mod lint_log_levels_tests {
        use super::*;
        use std::fs;
        use std::path::PathBuf;

        fn tmp_workspace_log(files: &[(&str, &str)]) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "xtask-log-levels-test-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
            for (rel_path, content) in files {
                let full = dir.join(rel_path);
                fs::create_dir_all(full.parent().unwrap()).unwrap();
                fs::write(&full, content).unwrap();
            }
            fs::create_dir_all(dir.join("bridges")).unwrap();
            fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
            // Seed allowlist file (empty) so the lint doesn't error on missing path.
            let xtask = dir.join("scripts").join("xtask");
            fs::create_dir_all(&xtask).unwrap();
            fs::write(xtask.join("allowlist-log-levels.txt"), "# header\n").unwrap();
            dir
        }

        #[test]
        fn detects_unannotated_error_macro() {
            let ws =
                tmp_workspace_log(&[("crates/foo/src/lib.rs", "fn x() { error!(\"boom\"); }\n")]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1);
            assert!(violations[0].snippet.contains("error!"));
            fs::remove_dir_all(&ws).unwrap();
        }

        /// rc-kuxdm: the `log` step's `error!` arms are excluded symbol-bound
        /// (inside the LogProcessor / DynamicLog impls), NOT file-bound.
        #[test]
        fn log_step_error_arms_excluded_symbol_bound() {
            let ws = tmp_workspace_log(&[(
                "crates/camel-processor/src/log.rs",
                "impl Service<Exchange> for LogProcessor {\n\
                     fn call(&mut self) { error!(\"in processor\"); }\n\
                 }\n\
                 impl Service<Exchange> for DynamicLog {\n\
                     fn call(&mut self) { error!(\"in dynamic\"); }\n\
                 }\n\
                 fn other() { error!(\"outside impl\"); }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert!(violations[0].snippet.contains("outside impl"));
            fs::remove_dir_all(&ws).unwrap();
        }

        /// rc-kuxdm: the same impl text in another file is NOT excluded.
        #[test]
        fn log_step_exclusion_is_file_scoped() {
            let ws = tmp_workspace_log(&[(
                "crates/other/src/log.rs",
                "impl Service<Exchange> for LogProcessor {\n\
                     fn call(&mut self) { error!(\"elsewhere\"); }\n\
                 }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        /// Regression: production files often embed `#[cfg(test)] mod tests { ... }`
        /// with `error!()` inside. These MUST NOT be flagged — they're test scope.
        /// Ported from lint_unwrap's pending_test_attr logic.
        #[test]
        fn ignores_error_inside_cfg_test_mod_in_production_file() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn prod() { /* happy path */ }\n\
                 \n\
                 #[cfg(test)]\n\
                 mod tests {\n\
                     #[test]\n\
                     fn t() { error!(\"boom\"); }\n\
                 }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        /// `#[cfg_attr(test, tokio::test)]` opens test scope like a plain
        /// `#[tokio::test]` (rc-w8nra): the test's own `error!` is exempt,
        /// the production one above it is not.
        #[test]
        fn error_inside_cfg_attr_tokio_test_not_reported() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn prod() { error!(\"boom\"); }\n\
                 #[cfg_attr(test, tokio::test)]\n\
                 async fn t() { error!(\"in test scope\"); }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert!(violations[0].snippet.contains("boom"));
            fs::remove_dir_all(&ws).unwrap();
        }

        /// Adversarial (rc-0jdc2): a string literal with unbalanced closing
        /// braces inside a `cfg(test)` mod must NOT exit test scope early.
        /// The naive raw-character counter saw the three `}` in `"{}}}"`
        /// and left the mod, flagging the test's own `error!` as a spurious
        /// production violation.
        #[test]
        fn string_close_braces_in_test_mod_do_not_exit_scope() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "#[cfg(test)]\n\
                 mod tests {\n\
                     #[test]\n\
                     fn fmt_test() {\n\
                         let template = \"{}}}\";\n\
                         error!(\"in test scope\");\n\
                     }\n\
                 }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        /// Adversarial (rc-0jdc2): a `'}'` char literal at mod level inside
        /// `cfg(test)` drops the naive depth to the entry depth and exits
        /// the scope; a helper WITHOUT its own `#[test]` attribute (unwrap
        /// regression shape) then becomes a spurious production violation.
        #[test]
        fn char_literal_close_brace_in_test_mod_does_not_exit_scope() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "#[cfg(test)]\n\
                 mod tests {\n\
                     const CLOSE: char = '}';\n\
                     fn helper() { error!(\"in test scope\"); }\n\
                 }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        /// Adversarial (rc-0jdc2): a raw string containing braces inside a
        /// `cfg(test)` mod must not skew scope tracking. The helper has no
        /// `#[test]` attribute, so an early scope exit flags it directly.
        #[test]
        fn raw_string_braces_in_test_mod_do_not_exit_scope() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "#[cfg(test)]\n\
                 mod tests {\n\
                     const FMT: &str = r#\"}{\"#;\n\
                     fn helper() { error!(\"in test scope\"); }\n\
                 }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        /// Adversarial (rc-0jdc2): a `// {` comment inside a test fn adds
        /// phantom depth with the naive counter, so the mod never closes
        /// and every later production `error!` in the file is silently
        /// missed (fail-open).
        #[test]
        fn comment_open_brace_does_not_pin_test_scope_open() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "#[cfg(test)]\n\
                 mod tests {\n\
                     fn t() {\n\
                         // {\n\
                         error!(\"in test scope\");\n\
                     }\n\
                 }\n\
                 \n\
                 fn prod() {\n\
                     error!(\"real production issue\");\n\
                 }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert!(violations[0].snippet.contains("real production issue"));
            fs::remove_dir_all(&ws).unwrap();
        }

        /// Adversarial (rc-0jdc2): a `// }` comment at mod level inside
        /// `cfg(test)` exits the scope early with the naive counter; the
        /// test's own `error!` becomes a spurious production violation.
        #[test]
        fn comment_close_brace_in_test_mod_does_not_exit_scope() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "#[cfg(test)]\n\
                 mod tests {\n\
                     // }\n\
                     fn t() { error!(\"in test scope\"); }\n\
                 }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        /// Adversarial (rc-0jdc2): a string literal with an unbalanced
        /// OPEN brace inside a test mod pins the scope open with the naive
        /// counter (fail-open): the production `error!` after the mod is
        /// silently missed.
        #[test]
        fn string_open_brace_does_not_pin_test_scope_open() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "#[cfg(test)]\n\
                 mod tests {\n\
                     const S: &str = \"{\";\n\
                     fn t() { error!(\"in test scope\"); }\n\
                 }\n\
                 \n\
                 fn prod() { error!(\"real production issue\"); }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert!(violations[0].snippet.contains("real production issue"));
            fs::remove_dir_all(&ws).unwrap();
        }

        /// Control (rc-0jdc2): real braces in a closed `cfg(test)` mod
        /// still hand scope back — the production `error!` after the mod
        /// must keep being flagged. Guards against an over-broad port.
        #[test]
        fn real_braces_still_exit_test_scope_and_flag_after() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "#[cfg(test)]\n\
                 mod tests {\n\
                     fn t() { error!(\"in test scope\"); }\n\
                 }\n\
                 \n\
                 fn prod() { error!(\"real production issue\"); }\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got: {violations:?}");
            assert!(violations[0].snippet.contains("real production issue"));
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn accepts_system_broken_annotation() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x() {\n    // log-policy: system-broken\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn rejects_outside_contract_without_replacement_signal() {
            // Formerly accepted as a skeleton; now outside-contract requires
            // an adjacent replacement signal (Task 4).
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x() {\n    // log-policy: outside-contract\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1);
            assert!(violations[0].snippet.contains("outside-contract"));
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn rejects_handler_owned_with_error_macro() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x() {\n    // log-policy: handler-owned\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1);
            assert!(violations[0].snippet.contains("handler-owned"));
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn rejects_unknown_annotation_kind() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x() {\n    // log-policy: made-up\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1);
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn outside_contract_accepted_with_increment_errors() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x(metrics: &dyn MetricsCollector) {\n    metrics.increment_errors(\"route\", \"b-prime:sql:on-consume\");\n    // log-policy: outside-contract\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn outside_contract_accepted_with_force_unhealthy() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x(reg: &HealthCheckRegistry) {\n    reg.force_unhealthy_for_route(\"r\", \"endpoint-creation\", \"e\");\n    // log-policy: outside-contract\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn outside_contract_accepted_with_bridged_guard() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x(bridged: bool) {\n    if !bridged {\n        // log-policy: outside-contract\n        error!(\"boom\");\n    }\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn outside_contract_rejected_without_replacement() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x() {\n    // log-policy: outside-contract\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1);
            assert!(violations[0].snippet.contains("outside-contract"));
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn outside_contract_rejects_invalid_label_format() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x(metrics: &dyn MetricsCollector) {\n    metrics.increment_errors(\"route\", \"on-consume\");\n    // log-policy: outside-contract\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1);
            assert!(violations[0].snippet.contains("label"));
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn outside_contract_accepts_b_prime_label() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x(metrics: &dyn MetricsCollector) {\n    metrics.increment_errors(\"route\", \"b-prime:sql:on-consume\");\n    // log-policy: outside-contract\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn outside_contract_accepts_e_label() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x(metrics: &dyn MetricsCollector) {\n    metrics.increment_errors(\"route\", \"e:grpc:accept\");\n    // log-policy: outside-contract\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn outside_contract_accepts_g_label() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x(metrics: &dyn MetricsCollector) {\n    metrics.increment_errors(\"route\", \"g:http:endpoint-create\");\n    // log-policy: outside-contract\n    error!(\"boom\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn ignores_legacy_increment_errors_labels_outside_log_policy() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x(metrics: &dyn MetricsCollector) {\n    metrics.increment_errors(\"route\", \"timeout\");\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn allowlist_skips_listed_file_line() {
            let ws =
                tmp_workspace_log(&[("crates/foo/src/lib.rs", "fn x() { error!(\"boom\"); }\n")]);
            fs::create_dir_all(ws.join("scripts").join("xtask")).unwrap();
            fs::write(
                ws.join("scripts").join("xtask").join("allowlist-log-levels.txt"),
                "# allowlist for log-level lint (see ADR-0012)\n# format: <relative path>:<line>\ncrates/foo/src/lib.rs:1\n",
            ).unwrap();
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn inline_allow_escape_skips_violation() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x() {\n    // TODO(ADR-0012-e-metrics): via bd rc-test\n    error!(\"boom\"); // allow-log-levels\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        /// Regression for second-expert review Q2: every inline escape MUST
        /// carry a TODO(ADR-0012-...) marker with a bd id.
        #[test]
        fn inline_escape_without_todo_marker_is_violation() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x() { error!(\"boom\"); } // allow-log-levels\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1);
            assert!(
                violations[0].snippet.contains("TODO(ADR-0012-"),
                "got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn inline_escape_with_todo_marker_and_bd_id_accepted() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x() {\n    // TODO(ADR-0012-e-metrics): wire increment_errors via bd rc-test\n    error!(\"boom\"); // allow-log-levels\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert!(violations.is_empty(), "got: {violations:?}");
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn inline_escape_with_todo_but_no_bd_id_is_violation() {
            let ws = tmp_workspace_log(&[(
                "crates/foo/src/lib.rs",
                "fn x() {\n    // TODO(ADR-0012-e-metrics): wire increment_errors someday\n    error!(\"boom\"); // allow-log-levels\n}\n",
            )]);
            let violations = lint_log_levels(&ws).unwrap();
            assert_eq!(violations.len(), 1);
            assert!(
                violations[0].snippet.contains("bd <id>"),
                "got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        /// Regression: the lint's own source under `scripts/xtask/` MUST be
        /// excluded from the inline-escape counter. Otherwise the lint
        /// self-reports its doc comments, regex definitions, error messages,
        /// and test fixtures as escapes (13+ mentions of `// allow-log-levels`
        /// in scripts/xtask/src/main.rs alone). ADR-0012 applies to component
        /// code under `crates/` and `examples/`, not to meta-tooling.
        #[test]
        fn inline_escape_counter_ignores_scripts_xtask_self_references() {
            let ws =
                tmp_workspace_log(&[("crates/foo/src/lib.rs", "fn x() { error!(\"boom\"); }\n")]);
            // Simulate the lint's own source file with multiple self-references
            // (doc comments + string literals + regex definition, exactly as
            // the real scripts/xtask/src/main.rs contains).
            let xtask_src = ws.join("scripts").join("xtask").join("src");
            fs::create_dir_all(&xtask_src).unwrap();
            fs::write(
                xtask_src.join("main.rs"),
                "//! doc comment mentioning // allow-log-levels\n\
                 fn count() {\n\
                 \x20   let re = regex::Regex::new(r\"//\\s*allow-log-levels\").unwrap();\n\
                 \x20   let fixture = \"error!(); // allow-log-levels\";\n\
                 }\n",
            )
            .unwrap();
            // Must NOT error: the 3 self-references in scripts/xtask/src/main.rs
            // are excluded by the scripts/ path-component filter.
            let violations = lint_log_levels(&ws).unwrap();
            // crates/foo/src/lib.rs has an unannotated error!() → 1 violation.
            // The 3 self-references in scripts/xtask/src/main.rs are NOT counted.
            assert_eq!(
                violations.len(),
                1,
                "scripts/xtask/ self-references must not be counted as inline escapes: got {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }
    }

    mod publish_index_lag {
        use super::*;

        #[test]
        fn detects_version_selection_failure() {
            let stderr = "error: failed to prepare local package for uploading\n\n\
                          Caused by:\n\
                          \x20 failed to select a version for the requirement `camel-component-wasm = \"=0.32.0\"`\n\
                          \x20 candidate versions found which didn't match: 0.31.0, 0.30.0, 0.29.0, ...\n\
                          \x20 location searched: crates.io index\n";
            assert!(
                is_registry_index_lag(stderr),
                "the v0.32.0 camel-cli failure must classify as registry index lag"
            );
        }

        #[test]
        fn ignores_non_lag_failures() {
            assert!(!is_registry_index_lag(
                "error: failed to publish to registry at https://crates.io/api/v1/crates/new"
            ));
            assert!(!is_registry_index_lag(
                "error: api errors (status 403 Forbidden): this crate exists but you don't seem to be an owner"
            ));
            assert!(!is_registry_index_lag(""));
        }

        #[test]
        fn index_lag_budget_is_ten_attempts() {
            // rc-c9jdw: 5 attempts at 60 s aborted the v0.71.0 release while
            // the sparse index was still serving a stale edge. The budget
            // pins at 10 attempts (ten minutes at 60 s apart).
            assert_eq!(INDEX_LAG_RETRIES, 10, "index-lag retry budget");
            assert_eq!(
                INDEX_LAG_DELAY_SECS, 60,
                "seconds between index-lag retries"
            );
        }
    }

    mod dependency_extraction {
        use super::*;

        #[test]
        fn includes_dev_dependencies() {
            // Reproduces the v0.13.0 release failure: camel-platform-kubernetes
            // only declares camel-core under [dev-dependencies], so the old
            // extractor missed it and the publish order was wrong.
            let cargo_toml = r#"
[package]
name = "camel-platform-kubernetes"

[dependencies]
camel-api = { workspace = true }

[dev-dependencies]
camel-core = { workspace = true }
"#;
            let deps = extract_normal_camel_deps(cargo_toml);
            assert!(deps.contains(&"camel-api".to_string()));
            assert!(
                deps.contains(&"camel-core".to_string()),
                "dev-dependencies must be included in publish order: got {deps:?}"
            );
        }

        #[test]
        fn includes_build_dependencies() {
            let cargo_toml = r#"
[package]
name = "camel-foo"

[dependencies]
camel-api = { workspace = true }

[build-dependencies]
camel-bean-macros = { workspace = true }
"#;
            let deps = extract_normal_camel_deps(cargo_toml);
            assert!(deps.contains(&"camel-api".to_string()));
            assert!(deps.contains(&"camel-bean-macros".to_string()));
        }

        #[test]
        fn includes_target_specific_dependencies() {
            let cargo_toml = r#"
[package]
name = "camel-foo"

[target.'cfg(unix)'.dependencies]
camel-core = { workspace = true }

[target.'cfg(windows)'.dev-dependencies]
camel-api = { workspace = true }
"#;
            let deps = extract_normal_camel_deps(cargo_toml);
            assert!(deps.contains(&"camel-core".to_string()));
            assert!(deps.contains(&"camel-api".to_string()));
        }

        #[test]
        fn ignores_unknown_sections() {
            let cargo_toml = r#"
[package]
name = "camel-foo"

[dependencies]
camel-core = { workspace = true }

[lints]
workspace = true

[features]
default = ["camel-api"]
"#;
            let deps = extract_normal_camel_deps(cargo_toml);
            assert_eq!(deps, vec!["camel-core"]);
        }

        #[test]
        fn deduplicates_dependencies() {
            let cargo_toml = r#"
[package]
name = "camel-foo"

[dependencies]
camel-core = { workspace = true }

[dev-dependencies]
camel-core = { workspace = true }
"#;
            let deps = extract_normal_camel_deps(cargo_toml);
            assert_eq!(deps.len(), 1);
            assert_eq!(deps[0], "camel-core");
        }

        #[test]
        fn is_dependency_section_classifies_headers() {
            assert!(is_dependency_section("[dependencies]"));
            assert!(is_dependency_section("[dev-dependencies]"));
            assert!(is_dependency_section("[build-dependencies]"));
            assert!(is_dependency_section("[target.'cfg(unix)'.dependencies]"));
            assert!(is_dependency_section(
                "[target.\"cfg(unix)\".dev-dependencies]"
            ));
            assert!(is_dependency_section(
                "[target.x86_64-pc-windows-msvc.build-dependencies]"
            ));

            assert!(!is_dependency_section("[package]"));
            assert!(!is_dependency_section("[features]"));
            assert!(!is_dependency_section("[lints]"));
            assert!(!is_dependency_section("[target.'cfg(unix)']"));
            // Bare `[target]` table header (no nested dep section) must not match.
            assert!(!is_dependency_section("[target]"));
        }
    }

    mod publish_order_scc_tests {
        use super::*;

        /// Build a publishable `WorkspaceCrate` with the given camel-* normal
        /// and weak (dev/build) deps. Paths are synthetic — these fixtures
        /// never touch disk.
        fn wc(name: &str, normal: &[&str], weak: &[&str]) -> WorkspaceCrate {
            WorkspaceCrate {
                name: name.to_string(),
                path: format!("crates/{name}"),
                normal_deps: normal.iter().map(|s| s.to_string()).collect(),
                weak_deps: weak.iter().map(|s| s.to_string()).collect(),
                publish: true,
            }
        }

        #[test]
        fn tarjan_identifies_nontrivial_scc() {
            // 0 → 1 → 2 → 0  (one 3-node cycle).
            let adj: Vec<Vec<(usize, EdgeKind)>> = vec![
                vec![(1, EdgeKind::Normal)],
                vec![(2, EdgeKind::Normal)],
                vec![(0, EdgeKind::Normal)],
            ];
            let sccs = tarjan_scc(&adj);
            let big: Vec<&Vec<usize>> = sccs.iter().filter(|s| s.len() == 3).collect();
            assert_eq!(
                big.len(),
                1,
                "expected exactly one size-3 SCC, got {sccs:?}"
            );
            let mut members = big[0].clone();
            members.sort();
            assert_eq!(members, vec![0, 1, 2]);
        }

        #[test]
        fn acyclic_weak_graph_breaks_zero_edges() {
            // A --weak--> B --weak--> C, no back path: no cycle, no break.
            let crates = vec![
                wc("camel-a", &[], &["camel-b"]),
                wc("camel-b", &[], &["camel-c"]),
                wc("camel-c", &[], &[]),
            ];
            let (sorted, no_verify, broken) = compute_publish_order(crates).expect("acyclic");
            assert!(
                broken.is_empty(),
                "no weak edge should be broken: {broken:?}"
            );
            assert!(no_verify.is_empty(), "no_verify must be empty");
            assert_eq!(
                sorted.len(),
                3,
                "all three crates must be scheduled: only {sorted:?}"
            );
        }

        #[test]
        fn deterministic_lexicographic_edge_selection() {
            // SCC {a, b, c}: a --weak--> c, b --weak--> c, c --normal--> {a, b}.
            // Two candidate breakable intra-SCC weak edges with holders "a"
            // and "b"; the lexicographically smaller holder ("a") must be
            // chosen first.
            let crates = vec![
                wc("camel-a", &[], &["camel-c"]),
                wc("camel-b", &[], &["camel-c"]),
                wc("camel-c", &["camel-a", "camel-b"], &[]),
            ];
            let (_sorted, no_verify, broken) = compute_publish_order(crates).expect("breakable");
            // The {a,b,c} SCC needs TWO breaks (a→c then b→c): breaking a→c
            // leaves {b,c} as a non-trivial SCC, which the recompute pass must
            // catch. Asserting the full 2-edge sequence exercises both the
            // lexicographic first pick AND the recompute-after-break contract.
            assert_eq!(
                broken.len(),
                2,
                "expected exactly two breaks (recompute catches {{b,c}}): {broken:?}"
            );
            assert_eq!(
                broken[0].0, "camel-a",
                "first break holder must be lexicographically-smallest camel-a, not {:?}",
                broken[0].0
            );
            assert_eq!(
                broken[1].0, "camel-b",
                "second break holder must be camel-b after recompute, not {:?}",
                broken[1].0
            );
            assert!(no_verify.contains("camel-a") && no_verify.contains("camel-b"));
        }

        #[test]
        fn recompute_scc_after_each_break() {
            // Two independent cycles: {p,q} and {r,s}. Each needs exactly one
            // weak-edge break. The old greedy loop fabricated phantom edges;
            // SCC-gating must break exactly 2 and no third.
            let crates = vec![
                wc("camel-p", &[], &["camel-q"]),
                wc("camel-q", &["camel-p"], &[]),
                wc("camel-r", &[], &["camel-s"]),
                wc("camel-s", &["camel-r"], &[]),
            ];
            let (sorted, _no_verify, broken) = compute_publish_order(crates).expect("breakable");
            assert_eq!(
                broken.len(),
                2,
                "exactly two real edges must break, no phantom: {broken:?}"
            );
            assert_eq!(sorted.len(), 4, "all four crates must be scheduled");
        }

        #[test]
        fn hard_normal_only_cycle_errors() {
            // a --normal--> b --normal--> a, no weak edge to break.
            let crates = vec![
                wc("camel-a", &["camel-b"], &[]),
                wc("camel-b", &["camel-a"], &[]),
            ];
            let err = compute_publish_order(crates).unwrap_err();
            assert!(
                err.contains("dependency cycles"),
                "hard normal-only cycle must error with 'dependency cycles', got: {err}"
            );
        }

        /// Build a tempdir workspace with the given `crates/*/Cargo.toml`
        /// files. Creates `bridges/` and root `Cargo.toml` sentinels so
        /// `resolve_publish_order` can crawl the workspace.
        fn tmp_ws(crates: &[(&str, &str)]) -> std::path::PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "xtask-show-cycles-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
            std::fs::create_dir_all(dir.join("bridges")).unwrap();
            std::fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
            for (rel_path, content) in crates {
                let full = dir.join(rel_path);
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::fs::write(&full, content).unwrap();
            }
            dir
        }

        #[test]
        fn show_cycles_formats_holder_first() {
            // camel-a --dev-dep--> camel-b, camel-b --normal-dep--> camel-a.
            // The cycle is closed by a → b (weak), so a is the holder.
            let ws = tmp_ws(&[
                (
                    "crates/camel-a/Cargo.toml",
                    "[package]\nname = \"camel-a\"\nversion = \"0.1.0\"\n\n[dev-dependencies]\ncamel-b = \"0.1.0\"\n",
                ),
                (
                    "crates/camel-b/Cargo.toml",
                    "[package]\nname = \"camel-b\"\nversion = \"0.1.0\"\n\n[dependencies]\ncamel-a = \"0.1.0\"\n",
                ),
            ]);
            let mut buf: Vec<u8> = Vec::new();
            show_cycles(&ws, &mut buf).unwrap();
            let out = String::from_utf8(buf).unwrap();
            assert!(
                out.contains("no_verify set: 1 crate(s)"),
                "expected no_verify header, got:\n{out}"
            );
            assert!(
                out.contains("  camel-a\n"),
                "expected camel-a listed as holder, got:\n{out}"
            );
            assert!(
                out.contains("camel-a --dev/build-dep--> camel-b"),
                "expected edge line with holder first, got:\n{out}"
            );
            std::fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn show_cycles_clean_graph() {
            // camel-a --normal--> camel-b (acyclic, no dev-dep).
            let ws = tmp_ws(&[
                (
                    "crates/camel-a/Cargo.toml",
                    "[package]\nname = \"camel-a\"\nversion = \"0.1.0\"\n\n[dependencies]\ncamel-b = \"0.1.0\"\n",
                ),
                (
                    "crates/camel-b/Cargo.toml",
                    "[package]\nname = \"camel-b\"\nversion = \"0.1.0\"\n",
                ),
            ]);
            let mut buf: Vec<u8> = Vec::new();
            show_cycles(&ws, &mut buf).unwrap();
            let out = String::from_utf8(buf).unwrap();
            assert!(
                out.contains("no_verify set: 0 crate(s)"),
                "expected empty no_verify, got:\n{out}"
            );
            assert!(
                out.contains("broken weak edges:\n"),
                "expected broken weak edges section, got:\n{out}"
            );
            // No edge line should follow — just the empty newline.
            let after_header = out.split("broken weak edges:\n").nth(1).unwrap();
            // show_cycles prints a newline for empty broken
            assert!(
                after_header.trim().is_empty(),
                "expected zero edge lines after broken header, got: '{after_header}'"
            );
            std::fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn lint_fails_when_no_verify_nonempty() {
            // camel-a --dev-dep--> camel-b, camel-b --normal-dep--> camel-a.
            // Cycle closed by a's weak edge; a is the holder.
            let ws = tmp_ws(&[
                (
                    "crates/camel-a/Cargo.toml",
                    "[package]\nname = \"camel-a\"\nversion = \"0.1.0\"\n\n[dev-dependencies]\ncamel-b = \"0.1.0\"\n",
                ),
                (
                    "crates/camel-b/Cargo.toml",
                    "[package]\nname = \"camel-b\"\nversion = \"0.1.0\"\n\n[dependencies]\ncamel-a = \"0.1.0\"\n",
                ),
            ]);
            let err = lint_publish_cycles(&ws).unwrap_err();
            assert!(
                err.contains("camel-a --dev/build-dep--> camel-b"),
                "lint error must name holder + edge, got: {err}"
            );
            assert!(
                err.contains("camel-a"),
                "lint error must mention holder camel-a, got: {err}"
            );
            std::fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn lint_passes_on_clean_graph() {
            // camel-a --normal--> camel-b (acyclic, no dev-dep),
            // camel-test is not a dependency of either.
            let ws = tmp_ws(&[
                (
                    "crates/camel-a/Cargo.toml",
                    "[package]\nname = \"camel-a\"\nversion = \"0.1.0\"\n\n[dependencies]\ncamel-b = \"0.1.0\"\n",
                ),
                (
                    "crates/camel-b/Cargo.toml",
                    "[package]\nname = \"camel-b\"\nversion = \"0.1.0\"\n",
                ),
            ]);
            lint_publish_cycles(&ws).expect("clean graph must return Ok(())");
            std::fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn lint_fails_on_camel_test_dependent() {
            // Publishable crate camel-x declares camel-test as a dev-dep.
            let ws = tmp_ws(&[(
                "crates/camel-x/Cargo.toml",
                "[package]\nname = \"camel-x\"\nversion = \"0.1.0\"\n\n[dev-dependencies]\ncamel-test = { workspace = true }\n",
            )]);
            let err = lint_publish_cycles(&ws).unwrap_err();
            assert!(
                err.contains("camel-x")
                    && err.contains("camel-test")
                    && err.contains("dev-dependencies"),
                "lint error must name crate camel-x + camel-test + dev-dependencies, got: {err}"
            );
            std::fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn lint_and_show_cycles_report_identical_set() {
            // Shared cycle fixture: camel-p --dev-dep--> camel-q --normal--> camel-p.
            // Both lint and show_cycles must report the same no_verify holder set.
            let ws = tmp_ws(&[
                (
                    "crates/camel-p/Cargo.toml",
                    "[package]\nname = \"camel-p\"\nversion = \"0.1.0\"\n\n[dev-dependencies]\ncamel-q = \"0.1.0\"\n",
                ),
                (
                    "crates/camel-q/Cargo.toml",
                    "[package]\nname = \"camel-q\"\nversion = \"0.1.0\"\n\n[dependencies]\ncamel-p = \"0.1.0\"\n",
                ),
            ]);

            let (_, no_verify, _) = resolve_publish_order(&ws).unwrap();
            assert!(
                no_verify.contains("camel-p"),
                "expected camel-p in no_verify: {no_verify:?}"
            );

            let lint_err = lint_publish_cycles(&ws).unwrap_err();
            for holder in &no_verify {
                assert!(
                    lint_err.contains(holder.as_str()),
                    "lint error must name holder {holder}, got: {lint_err}"
                );
            }
            std::fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn lint_asserts_camel_test_remains_publishable() {
            // Read the real camel-test manifest and assert publish is NOT false.
            let ws_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .to_path_buf();
            let manifest =
                std::fs::read_to_string(ws_root.join("crates/camel-test/Cargo.toml")).unwrap();
            assert!(
                is_publishable_crate(&manifest),
                "camel-test must remain publishable (publish = false must not be set)"
            );
        }

        #[test]
        fn publish_crates_fail_closed_on_no_verify() {
            let no_verify: std::collections::HashSet<String> =
                ["camel-a".to_string()].into_iter().collect();
            let broken = vec![("camel-a".to_string(), "camel-b".to_string())];
            let err = check_no_publish_cycles(&no_verify, &broken).unwrap_err();
            assert!(
                err.contains("camel-a --dev/build-dep--> camel-b"),
                "error must name holder + edge, got: {err}"
            );
            assert!(
                err.contains("camel-a"),
                "error must mention holder, got: {err}"
            );
        }

        #[test]
        fn publish_crates_pass_when_no_cycle() {
            let no_verify: std::collections::HashSet<String> = std::collections::HashSet::new();
            let broken: Vec<(String, String)> = vec![];
            check_no_publish_cycles(&no_verify, &broken)
                .expect("empty no_verify must return Ok(())");
        }

        #[test]
        fn description_inline_present_is_ok() {
            let toml = "[package]\nname = \"camel-x\"\ndescription = \"does a thing\"\n";
            assert!(crate_has_description(toml, false));
        }

        #[test]
        fn description_missing_is_rejected() {
            let toml = "[package]\nname = \"camel-x\"\nversion.workspace = true\n";
            assert!(!crate_has_description(toml, false));
        }

        #[test]
        fn description_empty_string_is_rejected() {
            let toml = "[package]\nname = \"camel-x\"\ndescription = \"\"\n";
            assert!(!crate_has_description(toml, false));
        }

        #[test]
        fn description_workspace_inherit_requires_workspace_definition() {
            let toml = "[package]\nname = \"camel-x\"\ndescription.workspace = true\n";
            assert!(!crate_has_description(toml, false));
            assert!(crate_has_description(toml, true));
        }

        #[test]
        fn description_only_counts_in_package_section() {
            // A description under some other table must not satisfy the gate.
            let toml = "[package]\nname = \"camel-x\"\n\n[dependencies]\ndescription = \"nope\"\n";
            assert!(!crate_has_description(toml, false));
        }

        #[test]
        fn camel_lint_manifest_now_has_description() {
            // Regression guard for the v0.28.0 publish failure: camel-lint
            // shipped without a description and crates.io rejected it.
            let ws_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .find(|p| p.join("crates/camel-lint/Cargo.toml").exists())
                .expect("workspace root with crates/camel-lint")
                .to_path_buf();
            let manifest =
                std::fs::read_to_string(ws_root.join("crates/camel-lint/Cargo.toml")).unwrap();
            let ws_has = workspace_defines_description(&ws_root).unwrap();
            assert!(
                crate_has_description(&manifest, ws_has),
                "camel-lint must declare a description to be publishable"
            );
        }

        #[test]
        fn all_publishable_crates_have_description() {
            // Full-workspace guard: mirrors the publish-time preflight so the
            // whole class of "missing metadata" publish failures is caught by
            // `cargo test` and CI, not by an aborted release.
            let ws_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .find(|p| p.join("Cargo.toml").exists() && p.join("crates").exists())
                .expect("workspace root")
                .to_path_buf();
            let (sorted, _, _) = resolve_publish_order(&ws_root).unwrap();
            check_publishable_metadata(&ws_root, &sorted)
                .expect("every publishable crate must declare a description");
        }
    }

    mod lint_non_exhaustive {
        use super::*;

        #[test]
        fn lint_passes_enum_with_non_exhaustive() {
            let src = "#[non_exhaustive]\npub enum E { A }\n";
            let v = lint_non_exhaustive_src(src, "test.rs");
            assert!(v.is_empty(), "expected no violations, got {v:?}");
        }

        #[test]
        fn lint_fails_enum_without_attribute_or_note() {
            let src = "pub enum E { A }\n";
            let v = lint_non_exhaustive_src(src, "test.rs");
            assert_eq!(v.len(), 1, "expected 1 violation, got {v:?}");
            assert_eq!(v[0].file, "test.rs");
            assert_eq!(v[0].line, 1);
        }

        #[test]
        fn lint_passes_enum_with_valid_exception_note() {
            let src = "/// exhaustive-by-contract: closed set is the contract\npub enum E { A }\n";
            let v = lint_non_exhaustive_src(src, "test.rs");
            assert!(v.is_empty(), "expected no violations, got {v:?}");
        }

        #[test]
        fn lint_rejects_plain_comment_marker() {
            let src = "// exhaustive-by-contract: foo\npub enum E { A }\n";
            let v = lint_non_exhaustive_src(src, "test.rs");
            assert_eq!(
                v.len(),
                1,
                "plain `//` comment must NOT satisfy the rule, got {v:?}"
            );
            assert_eq!(v[0].line, 2);
        }

        #[test]
        fn lint_rejects_empty_rationale() {
            let src = "/// exhaustive-by-contract:\npub enum E { A }\n";
            let v = lint_non_exhaustive_src(src, "test.rs");
            assert_eq!(
                v.len(),
                1,
                "empty rationale after the colon must NOT satisfy, got {v:?}"
            );
            assert_eq!(v[0].line, 2);
        }

        #[test]
        fn lint_ignores_non_pub_enum() {
            let src = "enum Internal { A }\n";
            let v = lint_non_exhaustive_src(src, "test.rs");
            assert!(
                v.is_empty(),
                "non-pub enum is not released contract surface, got {v:?}"
            );
        }

        #[test]
        fn lint_rejects_detached_marker() {
            let src = "/// exhaustive-by-contract: closed set\n\npub enum E { A }\n";
            let v = lint_non_exhaustive_src(src, "test.rs");
            assert_eq!(
                v.len(),
                1,
                "blank line between rustdoc and enum detaches the note, got {v:?}"
            );
            assert_eq!(v[0].line, 3);
        }
    }

    #[cfg(test)]
    mod lint_ignore_tests {
        use super::*;
        use std::fs;
        use std::path::PathBuf;

        /// Build a temp workspace containing the given relative-path files and
        /// seed `scripts/xtask/allowlist-ignore.txt` (empty) so the lint does
        /// not error on the missing path. Returns the workspace root.
        fn tmp_workspace_ignore(files: &[(&str, &str)], allowlist: &[&str]) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "xtask-ignore-test-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
            for (rel_path, content) in files {
                let full = dir.join(rel_path);
                fs::create_dir_all(full.parent().unwrap()).unwrap();
                fs::write(&full, content).unwrap();
            }
            fs::create_dir_all(dir.join("bridges")).unwrap();
            fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
            let xtask = dir.join("scripts").join("xtask");
            fs::create_dir_all(&xtask).unwrap();
            let mut allowlist_contents =
                String::from("# allowlist for ignore-test lint (see ADR-0054)\n");
            for entry in allowlist {
                allowlist_contents.push_str(entry);
                allowlist_contents.push('\n');
            }
            fs::write(xtask.join("allowlist-ignore.txt"), allowlist_contents).unwrap();
            dir
        }

        // ----- per-attribute validation -----

        #[test]
        fn bare_ignore_is_violation() {
            let ws = tmp_workspace_ignore(
                &[("crates/foo/src/lib.rs", "#[ignore]\n#[test]\nfn foo() {}\n")],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "expected 1 violation, got {violations:?}"
            );
            assert!(
                violations[0].snippet.contains("ignore:missing-reason"),
                "expected `ignore:missing-reason` in snippet, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn valid_requires_pre_built_passes() {
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/components/camel-component-wasm/tests/foo.rs",
                    r#"#[ignore = "requires pre-built guest wasm"]
#[test]
fn foo() {}
"#,
                )],
                &["crates/components/camel-component-wasm/tests/foo.rs"],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert!(
                violations.is_empty(),
                "valid allowlisted `requires pre-built` must pass, got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn valid_slow_test_passes() {
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    r#"#[ignore = "slow test: file polling"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert!(
                violations.is_empty(),
                "valid `slow test:` must pass, got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn invalid_prefix_is_violation() {
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    r#"#[ignore = "because reasons"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "expected 1 violation, got {violations:?}"
            );
            assert!(
                violations[0].snippet.contains("ignore:invalid-prefix"),
                "expected `ignore:invalid-prefix` in snippet, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn near_prefix_typo_rejected() {
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    r#"#[ignore = "requires livewire foo"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got {violations:?}");
            assert!(
                violations[0].snippet.contains("ignore:invalid-prefix"),
                "near-prefix typo `requires livewire` must be rejected, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn case_sensitive_prefix() {
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    r#"#[ignore = "Requires live Redis"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got {violations:?}");
            assert!(
                violations[0].snippet.contains("ignore:invalid-prefix"),
                "capitalized prefix `Requires live` must be rejected, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn empty_detail_rejected() {
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    r#"#[ignore = "slow test: "]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got {violations:?}");
            assert!(
                violations[0].snippet.contains("ignore:empty-detail"),
                "empty detail after delimiter must be rejected, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn prefix_without_detail_no_space() {
            // `requires live` with no trailing space — does not match the
            // closed-vocabulary prefix, so it must be flagged as
            // `invalid-prefix` (no delimiter present at all).
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    r#"#[ignore = "requires live"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got {violations:?}");
            assert!(
                violations[0].snippet.contains("ignore:invalid-prefix"),
                "missing delimiter must be `invalid-prefix`, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn slow_test_wrong_delimiter_rejected() {
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    r#"#[ignore = "slow test file polling"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got {violations:?}");
            assert!(
                violations[0].snippet.contains("ignore:invalid-prefix"),
                "missing colon in `slow test` must be `invalid-prefix`, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn requires_live_wrong_delimiter_rejected() {
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    r#"#[ignore = "requires live: Kafka"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got {violations:?}");
            assert!(
                violations[0].snippet.contains("ignore:migration-error"),
                "colon instead of space in `requires live:` must be `migration-error`, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn requires_live_is_migration_error() {
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    r#"#[ignore = "requires live Kafka"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got {violations:?}");
            assert!(
                violations[0].snippet.contains("ignore:migration-error"),
                "`requires live` must emit migration-error, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn requires_pre_built_wrong_delimiter_rejected() {
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    r#"#[ignore = "requires pre-built: wasm"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got {violations:?}");
            assert!(
                violations[0].snippet.contains("ignore:invalid-prefix"),
                "colon instead of space in `requires pre-built:` must be `invalid-prefix`, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        // ----- comment-line / scope handling -----

        #[test]
        fn ignore_in_comment_not_violation() {
            // Both `//` and `//!` lines must be skipped before regex matching,
            // so `#[ignore]` inside a comment is never flagged.
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/src/lib.rs",
                    "// REDIS-009: ... (#[ignore] by default)\n\
                     //! All tests here are #[ignore] by default.\n",
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert!(
                violations.is_empty(),
                "comment lines must be skipped, got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn scripts_dir_excluded() {
            // `scripts/` is in the path-component skip list — file is not
            // scanned at all, so the bare `#[ignore]` is never seen.
            let ws = tmp_workspace_ignore(
                &[("scripts/foo.rs", "#[ignore]\n#[test]\nfn foo() {}\n")],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert!(
                violations.is_empty(),
                "scripts/ must be excluded, got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn tests_dir_scanned() {
            // Unlike `lint_log_levels`, test files under `crates/.../tests/`
            // ARE scanned for `#[ignore]` policy violations. `requires live`
            // is now a migration error (ADR-0054 rev).
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/tests/bar.rs",
                    r#"#[ignore = "requires live Foo"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(violations.len(), 1, "got {violations:?}");
            assert!(
                violations[0].snippet.contains("ignore:migration-error"),
                "tests/ must be scanned; `requires live` should be migration-error, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        // ----- allowlist coupling -----

        #[test]
        fn pre_built_not_in_allowlist() {
            // File has a `requires pre-built` test but is not in the
            // allowlist → forward check violation.
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/foo/tests/bar.rs",
                    r#"#[ignore = "requires pre-built wasm"]
#[test]
fn foo() {}
"#,
                )],
                &[],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert_eq!(
                violations.len(),
                1,
                "expected 1 forward-check violation, got: {violations:?}"
            );
            assert!(
                violations[0]
                    .snippet
                    .contains("ignore:pre-built-not-in-allowlist"),
                "expected `ignore:pre-built-not-in-allowlist`, got: {}",
                violations[0].snippet
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn allowlist_out_of_scope() {
            // Allowlist entry is under `crates/other/tests/...` not the WASM
            // tests dir → reverse-check (a) violation.
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/other/tests/foo.rs",
                    r#"#[ignore = "requires pre-built guest wasm"]
#[test]
fn foo() {}
"#,
                )],
                &["crates/other/tests/foo.rs"],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert!(
                violations
                    .iter()
                    .any(|v| v.snippet.contains("ignore:allowlist-out-of-scope")),
                "expected `ignore:allowlist-out-of-scope`, got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn allowlist_stale() {
            // Allowlist entry points to a file that does not exist on disk
            // → reverse-check (b) violation. Line is the sentinel 0.
            let ws = tmp_workspace_ignore(
                &[],
                &["crates/components/camel-component-wasm/tests/nonexistent.rs"],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert!(
                violations
                    .iter()
                    .any(|v| v.snippet.contains("ignore:allowlist-stale") && v.line == 0),
                "expected `ignore:allowlist-stale` with line 0, got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn allowlist_no_pre_built_test() {
            // Real WASM test file exists, is in the allowlist, but only has
            // `requires live` tests (no `requires pre-built`) → reverse-check
            // (c) violation.
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/components/camel-component-wasm/tests/only_live.rs",
                    r#"#[ignore = "requires live Foo"]
#[test]
fn foo() {}
"#,
                )],
                &["crates/components/camel-component-wasm/tests/only_live.rs"],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert!(
                violations
                    .iter()
                    .any(|v| v.snippet.contains("ignore:allowlist-no-pre-built-test")),
                "expected `ignore:allowlist-no-pre-built-test`, got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }

        #[test]
        fn allowlist_mixed_reasons() {
            // Allowlisted file contains BOTH `requires pre-built` AND
            // `requires live` → `requires live` is now a migration error
            // (ADR-0054 rev), so the mixed-reasons check does NOT fire.
            // Instead, the `requires live` line produces a migration-error
            // violation.
            let ws = tmp_workspace_ignore(
                &[(
                    "crates/components/camel-component-wasm/tests/mixed.rs",
                    r#"#[ignore = "requires pre-built guest wasm"]
#[test]
fn a() {}

#[ignore = "requires live Foo"]
#[test]
fn b() {}
"#,
                )],
                &["crates/components/camel-component-wasm/tests/mixed.rs"],
            );
            let violations = lint_ignore(&ws).unwrap();
            assert!(
                violations
                    .iter()
                    .any(|v| v.snippet.contains("ignore:migration-error")),
                "expected `ignore:migration-error`, got: {violations:?}"
            );
            fs::remove_dir_all(&ws).unwrap();
        }
    }

    #[cfg(test)]
    mod lint_missing_docs_ratchet_tests {
        use super::*;

        #[test]
        fn parses_baselines_toml() {
            let src = "[camel-api]\ncount = 3\n[camel-core]\ncount = 7\n";
            let parsed = parse_missing_docs_baselines(src).unwrap();
            assert_eq!(parsed.len(), 2);
            assert_eq!(parsed[0].crate_name, "camel-api");
            assert_eq!(parsed[0].count, 3);
            assert_eq!(parsed[1].crate_name, "camel-core");
            assert_eq!(parsed[1].count, 7);
        }

        #[test]
        fn flags_overage() {
            let violation = check_against_baseline(5, 8, "camel-api").expect("expected violation");
            assert_eq!(violation.crate_name, "camel-api");
            assert_eq!(violation.baseline, 5);
            assert_eq!(violation.actual, 8);
            assert_eq!(violation.overage, 3);
        }

        #[test]
        fn allows_under_baseline() {
            assert_eq!(check_against_baseline(5, 3, "camel-api"), None);
            assert_eq!(check_against_baseline(5, 5, "camel-api"), None);
        }

        #[test]
        fn fails_on_missing_baselines_file() {
            let dir = tempfile::tempdir().unwrap();
            let err = read_missing_docs_baselines(dir.path()).unwrap_err();
            assert!(err.contains("cannot read"), "got: {err}");
        }

        #[test]
        fn fails_on_crate_compile_error() {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("Cargo.toml"), "[workspace]\n").unwrap();
            let err =
                count_missing_docs(dir.path(), "definitely-not-a-workspace-crate", dir.path())
                    .unwrap_err();
            assert!(
                err.contains("cargo check -p definitely-not-a-workspace-crate failed"),
                "got: {err}"
            );
        }

        /// The ratchet must measure the lint even when the crate has NOT opted
        /// in with `#![warn(missing_docs)]`; otherwise the ceiling is vacuous
        /// for deferred crates (ADR-0091 §5).
        #[test]
        fn counts_missing_docs_without_crate_attribute() {
            let dir = tempfile::tempdir().unwrap();
            fs::write(
                dir.path().join("Cargo.toml"),
                "[package]\nname = \"fixture-no-attr\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[workspace]\n",
            )
            .unwrap();
            fs::create_dir_all(dir.path().join("src")).unwrap();
            fs::write(
                dir.path().join("src/lib.rs"),
                "//! Fixture crate with no missing_docs attribute.\npub struct Undocumented;\n",
            )
            .unwrap();

            let count = count_missing_docs(dir.path(), "fixture-no-attr", dir.path()).unwrap();
            assert_eq!(
                count, 1,
                "missing_docs must be measured without a crate-level attribute"
            );
        }
    }
}

/// Artifact hash: deterministic hash of an OpenSpec change's reviewable
/// artifacts. Used by /bless to bind the expert verdict to exact content,
/// and by /apply to detect drift between blessed and current artifacts.
mod artifact_hash {
    use sha2::{Digest, Sha256};
    use std::path::Path;

    pub fn compute(change_dir: &str) -> Result<String, String> {
        compute_inner(Path::new(change_dir))
    }

    fn compute_inner(change_dir: &Path) -> Result<String, String> {
        if !change_dir.is_dir() {
            return Err(format!("change dir '{}' not found", change_dir.display()));
        }
        let mut files: Vec<std::path::PathBuf> = crate::walk::propagate_walk_errors(
            change_dir,
            walkdir::WalkDir::new(change_dir)
                .sort_by_file_name()
                .into_iter(),
        )
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| {
            !matches!(
                p.file_name().and_then(|n| n.to_str()),
                Some(".bless.json") | Some(".review.json")
            )
        })
        .collect();
        files.sort();

        let mut hasher = Sha256::new();
        for path in &files {
            let rel = path
                .strip_prefix(change_dir)
                .map_err(|e| format!("strip_prefix: {e}"))?
                .to_string_lossy()
                .replace('\\', "/");
            let raw = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
            let bytes: Vec<u8> = String::from_utf8_lossy(&raw)
                .replace("- [x]", "- [ ]")
                .replace("- [X]", "- [ ]")
                .into_bytes();
            hasher.update(rel.as_bytes());
            hasher.update([0u8]);
            hasher.update(bytes.len().to_le_bytes());
            hasher.update([0u8]);
            hasher.update(&bytes);
        }
        Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn hash_is_deterministic() {
            let dir = tempfile::tempdir().unwrap(); // allow-unwrap
            std::fs::write(dir.path().join("proposal.md"), "hello").unwrap(); // allow-unwrap
            let d = dir.path().to_str().unwrap(); // allow-unwrap
            assert_eq!(compute(d).unwrap(), compute(d).unwrap()); // allow-unwrap
        }

        #[test]
        fn checkbox_normalization() {
            let dir = tempfile::tempdir().unwrap(); // allow-unwrap
            std::fs::write(dir.path().join("tasks.md"), "- [x] done").unwrap(); // allow-unwrap
            let d = dir.path().to_str().unwrap(); // allow-unwrap
            let h1 = compute(d).unwrap(); // allow-unwrap
            std::fs::write(dir.path().join("tasks.md"), "- [ ] done").unwrap(); // allow-unwrap
            assert_eq!(h1, compute(d).unwrap()); // allow-unwrap
        }

        #[test]
        fn content_change_detected() {
            let dir = tempfile::tempdir().unwrap(); // allow-unwrap
            std::fs::write(dir.path().join("spec.md"), "hello").unwrap(); // allow-unwrap
            let d = dir.path().to_str().unwrap(); // allow-unwrap
            let h1 = compute(d).unwrap(); // allow-unwrap
            std::fs::write(dir.path().join("spec.md"), "hello EVIL").unwrap(); // allow-unwrap
            assert_ne!(h1, compute(d).unwrap()); // allow-unwrap
        }

        /// Readability is probed directly instead of trusting a `USER` identity
        /// check: if the mode change does not make the directory unreadable
        /// (root, or a mode-insensitive filesystem), the test skips.
        #[cfg(unix)]
        #[test]
        fn unreadable_subdir_is_err() {
            use std::os::unix::fs::PermissionsExt;

            let dir = tempfile::tempdir().unwrap(); // allow-unwrap
            std::fs::write(dir.path().join("proposal.md"), "hello").unwrap(); // allow-unwrap
            let locked = dir.path().join("locked");
            std::fs::create_dir(&locked).unwrap(); // allow-unwrap
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap(); // allow-unwrap

            if std::fs::read_dir(&locked).is_ok() {
                std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap(); // allow-unwrap
                eprintln!("skipped: directory still readable (root or mode-insensitive fs)");
                return;
            }

            let d = dir.path().to_str().unwrap(); // allow-unwrap
            let result = compute(d);

            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap(); // allow-unwrap

            let err = result.expect_err("unreadable subdir must fail the hash walk");
            assert!(
                err.contains("cannot walk"),
                "error must name the walk failure: {err}"
            );
            assert!(
                err.contains("locked"),
                "error must name the unreadable directory: {err}"
            );
        }
    }
}

#[cfg(test)]
mod bridge_wipe_tests {
    use super::*;

    #[test]
    fn wipe_removes_stale_build_dir() {
        let root = std::env::temp_dir().join(format!("xtask-wipe-{}", std::process::id()));
        let classes = root.join("build").join("classes");
        std::fs::create_dir_all(&classes).unwrap(); // allow-unwrap
        std::fs::write(classes.join("Stale.class"), b"stale").unwrap(); // allow-unwrap
        wipe_gradle_build_dir(&root);
        assert!(!root.join("build").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn wipe_tolerates_missing_build_dir() {
        let root = std::env::temp_dir().join(format!("xtask-wipe-missing-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap(); // allow-unwrap
        wipe_gradle_build_dir(&root);
        assert!(root.exists());
        std::fs::remove_dir_all(&root).ok();
    }
}

#[cfg(test)]
mod lint_log_redaction_tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn tmp_workspace_redaction(files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "xtask-log-redaction-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        for (rel_path, content) in files {
            let full = dir.join(rel_path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(&full, content).unwrap();
        }
        fs::create_dir_all(dir.join("bridges")).unwrap();
        fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
        dir
    }

    fn violations_for(files: &[(&str, &str)]) -> Vec<Violation> {
        let ws = tmp_workspace_redaction(files);
        let violations = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        violations
    }

    #[test]
    fn flags_bare_shorthand_config_dump() {
        // Audit F3-1 shape: debug!(?config) is a cleartext config dump.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(config: &Cfg) { tracing::debug!(?config, \"cfg\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
        assert!(vs[0].file.contains("foo/src/lib.rs"), "{vs:?}");
    }

    #[test]
    fn flags_unredacted_url_field() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_member_chain_ending_in_sensitive_leaf() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(c: &Cfg) { tracing::debug!(uri = c.uri, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn allows_object_position_config_member() {
        // config.topic: sensitive object qualifying a benign leaf — no hit.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(config: &Cfg) { tracing::debug!(topic = config.topic, \"sub\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn allows_redacted_url_field() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { tracing::debug!(url = %redact_url(u), \"req\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn allows_to_redacted_string_helper() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(uri: &Uri) { tracing::warn!(uri = %uri.to_redacted_string(&cat), \"bad\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn flags_inline_message_capture() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::warn!(\"failed {}\", url); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn allows_inline_capture_with_redacted_binding() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { tracing::warn!(\"failed {url}\", url = redact_url(u)); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn inline_marker_escapes() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); } // allow-log-redaction",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn multiline_marker_on_first_arg_line_escapes() {
        // The lint reports the macro's first-argument line
        // (MacroSpanCollector records the argument-token span), so the
        // inline marker must sit on that line; a marker on the
        // `tracing::debug!(` start line does NOT escape.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) {\n    tracing::debug!(\n        url = url, // allow-log-redaction\n        \"req\"\n    );\n}\n",
        )]);
        assert!(vs.is_empty(), "{vs:?}");

        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) {\n    tracing::debug!( // allow-log-redaction\n        url = url,\n        \"req\"\n    );\n}\n",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn allowlist_file_escapes() {
        let ws = tmp_workspace_redaction(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); }\n",
        )]);
        fs::create_dir_all(ws.join("scripts/xtask")).unwrap();
        fs::write(
            ws.join("scripts/xtask/allowlist-log-redaction.txt"),
            "crates/foo/src/lib.rs:1\n",
        )
        .unwrap();
        let vs = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn skips_test_files_and_non_log_macros() {
        let vs = violations_for(&[
            ("crates/foo/src/lib.rs", "fn g() { println!(\"{url}\"); }"),
            (
                "crates/foo/tests/t.rs",
                "fn h(url: &str) { tracing::debug!(url = url); }",
            ),
        ]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn redact_named_ident_no_longer_redeems() {
        // Bare ident named like a helper is NOT call shape (spec: call-shape
        // redemption is span-local).
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(redacted_url: &str) { tracing::debug!(url = %redacted_url, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn fn_pointer_does_not_redeem() {
        // Regression guard: nested tokens inside a parenthesized Group are
        // invisible to the top-level segment scan, so `map(redact_url)` is
        // already flagged; this pins that against a future recursive-
        // redemption regression.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &[String]) { tracing::debug!(url = %u.iter().map(redact_url).count(), \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn binding_with_redact_named_ident_no_longer_redeems_capture() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(redacted_url: &str) { tracing::warn!(\"failed {url}\", url = redacted_url); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn implicit_capture_not_redeemed_by_unrelated_call() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(x: i32) { tracing::debug!(\"at {url}\", other = redact_seed(x)); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn pre_redacted_local_outside_macro_flagged() {
        // Span-local contract: `let url = redact_url(u)` outside the macro
        // is invisible; the call site must wrap or use an escape hatch.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { let url = redact_url(u); tracing::debug!(url = %url, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn path_qualified_call_redeems() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { tracing::debug!(url = %camel_api::redact::redact_url(u), \"req\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn captures_resolve_independently() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str, r: &str) { tracing::debug!(\"{url} {uri}\", url = redact_url(u), uri = r); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn bound_raw_not_redeemed_by_unrelated_call() {
        // Verbatim spec scenario: raw binding AND an unrelated redact call.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(r: &str, x: i32) { tracing::debug!(\"at {url}\", url = r, other = redact_seed(x)); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn event_level_segment_survives() {
        let flagged = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { tracing::event!(tracing::Level::DEBUG, url = %u); }",
        )]);
        assert_eq!(flagged.len(), 1, "{flagged:?}");
        let redeemed = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { tracing::event!(tracing::Level::DEBUG, url = %redact_url(u)); }",
        )]);
        assert!(redeemed.is_empty(), "{redeemed:?}");
    }

    #[test]
    fn flags_endpoint_field_name() {
        // Extended sensitive set (spec "Sensitive identifier set").
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(v: &str) { tracing::debug!(endpoint = %v, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_host_leaf_access() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &Srv) { tracing::debug!(host = %s.host, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_address_capture_without_binding() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f() { tracing::warn!(\"bound to {address}\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_qualified_sensitive_leaf() {
        // `config.host`-shape: `host` is the sensitive leaf; the object
        // merely qualifies it.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(c: &Cfg) { tracing::debug!(host = %c.host, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn suffixed_variants_not_caught() {
        // Exact-identifier matching: remote_addr/host_name/endpoint_id are
        // distinct identifiers, not sensitive hits.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(a: &str, n: &str, e: &str) { tracing::debug!(remote_addr = %a, host_name = %n, endpoint_id = %e, \"req\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn prose_words_do_not_fire() {
        // Message-literal detection is `{ident}`-capture-regex only, never
        // substring word matching — English prose mentioning the words is
        // not a hit.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(n: &str) { tracing::info!(\"direct endpoint created\"); tracing::debug!(\"MCP remote '{name}' rejected\", name = n); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn object_position_not_caught() {
        // Sensitive object qualifying a benign leaf stays a non-hit.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(config: &Cfg) { tracing::debug!(topic = config.topic, \"sub\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn sensitive_set_and_capture_re_parity() {
        // The capture-regex alternation must equal the sensitive set as
        // whole tokens in BOTH directions — a plain `contains(name)`
        // substring check would false-pass (`url` is a substring of
        // `base_url`).
        let pat = LOG_REDACTION_CAPTURE_PATTERN;
        let start = pat.find("(?:").expect("alternation group present") + "(?:".len();
        let rest = &pat[start..];
        let end = rest.find(')').expect("alternation group closed");
        let tokens: Vec<&str> = rest[..end].split('|').collect();
        let alt: std::collections::HashSet<&str> = tokens.iter().copied().collect();
        assert_eq!(
            tokens.len(),
            alt.len(),
            "duplicate alternation tokens: {tokens:?}"
        );
        let sensitive: std::collections::HashSet<&str> =
            LOG_REDACTION_SENSITIVE.iter().copied().collect();
        assert_eq!(
            alt, sensitive,
            "capture-regex alternation must equal the sensitive set"
        );
    }

    // --- Value-exposing method calls on object-position sensitive idents ---

    #[test]
    fn flags_clone_exposing_sensitive_object_value() {
        // Mission 141 shape 1 (benign-key variant): the sensitive value
        // flows through clone() — object position no longer shields it.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &S) { tracing::info!(location = %self.url.clone(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_to_string_on_bare_argument() {
        // Mission 141 shape 2: bare argument segment, value rendered via
        // to_string().
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::info!(\"connecting {}\", url.to_string()); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_as_str_exposing_sensitive_value() {
        // Mission 141 shape 3 (benign-key variant).
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::info!(location = %url.as_str(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_clone_on_sensitive_member_leaf() {
        // Leaf variant: `base_url` is the sensitive leaf; cloning it
        // exposes the value.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &S) { tracing::info!(location = %s.base_url.clone(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn sensitive_key_with_exposed_value_still_fires() {
        // Pin: a sensitive binding key (`url = ...`) fires via rule 1
        // regardless of value shape — this held before mission 141.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &S) { tracing::info!(url = %self.url.clone(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn allows_benign_method_on_sensitive_object() {
        // `config.len()`-class: the method does not return the value.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(config: &Cfg) { tracing::debug!(count = %config.len(), \"cfg\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn allows_nonterminal_exposure_in_chain() {
        // `url.as_str().len()`: the exposure is not the chain terminus —
        // the logged value is the derived length, not the string.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(len = %url.as_str().len(), \"len\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn allows_benign_leaf_method_on_sensitive_object() {
        // `config.topic()`: method on a benign leaf — object position
        // exclusion unchanged for non-exposing shapes.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(config: &Cfg) { tracing::debug!(topic = config.topic(), \"sub\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn redemptive_wrapper_around_exposed_value_stays_clean() {
        // `redacted_url(self.url.clone())`: redact call shape still
        // redeems; the group interior is span-invisible to the scan and
        // the top-level call is redact-named either way.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &S) { tracing::info!(location = %redacted_url(self.url.clone()), \"ok\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn redact_call_redeems_terminal_exposure_shape() {
        // Same segment carries BOTH a top-level terminal exposure
        // (`self.url.clone()`) and a top-level redact call — redemption
        // wins (existing rule: sensitive_use && !seg_has_redact_call).
        // Token-level precedence pin; redemption breadth is documented.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str, s: &S) { tracing::info!(location = redact_url(&u) + self.url.clone(), \"ok\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn flags_chained_identity_exposures() {
        // r_glm finding: chained exposing links flow the value too.
        // Every `.`-link after the sensitive ident is exposing and the
        // final group terminates the segment → hit.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &S) { tracing::info!(location = %self.url.clone().as_str(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::info!(\"at {}\", url.as_str().to_string()); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn allows_chain_broken_by_non_exposing_link() {
        // `url.clone().len()`: a non-exposing link breaks the chain —
        // the logged value is the derived length.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(len = %url.clone().len(), \"len\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn flags_into_owned_exposure() {
        // r_glm finding: into_owned is the Cow twin of to_owned.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: Cow<str>) { tracing::info!(location = %url.into_owned(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn terminal_exposure_in_non_final_segment_still_fires() {
        // Segment-local terminus: the exposure's group ends ITS segment
        // even when more comma-separated arguments follow.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str, ctx: &str) { tracing::info!(\"connecting {}\", url.clone(), ctx); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn debug_shorthand_terminal_exposure_fires() {
        // `?url.clone()` shorthand prefix tokens precede the ident; the
        // chain walk starts at the sensitive ident itself.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(location = ?url.clone(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }
}

/// Regression tests for mission 440: walk IO errors must fail the lint instead
/// of being silently dropped, and the error must name the affected path.
#[cfg(test)]
mod walk_fail_closed_tests {
    use super::*;

    #[test]
    fn missing_root_is_err_naming_path() {
        let dir = tempfile::tempdir().expect("temporary dir");
        let root = dir.path().join("nonexistent-root-440");
        let root_display = root.display().to_string();
        let err = lint_unwrap(&root).expect_err("missing root must fail the lint");

        assert!(
            err.contains("cannot walk"),
            "error must name the walk failure: {err}"
        );
        assert!(
            err.contains(&root_display),
            "error must name the affected path: {err}"
        );
    }

    #[test]
    fn missing_root_propagates_across_workspace_lints() {
        macro_rules! assert_missing_root_errs {
            ($root:expr; $($lint:path),+ $(,)?) => {{
                let root_display = $root.display().to_string();
                $(
                    let err = $lint(&$root)
                        .expect_err(concat!(stringify!($lint), " must fail on missing root"));
                    assert!(
                        err.contains("cannot walk"),
                        concat!(stringify!($lint), " error must name the walk failure: {}"),
                        err
                    );
                    assert!(
                        err.contains(&root_display),
                        concat!(stringify!($lint), " error must name the affected path: {}"),
                        err
                    );
                )+
            }};
        }

        let dir = tempfile::tempdir().expect("temporary dir");
        let root = dir.path().join("nonexistent-root-440");
        assert_missing_root_errs!(
            root;
            lint_glob_imports,
            lint_unsafe_safety,
            lint_secrets,
            lint_log_levels,
            lint_log_redaction,
            lint_credential_derives,
        );
    }

    /// Readability is probed directly instead of trusting a `USER` identity
    /// check: if the mode change does not make the directory unreadable (root,
    /// or a mode-insensitive filesystem), the test skips.
    #[cfg(unix)]
    #[test]
    fn unreadable_subdir_is_err_naming_path() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("temporary dir");
        let root = dir.path();
        let src = root.join("src");
        let locked = src.join("locked");
        std::fs::create_dir_all(&locked).expect("create src/locked");
        std::fs::write(src.join("a.rs"), "fn a() {}\n").expect("write src/a.rs");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))
            .expect("make locked unreadable");

        if std::fs::read_dir(&locked).is_ok() {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))
                .expect("restore locked permissions");
            eprintln!("skipped: directory still readable (root or mode-insensitive fs)");
            return;
        }

        let result = lint_unwrap(root);

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))
            .expect("restore locked permissions");

        let err = result.expect_err("unreadable subdir must fail the lint");
        assert!(
            err.contains("cannot walk"),
            "error must name the walk failure: {err}"
        );
        assert!(
            err.contains("locked"),
            "error must name the unreadable directory: {err}"
        );
    }

    #[test]
    fn discover_publishable_crates_missing_crates_dir_is_err() {
        let dir = tempfile::tempdir().expect("temporary dir");
        let crates_dir = dir.path().join("crates");
        let crates_display = crates_dir.display().to_string();
        let err = discover_publishable_crates(dir.path())
            .expect_err("missing crates/ must fail crate discovery");

        assert!(
            err.contains("cannot walk"),
            "error must name the walk failure: {err}"
        );
        assert!(
            err.contains(&crates_display),
            "error must name the missing crates directory: {err}"
        );
    }

    #[test]
    fn lint_non_exhaustive_missing_root_stays_permissive() {
        let dir = tempfile::tempdir().expect("temporary dir");
        let violations =
            lint_non_exhaustive(dir.path()).expect("missing contract roots must stay permissive");

        assert!(
            violations.is_empty(),
            "missing contract roots must not report violations: {violations:?}"
        );
    }
}
