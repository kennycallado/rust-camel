// Global allocator override (feature-gated, binary-only). Library crates
// must never set a global allocator. jemalloc is the single override
// path; default builds use the system allocator. Soak/migration
// plan: bd rc-vnm8.
#[cfg(feature = "jemalloc")]
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

use camel_cli::commands;
use clap::{Parser, Subcommand};

/// Compile-time flavor from the marker features. Priority:
/// full > regular > slim; no marker enabled means a raw
/// composition, reported as `custom`.
pub const FLAVOR: &str = if cfg!(feature = "flavor-full") {
    "full"
} else if cfg!(feature = "flavor-regular") {
    "regular"
} else if cfg!(feature = "flavor-slim") {
    "slim"
} else {
    "custom"
};

fn version_line() -> &'static str {
    match FLAVOR {
        "full" => concat!(env!("CARGO_PKG_VERSION"), " (full)"),
        "regular" => concat!(env!("CARGO_PKG_VERSION"), " (regular)"),
        "slim" => concat!(env!("CARGO_PKG_VERSION"), " (slim)"),
        _ => concat!(env!("CARGO_PKG_VERSION"), " (custom)"),
    }
}

#[derive(Parser)]
#[command(
    name = "camel",
    version = version_line(),
    about = "Command-line interface for the rust-camel runtime"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start a Camel context from YAML route files.
    ///
    /// Trust model: `camel run` executes route scripts, WASM modules, and beans
    /// resolved from the current working directory. Only run from a trusted directory.
    Run {
        /// Glob pattern for route files; repeat to mix families, e.g.
        /// `--routes 'routes/*.yaml' --routes 'routes/*.json'` (overrides Camel.toml routes config)
        #[arg(long, value_name = "GLOB")]
        routes: Vec<String>,

        /// Path to Camel.toml config file.
        ///
        /// Also read from `CAMEL_CONFIG_FILE` (rc-6gqy), matching
        /// `from_env_or_default()`; explicit `--config` wins over env.
        #[arg(
            long,
            value_name = "FILE",
            default_value = "Camel.toml",
            env = "CAMEL_CONFIG_FILE"
        )]
        config: String,

        /// Enable file-watcher hot-reload (overrides Camel.toml watch setting)
        #[arg(long, overrides_with = "no_watch")]
        watch: bool,

        /// Disable file-watcher hot-reload (overrides Camel.toml watch setting)
        #[arg(long, overrides_with = "watch")]
        no_watch: bool,

        /// Enable OpenTelemetry export (traces, metrics, logs)
        #[arg(long)]
        otel: bool,

        /// OTLP endpoint URL (implies --otel)
        #[arg(
            long,
            value_name = "URL",
            value_parser = clap::builder::NonEmptyStringValueParser::new()
        )]
        otel_endpoint: Option<String>,

        /// OTel service name (implies --otel)
        #[arg(
            long,
            value_name = "NAME",
            value_parser = clap::builder::NonEmptyStringValueParser::new()
        )]
        service_name: Option<String>,

        /// Override health server port (starts standalone health server)
        #[arg(long, value_name = "PORT")]
        health_port: Option<u16>,
    },

    /// Inspect a runtime journal file.
    Journal {
        #[command(subcommand)]
        action: JournalAction,
    },

    /// Scaffold a new Camel project
    New(commands::new::NewArgs),

    /// Manage WASM plugins (processors and beans)
    Plugin {
        #[command(subcommand)]
        action: commands::plugin::PluginAction,
    },

    /// Generate OpenAPI document from REST route files
    Openapi {
        #[command(subcommand)]
        action: commands::openapi::OpenapiAction,
    },

    /// Lint a route file or directory tree against the production component catalog.
    Lint(commands::lint::LintArgs),

    /// Run declarative mock tests from *.test.yaml documents.
    ///
    /// Trust model: `camel test` executes route scripts and beans resolved from
    /// the current working directory. Only run from a trusted directory.
    Test(commands::test::TestArgs),

    /// Run one job from a *.job.yaml document with an `execute:` section.
    ///
    /// Trust model: `camel job` executes route scripts, WASM modules, and
    /// beans resolved from the current working directory, like `camel run`.
    /// Only run from a trusted directory.
    Job(commands::job::JobArgs),

    /// Start Language Server Protocol server over stdio.
    #[cfg(feature = "lsp")]
    Lsp,

    /// Compile a single route/job document into a self-contained
    /// executable artifact (native Linux preview).
    ///
    /// Trust model: the artifact is a copy of this Camel executable plus
    /// embedded authoring text; it runs with the deployment's process
    /// capabilities. Unsupported compile-time assets fail closed.
    Compile(commands::compile::CompileArgs),
}

#[derive(Subcommand)]
enum JournalAction {
    /// Inspect events in a redb journal file.
    Inspect(commands::journal::JournalInspectArgs),
}

