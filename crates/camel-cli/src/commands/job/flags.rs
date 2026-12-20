//! Dynamic-flag engine for the `camel job` command: tail pre-scans and
//! phase-2 lowering of the raw tail against the document's declared
//! `args:` block. Moved verbatim from `job/mod.rs` (bd rc-gne15);
//! pure relocation, no behavior change.

use std::path::PathBuf;

use clap::Args;

use super::JobArgs;
use super::document;

/// The effective `--config` path carried by the raw tail, if any:
/// an exact-token scan (NOT a tokenizer — exact matches only) over the
/// tail where a match is a token equal to `--config` (value = the next
/// token, if any) or starting with `--config=` (value = the remainder
/// after `=`). The LAST match wins, mirroring clap's own last-wins for
/// repeated flags. Non-UTF-8 tokens are skipped (no panic; config
/// paths must be UTF-8 or the config loader fails loudly on its own).
pub(super) fn tail_config_override(dynamic: &[std::ffi::OsString]) -> Option<String> {
    let mut config_path: Option<String> = None;
    let mut index = 0;
    while index < dynamic.len() {
        match dynamic[index].to_str() {
            Some("--config") => {
                if let Some(value) = dynamic
                    .get(index + 1)
                    .map(std::ffi::OsString::as_os_str)
                    .and_then(std::ffi::OsStr::to_str)
                {
                    config_path = Some(value.to_string());
                }
                index += 2;
            }
            Some(token) => {
                if let Some(value) = token.strip_prefix("--config=") {
                    config_path = Some(value.to_string());
                }
                index += 1;
            }
            // Non-UTF-8 tokens cannot spell `--config`: skipped.
            None => index += 1,
        }
    }
    config_path
}

/// Whether the raw tail carries a help request: an exact-token scan
/// for `--help` or `-h` (no prefix matching — a near-miss tail token
/// is a dynamic flag, not help). The signal-arm gate consults this so
/// a recovered tail help path never runs with signal streams armed.
pub(super) fn tail_has_help(dynamic: &[std::ffi::OsString]) -> bool {
    dynamic
        .iter()
        .any(|token| matches!(token.to_str(), Some("--help") | Some("-h")))
}

/// The `--` argv terminator boundary for the dynamic tail, computed
/// from RAW argv: the tail alone cannot know it, because clap STRIPS
/// a `--` that precedes tail capture (`doc -- --name x` captures
/// `["--name","x"]`) but KEEPS one inside an already-started tail
/// (`doc --name w -- --literal` captures `["--name","w","--","--literal"]`).
///
/// Returns `Some(0)` when the terminator precedes tail capture (the
/// whole tail is post-terminator; the else branch always yields
/// `i >= 1`, so `Some(0)` is unambiguous), `Some(i)` when the
/// terminator survives at `tail[i]` (the terminator itself belongs to
/// neither side: `tail[..i]` is reparseable, `tail[i+1..]` is
/// literal), and `None` when no terminator exists (the whole tail is
/// reparseable). Defensive: an argv that is not `<bin> job ...`, or
/// is too short to carry a post-subcommand token, yields `None` —
/// `run_job` only runs as the job subcommand.
pub(super) fn tail_terminator_boundary(
    argv: &[std::ffi::OsString],
    tail: &[std::ffi::OsString],
) -> Option<usize> {
    if argv.len() < 3 || argv[1].as_os_str() != std::ffi::OsStr::new("job") {
        return None;
    }
    // The tail is a suffix of argv; a violated invariant must not
    // underflow the boundary arithmetic.
    let tail_start = argv.len().checked_sub(tail.len())?;
    let dd =
        (2..argv.len()).find(|&index| argv[index].as_os_str() == std::ffi::OsStr::new("--"))?;
    if tail_start >= dd {
        Some(0)
    } else {
        Some(dd - tail_start)
    }
}

/// The result of lowering the raw dynamic-flag tail against the job
/// document's declared arguments: merged NAME=VALUE pairs (dynamic-flag
/// pairs only; last-wins per key at resolution time), the tail's
/// recovered `--help`/`-h` request, and the tail's recovered `--report`
/// value (last-wins against the phase-1 value is the caller's call).
#[derive(Debug)]
pub(super) struct LoweredDynamic {
    pub(super) pairs: Vec<(String, String)>,
    pub(super) help: bool,
    pub(super) report: Option<PathBuf>,
}

