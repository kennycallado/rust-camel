//! Job-argument typing vocabulary: the declared-type enum, the strict
//! declaration shapes, the `type:` grammar, and value coercion.

use std::collections::BTreeMap;

use noyalib::compat::serde_yaml;

use super::document::JobDocError;

/// The declared type of a job argument (the `type:` scalar). An
/// omitted `type:` key is [`JobArgType::String`], indistinguishable
/// from an explicit `type: string`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JobArgType {
    /// Verbatim strings (the A2 default).
    String,
    /// `i64` integers; the canonical form is plain decimal.
    Int,
    /// `true`/`false` case-insensitively; the canonical form is lowercase.
    Bool,
    /// Exact, case-sensitive membership; members are stored trimmed.
    Enum(Vec<String>),
}

impl JobArgType {
    /// The document spelling of the type: `string`, `int`, `bool`, or
    /// `enum[m1,m2,...]`. ONE renderer, shared by coercion diagnostics
    /// and the `--help` type column.
    pub(crate) fn render(&self) -> String {
        match self {
            Self::String => "string".to_string(),
            Self::Int => "int".to_string(),
            Self::Bool => "bool".to_string(),
            Self::Enum(members) => format!("enum[{}]", members.join(",")),
        }
    }
}

/// One declared job argument: the strict per-entry shape of the
/// top-level `args:` map. Only `required`, `default`, `description`,
/// and `type` are admitted, values are string-only, and the name is
/// the map key validated against the identifier grammar.
#[derive(Debug, Clone)]
pub(crate) struct JobArgumentDeclaration {
    /// Whether the CLI must supply a value.
    pub(crate) required: bool,
    /// Value applied when the CLI omits the argument.
    pub(crate) default: Option<String>,
    /// Author documentation for the argument.
    pub(crate) description: Option<String>,
    /// The declared `type:`; an omitted key is [`JobArgType::String`]
    /// (A2 behavior unchanged).
    pub(crate) arg_type: JobArgType,
}

/// The declared top-level `args:` map, normalized: declarations keyed
/// by validated argument name (the ordered map keeps iteration and
/// diagnostics deterministic). Read by [`super::document::resolve_job_args`].
#[derive(Debug, Clone, Default)]
pub(crate) struct JobArgumentDeclarations {
    pub(crate) entries: BTreeMap<String, JobArgumentDeclaration>,
}

/// Validate one declaration mapping and build its normalized form.
/// Unknown fields and non-string/non-boolean values produce
/// argument-specific diagnostics; the `type` value is parsed by
/// [`parse_arg_type`].
pub(super) fn job_argument_declaration(
    name: &str,
    value: &serde_yaml::Value,
) -> Result<JobArgumentDeclaration, JobDocError> {
    let invalid = |detail: String| JobDocError::InvalidArgumentDeclaration {
        argument: name.to_string(),
        detail,
    };
    let mapping = value.as_mapping().ok_or_else(|| {
        invalid(
            "expected a mapping of `required`, `default`, `description`, and `type` fields"
                .to_string(),
        )
    })?;
    let mut declaration = JobArgumentDeclaration {
        required: false,
        default: None,
        description: None,
        arg_type: JobArgType::String,
    };
    for (key, val) in mapping {
        // The compat `Mapping` is string-keyed, so every field name is
        // a string by construction.
        match key.as_str() {
            "required" => {
                declaration.required = val
                    .as_bool()
                    .ok_or_else(|| invalid("`required` must be a boolean".to_string()))?;
            }
            "default" => {
                let raw = val
                    .as_str()
                    .ok_or_else(|| invalid("`default` must be a string".to_string()))?;
                declaration.default = Some(raw.to_string());
            }
            "description" => {
                let raw = val
                    .as_str()
                    .ok_or_else(|| invalid("`description` must be a string".to_string()))?;
                declaration.description = Some(raw.to_string());
            }
            "type" => {
                let raw = val
                    .as_str()
                    .ok_or_else(|| invalid("`type` must be a string".to_string()))?;
                declaration.arg_type =
                    parse_arg_type(raw).map_err(|raw| JobDocError::InvalidArgumentType {
                        argument: name.to_string(),
                        raw,
                    })?;
            }
            other => {
                return Err(JobDocError::UnknownArgumentField {
                    argument: name.to_string(),
                    field: other.to_string(),
                });
            }
        }
    }
    Ok(declaration)
}

/// Parse the `type:` scalar: the exact words `string`, `int`, `bool`,
/// or a single `enum[...]` scalar whose comma-separated member list is
/// trimmed, non-empty, unique after trimming, and free of `[`, `]`,
/// `,`, CR, and LF. `Err` carries the raw value for the
/// [`JobDocError::InvalidArgumentType`] diagnostic.
fn parse_arg_type(raw: &str) -> Result<JobArgType, String> {
    match raw {
        "string" => return Ok(JobArgType::String),
        "int" => return Ok(JobArgType::Int),
        "bool" => return Ok(JobArgType::Bool),
        _ => {}
    }
    let interior = raw
        .strip_prefix("enum[")
        .and_then(|rest| rest.strip_suffix(']'))
        .ok_or_else(|| raw.to_string())?;
    let mut members: Vec<String> = Vec::new();
    for member in interior.split(',') {
        let member = member.trim();
        if member.is_empty()
            // No `","` here: `split(',')` makes a comma inside a
            // member impossible.
            || ["[", "]", "\r", "\n"]
                .iter()
                .any(|forbidden| member.contains(forbidden))
            || members.iter().any(|seen| seen == member)
        {
            return Err(raw.to_string());
        }
        members.push(member.to_string());
    }
    Ok(JobArgType::Enum(members))
}

/// Coerce `value` to `arg_type`, returning the canonical string form:
/// `string` keeps the value verbatim; `int` parses as `i64` (no
/// surrounding whitespace, no overflow) and canonicalizes as plain
/// decimal (`007` becomes `7`, `+5` becomes `5`); `bool` accepts
/// `true`/`false` case-insensitively (NOT `1`/`0`) and canonicalizes
/// lowercase; `enum` matches a member exactly (case-sensitive) and
/// yields it verbatim. `None` is a coercion failure.
pub(super) fn coerce_argument(value: &str, arg_type: &JobArgType) -> Option<String> {
    match arg_type {
        JobArgType::String => Some(value.to_string()),
        JobArgType::Int => value.parse::<i64>().ok().map(|int| int.to_string()),
        JobArgType::Bool => match value.to_ascii_lowercase().as_str() {
            "true" => Some("true".to_string()),
            "false" => Some("false".to_string()),
            _ => None,
        },
        JobArgType::Enum(members) => members.iter().find(|m| *m == value).cloned(),
    }
}