fn main() {
    // The watchdog hook MUST stay the first statement of `main`: it re-execs
    // for the internal bridge-watchdog argv role. Anything that parses or
    // consumes argv earlier — notably `self_detect_artifact` for a compiled
    // artifact — would swallow the watchdog argv and the watchdog would never
    // start. Unconditional in every flavor: camel-bridge is already in the
    // closure via the xsd bridge (camel-component-validator). The call is a
    // documented no-op on hosts without process groups.
    camel_bridge::watchdog::maybe_run();

    // Install the process TLS provider through the shared seam before any TLS
    // operation (ADR-0106 §3). Binary entry points are the only callers: the
    // seam installs the aws-lc-rs default once and never panics.
    let _ = camel_component_api::tls_provider::install_process_default();

    // Runtime parity with the former `#[tokio::main]` default: multi-thread,
    // all drivers enabled, default worker/stack sizing.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime"); // allow-unwrap
    runtime.block_on(async_main());
}

async fn async_main() {
    // Self-detect a compiled artifact BEFORE Clap parses anything
    // (openspec cli-compile Task 2.3 and multidoc Task 2.3): a
    // trailer-free image returns `None` and falls through to the normal
    // CLI unchanged; marked corruption and unsupported v1/v2 schemas fail
    // closed; a valid artifact consumes the process argv itself and exits
    // with the artifact contract codes (v1 single-document or v2
    // virtual-store runtime).
    if let Some(code) = camel_cli::compile::runtime::self_detect_artifact().await {
        std::process::exit(code);
    }

    let cli = Cli::parse();

    match cli.command {
        Commands::Run {
            routes,
            config,
            watch,
            no_watch,
            otel,
            otel_endpoint,
            service_name,
            health_port,
        } => {
            // Resolve CLI watch override: --watch → Some(true), --no-watch → Some(false), neither → None
            let cli_watch = if watch {
                Some(true)
            } else if no_watch {
                Some(false)
            } else {
                None
            };
            if let Err(e) = commands::run::run(
                routes,
                config,
                cli_watch,
                otel,
                otel_endpoint,
                service_name,
                health_port,
            )
            .await
            {
                commands::errors::report_cli_failure_and_exit("run", &e);
            }
        }
        Commands::Journal { action } => match action {
            JournalAction::Inspect(args) => {
                commands::journal::run_inspect(args).await;
            }
        },
        Commands::New(args) => {
            commands::new::run_new(args);
        }
        Commands::Plugin { action } => {
            commands::plugin::run_plugin(action);
        }
        Commands::Openapi { action } => {
            commands::openapi::run(action);
        }
        Commands::Lint(args) => {
            commands::lint::run(args).await;
        }
        #[cfg(feature = "lsp")]
        Commands::Lsp => {
            let code = commands::lsp::run().await;
            std::process::exit(code);
        }
        Commands::Test(args) => {
            // Config validation happens before any document runs and before
            // any report path is touched: an invalid --filter-file pattern
            // is misuse (stderr + exit 2, no report written).
            let config = match commands::test::config_from_args(&args) {
                Ok(config) => config,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(2);
                }
            };
            // `Stdout`/`Stderr` (not `.lock()` guards): the full-boot
            // scenario run spans worker-thread tasks whose tracing writer
            // takes the same std locks; a guard held across the awaited
            // run deadlocks them against the parked main thread.
            let mut out = std::io::stdout();
            let mut err = std::io::stderr();
            let summary = commands::test::run_tests_full(&config, &mut out, &mut err).await;
            std::process::exit(summary.exit_code);
        }
        Commands::Job(args) => {
            // The job runner returns the exit code; the process exit is
            // applied only here, mirroring the test-driver pattern.
            let code = commands::job::run_job(&args).await;
            std::process::exit(code);
        }
        Commands::Compile(args) => {
            // The compiler returns the exit code (0 success, 2 named
            // rejection with its diagnostic already on stderr).
            let code = commands::compile::run_compile(&args);
            std::process::exit(code);
        }
    }
}

#[cfg(test)]
mod run_otel_flags_tests {
    use super::Cli;
    use clap::CommandFactory as _;
    use clap::error::ErrorKind;

    /// rc-f8n9w: an explicit empty `--otel-endpoint=` must be rejected at the
    /// clap boundary with the flag named, instead of silently enabling OTel
    /// with an empty endpoint.
    #[test]
    fn empty_otel_endpoint_is_rejected_naming_the_flag() {
        let err = Cli::command()
            .try_get_matches_from(["camel", "run", "--otel-endpoint="])
            .expect_err("empty --otel-endpoint= must be rejected");
        assert_eq!(err.kind(), ErrorKind::InvalidValue);
        assert!(
            err.to_string().contains("--otel-endpoint"),
            "error must name the flag: {err}"
        );
    }