/// Phase-2 dynamic-flag lowering failures. The `Display` strings are a
/// stable output contract (byte-pinned by `flags_tests`).
#[derive(Debug)]
pub(super) enum DynamicFlagError {
    /// A declared bool argument spelled in value form (`--flag=...` or
    /// `--no-flag=...`).
    BoolFlagValue { name: String },
    /// A bool argument given both spellings in one invocation.
    ContradictoryBool { name: String },
    /// A dynamic flag on a document that declares no `args:` block.
    UndeclaredDocument { flag: String },
    /// A stray positional token in the tail (the `--flag false` shape).
    UnexpectedPositional { value: String },
    /// clap's own rendered diagnostic (unknown flag, ...).
    Clap(String),
}

impl std::fmt::Display for DynamicFlagError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BoolFlagValue { name } => write!(
                f,
                "boolean flag '--{name}' takes no value; use '--{name}' for true \
                 or '--no-{name}' for false"
            ),
            Self::ContradictoryBool { name } => write!(
                f,
                "argument '{name}' given as both '--{name}' and '--no-{name}'"
            ),
            Self::UndeclaredDocument { flag } => write!(
                f,
                "dynamic flag '{flag}' requires the document to declare an 'args:' block; \
                 declare the argument"
            ),
            Self::UnexpectedPositional { value } => {
                write!(f, "unexpected positional '{value}' after the job document")
            }
            Self::Clap(rendered) => write!(f, "{rendered}"),
        }
    }
}

/// Resolve the raw tail into argument pairs by rebuilding the job
/// command with one flag per declared argument (colon-namespaced IDs —
/// a `:` cannot appear in an argument identifier, so a declared
/// `document`/`dynamic`/`no_<bool>` can never collide with a static
/// ID) and re-parsing the tail tokens against it.
///
/// Precedence: empty tail is the identity; a tail help token short-
/// circuits (no further validation); declared bools reject `=value`
/// spellings up front
/// with a targeted diagnostic (clap would render its own, less
/// actionable one). On a legacy document (no `args:` block) the
/// phase-2 command carries no dynamic args, so an unknown long flag
/// fails the parse with clap's `UnknownArgument` and maps to
/// [`DynamicFlagError::UndeclaredDocument`] via the error's
/// `InvalidArg` context (the offending token, `--` prefix and
/// `=value` suffix stripped); other clap errors and non-`--` tokens
/// stay clap-rendered, and a statics-only tail parses cleanly through
/// the normal recovery path.
///
/// Pinned clap 4.x semantics (probed): `no_binary_name(true)` — the
/// tail has no argv[0]; `args_override_self(true)` — last-wins for
/// repeated flags instead of `ArgumentConflict`; bool presence is
/// detected via `value_source` (`ArgAction::SetFalse` implies a `true`
/// default, so `get_flag` is true when the negation is ABSENT); a
/// stray token fills the rebuilt `document` positional, detected the
/// same way. Tail `--config` is NOT recovered here (the config
/// pre-scan already honored it before config load).
pub(super) fn lower_dynamic_flags(
    declarations: Option<&document::JobArgumentDeclarations>,
    dynamic: &[std::ffi::OsString],
) -> Result<LoweredDynamic, DynamicFlagError> {
    use clap::parser::ValueSource;
    use clap::{Arg, ArgAction};

    // Empty tail: identity — nothing to recover.
    if dynamic.is_empty() {
        return Ok(LoweredDynamic {
            pairs: Vec::new(),
            help: false,
            report: None,
        });
    }

    // Help precedence: exact-token scan (a mirror of `tail_has_help`),
    // short-circuiting before any pair/flag validation — the help
    // branch renders the declared interface, it does not gate on it.
    if tail_has_help(dynamic) {
        return Ok(LoweredDynamic {
            pairs: Vec::new(),
            help: true,
            report: None,
        });
    }

    // Bool value-form pre-scan: `--flag=...` / `--no-flag=...` (exact
    // prefix, name spelled verbatim) get a targeted spelling diagnostic
    // instead of clap's generic takes-no-value error.
    if let Some(decls) = declarations {
        for (name, decl) in &decls.entries {
            if decl.arg_type != document::JobArgType::Bool {
                continue;
            }
            let positive = format!("--{name}=");
            let negative = format!("--no-{name}=");
            let spelled_with_value = dynamic.iter().any(|token| {
                token
                    .to_str()
                    .is_some_and(|text| text.starts_with(&positive) || text.starts_with(&negative))
            });
            if spelled_with_value {
                return Err(DynamicFlagError::BoolFlagValue { name: name.clone() });
            }
        }
    }

    // Undeclared-document detection: a legacy document (no `args:`)
    // contributes NO dynamic args to the phase-2 command, so the parse
    // below rejects any dynamic flag as `UnknownArgument` — mapped to
    // [`DynamicFlagError::UndeclaredDocument`] at the error site. A
    // tail of ONLY static tokens parses cleanly (the recovery path).

    // Rebuild the job command for a tail-only parse. `infer_long_args`
    // stays off: alias spellings (`--user-name` for `user_name`) must
    // fail as unknown arguments.
    let mut cmd = JobArgs::augment_args(clap::Command::new("camel job"))
        .disable_help_flag(true)
        .disable_version_flag(true)
        .no_binary_name(true)
        .args_override_self(true);

    // One runtime arg per declared argument, `BTreeMap` order (lexical
    // — deterministic diagnostics); bools get the `--no-` negation twin.
    if let Some(decls) = declarations {
        for (name, decl) in &decls.entries {
            if decl.arg_type == document::JobArgType::Bool {
                cmd = cmd
                    .arg(
                        Arg::new(format!("dyn:{name}"))
                            .long(name.clone())
                            .action(ArgAction::SetTrue),
                    )
                    .arg(
                        Arg::new(format!("dyn:no:{name}"))
                            .long(format!("no-{name}"))
                            .action(ArgAction::SetFalse),
                    );
            } else {
                cmd = cmd.arg(
                    Arg::new(format!("dyn:{name}"))
                        .long(name.clone())
                        .action(ArgAction::Set)
                        .allow_hyphen_values(true)
                        .value_name(name.to_uppercase()),
                );
            }
        }
    }

    let matches = cmd
        .try_get_matches_from_mut(dynamic.iter().cloned())
        .map_err(|err| {
            // Legacy document (no `args:`): the command above carries no
            // dynamic args, so an unknown LONG argument is a dynamic flag
            // on a document that declares none. The offending token comes
            // from clap's error context (`InvalidArg`), not the rendered
            // string; the flag name loses its `--` prefix and any `=value`
            // suffix. Non-`--` tokens keep clap's own diagnostic.
            if declarations.is_none()
                && err.kind() == clap::error::ErrorKind::UnknownArgument
                && let Some(clap::error::ContextValue::String(token)) =
                    err.get(clap::error::ContextKind::InvalidArg)
                && let Some(long) = token.strip_prefix("--")
            {
                let flag = long.split('=').next().unwrap_or_default();
                if !flag.is_empty() {
                    return DynamicFlagError::UndeclaredDocument {
                        flag: flag.to_string(),
                    };
                }
            }
            DynamicFlagError::Clap(err.render().to_string())
        })?;

    // Stray-positional rejection (`--flag false`): the rebuilt
    // `document` positional has no tail token to claim — a value there
    // is a token that matched nothing.
    if matches.value_source("document") == Some(ValueSource::CommandLine) {
        let value = matches
            .get_one::<PathBuf>("document")
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        return Err(DynamicFlagError::UnexpectedPositional { value });
    }

    // Dynamic pairs from the declared args. Bool presence is a
    // value-source question (SetFalse's implied `true` default makes
    // `get_flag` unusable); non-bool values are read by their
    // namespaced ID while the pair KEY stays the bare name. Repeated
    // flags already collapsed last-wins above (`args_override_self`).
    let mut dynamic_pairs: Vec<(String, String)> = Vec::new();
    if let Some(decls) = declarations {
        for (name, decl) in &decls.entries {
            let id = format!("dyn:{name}");
            let from_command_line = matches.value_source(&id) == Some(ValueSource::CommandLine);
            if decl.arg_type == document::JobArgType::Bool {
                let negated = matches.value_source(&format!("dyn:no:{name}"))
                    == Some(ValueSource::CommandLine);
                match (from_command_line, negated) {
                    (true, true) => {
                        return Err(DynamicFlagError::ContradictoryBool { name: name.clone() });
                    }
                    (true, false) => dynamic_pairs.push((name.clone(), "true".to_string())),
                    (false, true) => dynamic_pairs.push((name.clone(), "false".to_string())),
                    (false, false) => {}
                }
            } else if from_command_line {
                let value = matches.get_one::<String>(&id).cloned().unwrap(); // allow-unwrap: CommandLine source implies a stored value
                dynamic_pairs.push((name.clone(), value));
            }
        }
    }

    // Tail statics: recovered `--help` (the pre-scan above normally
    // claims it; kept for completeness) and `--report`. `--config` was
    // honored before config load — not here.
    let help = matches.value_source("help") == Some(ValueSource::CommandLine);
    let report = (matches.value_source("report") == Some(ValueSource::CommandLine))
        .then(|| matches.get_one::<PathBuf>("report").cloned())
        .flatten();

    Ok(LoweredDynamic {
        pairs: dynamic_pairs,
        help,
        report,
    })
}