    /// rc-f8n9w: same guard for `--service-name=`.
    #[test]
    fn empty_service_name_is_rejected_naming_the_flag() {
        let err = Cli::command()
            .try_get_matches_from(["camel", "run", "--service-name="])
            .expect_err("empty --service-name= must be rejected");
        assert_eq!(err.kind(), ErrorKind::InvalidValue);
        assert!(
            err.to_string().contains("--service-name"),
            "error must name the flag: {err}"
        );
    }

    /// rc-f8n9w: non-empty values keep the current behavior (parsed through).
    #[test]
    fn non_empty_otel_flags_are_accepted() {
        let parsed = Cli::command()
            .try_get_matches_from([
                "camel",
                "run",
                "--otel-endpoint=http://localhost:4317",
                "--service-name=checkout",
            ])
            .expect("non-empty otel flags parse");
        let run = parsed.subcommand_matches("run").expect("run matched");
        assert_eq!(
            run.get_one::<String>("otel_endpoint").map(String::as_str),
            Some("http://localhost:4317")
        );
        assert_eq!(
            run.get_one::<String>("service_name").map(String::as_str),
            Some("checkout")
        );
    }
}

#[cfg(test)]
mod run_config_env_tests {
    use super::Cli;
    use camel_component_api::test_support::EnvGuard;
    use clap::CommandFactory as _;

    /// rc-6gqy: `camel run` must honor CAMEL_CONFIG_FILE while keeping the
    /// Camel.toml default when the env var is unset. Both phases live in ONE
    /// test because they mutate shared process env.
    #[test]
    fn run_config_arg_honors_camel_config_file_env() {
        let parsed = {
            let _env_guard = EnvGuard::set("CAMEL_CONFIG_FILE", "EnvSelected.toml");
            Cli::command()
                .try_get_matches_from(["camel", "run"])
                .expect("run parses without explicit --config")
        };

        let run_matches = parsed
            .subcommand_matches("run")
            .expect("run subcommand matched");

        assert_eq!(
            run_matches.get_one::<String>("config").map(String::as_str),
            Some("EnvSelected.toml"),
            "--config must pick up CAMEL_CONFIG_FILE"
        );

        let defaulted_parsed = {
            let _env_guard = EnvGuard::remove("CAMEL_CONFIG_FILE");
            Cli::command()
                .try_get_matches_from(["camel", "run"])
                .expect("run parses when env unset")
        };
        let defaulted = defaulted_parsed
            .subcommand_matches("run")
            .expect("run subcommand matched");
        assert_eq!(
            defaulted.get_one::<String>("config").map(String::as_str),
            Some("Camel.toml"),
            "default_value must stay intact when CAMEL_CONFIG_FILE is unset"
        );
    }
}

#[cfg(test)]
mod run_routes_flag_tests {
    use super::Cli;
    use clap::CommandFactory as _;

    /// Mission 813: repeated `--routes` occurrences must reach `run` as an
    /// ordered list, one entry per occurrence.
    #[test]
    fn parse_two_routes_occurrences_reach_run_as_ordered_list() {
        let parsed = Cli::command()
            .try_get_matches_from([
                "camel",
                "run",
                "--routes",
                "routes/a.yaml",
                "--routes",
                "routes/b.json",
            ])
            .expect("repeated --routes occurrences must parse");
        let run = parsed
            .subcommand_matches("run")
            .expect("run subcommand matched");
        let routes: Vec<&str> = run
            .get_many::<String>("routes")
            .expect("routes values present")
            .map(String::as_str)
            .collect();
        assert_eq!(
            routes,
            vec!["routes/a.yaml", "routes/b.json"],
            "each --routes occurrence must reach run in command-line order"
        );
    }

    /// Mission 813: a comma inside a single `--routes` value stays literal;
    /// the flag never splits on delimiters.
    #[test]
    fn routes_value_keeps_comma_literal() {
        let parsed = Cli::command()
            .try_get_matches_from(["camel", "run", "--routes", "routes/a.yaml,routes/*.json"])
            .expect("routes value containing a comma must parse");
        let run = parsed
            .subcommand_matches("run")
            .expect("run subcommand matched");
        let routes: Vec<&str> = run
            .get_many::<String>("routes")
            .expect("routes values present")
            .map(String::as_str)
            .collect();
        assert_eq!(
            routes,
            vec!["routes/a.yaml,routes/*.json"],
            "a comma inside a --routes value must stay literal"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{FLAVOR, version_line};

    /// rc-5t5fo: the interactive CLI version line must be `<semver> (<flavor>)`
    /// with the flavor derived from the marker features.
    #[test]
    fn version_line_matches_contract() {
        assert_eq!(
            version_line(),
            format!("{} ({})", env!("CARGO_PKG_VERSION"), FLAVOR)
        );
        assert!(version_line().ends_with(&format!(" ({FLAVOR})")));
        assert!(version_line().starts_with(env!("CARGO_PKG_VERSION")));
    }
}
